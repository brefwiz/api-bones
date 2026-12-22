// SPDX-License-Identifier: MIT
//! [`HttpTransport`]: the h2 client behind every fleet Connect client.
//!
//! A request carrying a [`Deadline`](crate::Deadline) extension has its
//! timeout header set to the time remaining and gets `deadline_exceeded`
//! when that time passes before the response head arrives. One carrying a
//! [`CookieJar`](crate::CookieJar) is sent as the session the jar holds. One
//! carrying a [`ClientPresentation`](crate::ClientPresentation) is sent over
//! the connections that present its certificate; an anchored transport refuses
//! one naming another anchor or identity. One carrying a
//! [`PeerPin`](crate::PeerPin) is sent only over a presentation's connections
//! that admit the pinned set, and refused without one. Its `authorization` is
//! the value the pin carries and no other. An ambient transport, which keeps
//! to the workload identity, refuses a presentation. An operator transport,
//! built with the `operator-credential` feature, is the one that sends an
//! `authorization` of the caller's own to a peer under a caller's anchor.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use api_bones::connect::SendsThrough;
use connectrpc::ConnectError;
use connectrpc::client::{
    BoxFuture, ClientBody, ClientTransport, DEFAULT_ESTABLISHMENT_TIMEOUT,
    DEFAULT_TCP_CONNECT_TIMEOUT,
};
use connectrpc::rustls::ClientConfig;
use http::{Request, Response, Uri};

#[cfg(feature = "ambient")]
use crate::ambient::{Ambient, Source};
use crate::anchor::{self, ServerAnchor};
use crate::body::ResponseBody;
use crate::client_identity::{ClientIdentity, ClientPresentation, PeerPin};
use crate::conn::Lifecycle;
use crate::connector::Connector;
use crate::cookies::Visit;
use crate::identity::{Refusal, unidentified_refusal};
use crate::policy::{ExactPeer, PeerPolicy, Policed};
use crate::pool::Pool;
use crate::socket::{Probe, Unfinished};
use crate::{FLEET_CONNECT_BOUND, WireRecorder, deadline, driver, replay};

/// The fleet's Connect client transport: HTTP/2 only, one connection per
/// peer, a request that never ran replayed once, connections driven by the
/// process driver runtime. See the [crate documentation](crate).
///
/// Clones share one connection pool.
#[derive(Clone)]
pub struct HttpTransport {
    mode: Mode,
    connections: Connections,
    /// What an anchored transport keeps to.
    anchoring: Option<Arc<Anchoring>>,
    /// Whether the connections offer a client certificate of the transport's
    /// own, without which no workload of the fleet is called.
    presents_certificate: bool,
    /// Set by [`HttpTransport::bootstrap_with`] alone, beside its peer
    /// policy: a workload of the fleet is called with no client certificate,
    /// and a request that identifies its caller is refused.
    bootstraps: bool,
}

/// Where the connections of a transport are.
#[derive(Clone)]
enum Connections {
    Held(Arc<Pool>),
    /// Of the workload identity current at each send.
    #[cfg(feature = "ambient")]
    Ambient(Arc<Ambient>),
}

impl Connections {
    fn pool(&self) -> Arc<Pool> {
        match self {
            Self::Held(pool) => Arc::clone(pool),
            #[cfg(feature = "ambient")]
            Self::Ambient(ambient) => ambient.pool(),
        }
    }
}

/// The trust, identity and peer policy of an anchored transport.
struct Anchoring {
    anchor: Arc<ServerAnchor>,
    identity: Option<ClientIdentity>,
    policed: Option<Policed>,
    /// The transports of the same three for each pinned set asked for, each
    /// with connections of its own.
    pinned: Mutex<HashMap<Arc<BTreeSet<String>>, HttpTransport>>,
}

impl Anchoring {
    /// The transport that requires `pin` on top of what this one requires.
    fn pinned_to(&self, pin: &PeerPin) -> Result<HttpTransport, ConnectError> {
        let Some(identity) = &self.identity else {
            return Err(
                Refusal::PeerSetUnanchored.into_error("the transport presents no client identity")
            );
        };
        let identity = pin.expected_of(identity)?;
        let mut pinned = self.pinned.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(pinned
            .entry(Arc::clone(pin.ids()))
            .or_insert_with(|| {
                HttpTransport::anchored_over(
                    Arc::clone(&self.anchor),
                    Some(identity),
                    self.policed.clone(),
                )
            })
            .clone())
    }
}

impl HttpTransport {
    /// Whether `self` and `other` send over one connection pool.
    #[doc(hidden)]
    #[must_use]
    pub fn shares_pool_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.connections.pool(), &other.connections.pool())
    }

    /// Mutual TLS to a peer inside the fleet. Connection establishment (DNS,
    /// TCP, TLS) is bounded by [`FLEET_CONNECT_BOUND`].
    ///
    /// `tls` is cloned and its ALPN list replaced by `h2` alone; its
    /// certificate resolver and verifier are shared with the clone, so
    /// rotation through them is unaffected. TLS sessions are never resumed:
    /// every handshake is a full one, so a rotated or revoked client
    /// certificate is presented on each successor and never lives on through
    /// a resumed ticket. Only `https://` URIs are served.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn fleet(tls: Arc<ClientConfig>) -> Self {
        Self::build(Mode::Fleet, Some(tls))
    }

    /// TLS to a public endpoint, HTTP/2 only, with connectrpc's default
    /// establishment bounds ([`DEFAULT_TCP_CONNECT_TIMEOUT`] per address,
    /// [`DEFAULT_ESTABLISHMENT_TIMEOUT`] overall). Only `https://` URIs are
    /// served.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn tls(tls: Arc<ClientConfig>) -> Self {
        Self::build(Mode::Tls, Some(tls))
    }

    /// Prior-knowledge cleartext HTTP/2, for loopback and contract tests,
    /// with connectrpc's default establishment bounds. Only `http://` URIs
    /// are served.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn h2c() -> Self {
        Self::build(Mode::H2c, None)
    }

    /// Server-only TLS to a peer whose CA certificates are `anchor`, for
    /// `https://` URIs without userinfo.
    ///
    /// The peer's chain must lead to a live certificate of the anchor and one of
    /// its subjectAltNames must name the URL host (RFC 6125, no common-name
    /// fallback). No client certificate is offered, TLS sessions are never
    /// resumed, and HTTP/2 is negotiated through ALPN. A destination that is
    /// loopback, unspecified, link-local, multicast or a cloud metadata address
    /// (after IPv4-mapped and NAT64 decoding) is refused before the handshake
    /// with `PEER_DESTINATION_REFUSED`. Rotation is a new transport from the new
    /// anchor.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn anchored(anchor: &ServerAnchor) -> Self {
        Self::anchored_over(Arc::new(anchor.clone()), None, None)
    }

    /// [`anchored`](Self::anchored), presenting `identity` as the client
    /// certificate. Everything else is as there: the anchor is the only trust,
    /// the request's identifying headers and cookie jars are never sent, and
    /// the destination is checked. A request carrying a
    /// [`PeerPin`](crate::PeerPin) sends as `authorization` the value the pin
    /// carries, if any, taken from nowhere else. An identity that [expects a
    /// peer](crate::ClientIdentity::expecting_peer) admits the server by that
    /// SPIFFE ID in place of a name of the URL host. No ambient workload
    /// identity is read. Rotation is a new transport from the new identity.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn presenting(anchor: &ServerAnchor, identity: &ClientIdentity) -> Self {
        Self::anchored_over(Arc::new(anchor.clone()), Some(identity.clone()), None)
    }

    /// [`anchored`](Self::anchored), admitting a server by `policy` in place
    /// of a name of the URL host: its leaf presents exactly one URI
    /// subjectAltName, one `policy` accepts for a caller of no identity, and
    /// `policy` admits the verified chain. The anchor and destination rules
    /// run first and are unchanged.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn anchored_with(anchor: &ServerAnchor, policy: Arc<dyn PeerPolicy>) -> Self {
        let policed = Policed::new(policy, None);
        Self::anchored_over(Arc::new(anchor.clone()), None, Some(policed))
    }

    /// [`presenting`](Self::presenting), requiring `policy` of the server as
    /// [`anchored_with`](Self::anchored_with) does, with the SPIFFE ID of
    /// `identity`'s leaf as the caller's own. SPIFFE IDs `identity` expects
    /// are required as well. Headers are sent as [`presenting`](Self::presenting)
    /// sends them: a pinned request's `authorization` comes from its pin alone.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn presenting_with(
        anchor: &ServerAnchor,
        identity: &ClientIdentity,
        policy: Arc<dyn PeerPolicy>,
    ) -> Self {
        let policed = Policed::new(policy, identity.spiffe_id());
        Self::anchored_over(
            Arc::new(anchor.clone()),
            Some(identity.clone()),
            Some(policed),
        )
    }

    /// Server-only TLS to a workload of the fleet for an operator who holds a
    /// credential and no workload identity. It is the one constructor that
    /// sends the request's `authorization` under a caller's anchor.
    ///
    /// The peer's chain leads to `anchor` and either its leaf names the URL
    /// host and no intermediate of the path names a SPIFFE ID, or its leaf's
    /// one URI subjectAltName is the SPIFFE ID `server_id` and a self-signed
    /// certificate of `anchor` signed it directly. Any other peer under the
    /// anchor is `PEER_IDENTITY_REFUSED`.
    ///
    /// Only `https://` URIs without userinfo to a workload of the fleet are
    /// served, and the destination is checked as [`anchored`](Self::anchored)
    /// checks it. `authorization` is optional, marked sensitive and never
    /// logged. A request carrying a cookie, a relayed credential, a CSRF
    /// token, a cookie jar, a client presentation or a pinned peer set is
    /// refused before it is sent, as this client's own verdict. No client
    /// certificate is offered and TLS sessions are never resumed. The
    /// transport and its clones share no connection with any other transport.
    /// Rotation is a new transport from the new anchor.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[cfg(feature = "operator-credential")]
    #[must_use]
    pub fn operator(anchor: &ServerAnchor, server_id: &str) -> Self {
        driver::handle();
        let (tcp, establishment) = Mode::Operator.bounds();
        let connector =
            Connector::operator(Arc::new(anchor.clone()), server_id, tcp, establishment);
        Self {
            mode: Mode::Operator,
            anchoring: None,
            presents_certificate: false,
            bootstraps: false,
            connections: Connections::Held(Arc::new(Pool::new(
                connector,
                Mode::Operator.lifecycle(),
            ))),
        }
    }

    /// Server-only TLS to the one peer a caller without an identity yet has to
    /// reach, a workload of the fleet included: its chain leads to `anchor`
    /// and its leaf presents exactly one URI subjectAltName, equal to the
    /// SPIFFE ID `server_id`. That policy is built in; a `server_id` that is
    /// no SPIFFE ID admits no peer. Everything else is as
    /// [`bootstrap_with`](Self::bootstrap_with) does it.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn bootstrap(anchor: &ServerAnchor, server_id: &str) -> Self {
        Self::bootstrap_with(anchor, Arc::new(ExactPeer(server_id.to_owned())))
    }

    /// [`anchored_with`](Self::anchored_with) for a caller without an identity
    /// yet: the server `policy` admits is called even when it is a workload of
    /// the fleet.
    ///
    /// Only `https://` URIs without userinfo are served and the destination is
    /// checked as [`anchored`](Self::anchored) checks it. A request carrying
    /// `authorization`, a cookie, a relayed credential, a CSRF token, a cookie
    /// jar, a client presentation or a pinned peer set is refused before it is
    /// sent, as this client's own verdict. No client certificate is offered
    /// and TLS sessions are never resumed. The transport and its clones share
    /// no connection with any other transport. Rotation is a new transport
    /// from the new anchor.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[must_use]
    pub fn bootstrap_with(anchor: &ServerAnchor, policy: Arc<dyn PeerPolicy>) -> Self {
        Self {
            bootstraps: true,
            ..Self::anchored_with(anchor, policy)
        }
    }

    /// Mutual TLS to a workload of the fleet with the SVID of this one,
    /// admitting a server by `policy` in place of a name of the URL host: its
    /// leaf presents exactly one URI subjectAltName, one `policy` accepts for
    /// the caller's current workload identity, and `policy` admits the chain
    /// verified against that identity's bundle. The policy is asked on each new
    /// connection, and a new identity opens new connections while the ones
    /// before it finish their requests.
    ///
    /// The Workload API the platform projects into the workload, at a fixed
    /// socket path, is first asked by the first connection. Every call is made with the workload identity or refused: a
    /// URL other than `https` to a workload of the fleet is
    /// `PEER_DESTINATION_REFUSED`, as is one resolving to an address an
    /// anchored peer is never reached at; without a Workload API the call is
    /// `WORKLOAD_IDENTITY_UNAVAILABLE`; and a request presenting a client
    /// identity of its own is refused. Connection establishment is bounded by
    /// [`FLEET_CONNECT_BOUND`] and TLS sessions are never resumed. The
    /// transport and its clones share no connection with any other transport.
    ///
    /// # Panics
    ///
    /// Panics when the process driver runtime, started on the first
    /// construction, cannot start its threads.
    #[cfg(feature = "ambient")]
    #[must_use]
    pub fn ambient_with(policy: Arc<dyn PeerPolicy>) -> Self {
        Self::ambient_over(Source::platform(), policy)
    }

    /// [`ambient_with`](Self::ambient_with) over the Workload API at `socket`.
    /// For a test lane that serves one of its own; never part of a release
    /// build.
    ///
    /// # Panics
    ///
    /// As [`ambient_with`](Self::ambient_with).
    #[cfg(all(feature = "ambient", feature = "testkit"))]
    #[must_use]
    pub fn ambient_at(socket: &str, policy: Arc<dyn PeerPolicy>) -> Self {
        Self::ambient_over(Source::at(socket.to_owned()), policy)
    }

    /// The SPIFFE ID of the workload identity an ambient transport calls with
    /// now, following each rotation; `None` for every other transport. It is
    /// the public name alone: no certificate or key is handed out.
    ///
    /// # Errors
    ///
    /// `WORKLOAD_IDENTITY_UNAVAILABLE` when no Workload API answers or the
    /// identity it delivered is no longer current or has expired.
    #[cfg(feature = "ambient")]
    pub async fn own_spiffe_id(&self) -> Result<Option<String>, ConnectError> {
        match &self.connections {
            Connections::Ambient(ambient) => ambient.own_spiffe_id().await.map(Some),
            Connections::Held(_) => Ok(None),
        }
    }

    /// [`ambient_with`](Self::ambient_with) over the identity of `source`.
    #[cfg(feature = "ambient")]
    fn ambient_over(source: Source, policy: Arc<dyn PeerPolicy>) -> Self {
        let mode = Mode::Ambient;
        Self::calling_through(Ambient::new(
            source,
            policy,
            mode.bounds(),
            mode.lifecycle(),
        ))
    }

    /// The transport over the connections of `ambient`.
    #[cfg(feature = "ambient")]
    pub(crate) fn calling_through(ambient: Ambient) -> Self {
        Self {
            mode: Mode::Ambient,
            anchoring: None,
            presents_certificate: true,
            bootstraps: false,
            connections: Connections::Ambient(Arc::new(ambient)),
        }
    }

    /// Opens the connection a first request to the peer `uri` names would
    /// open, and sends nothing over it: DNS, TCP, TLS under the transport's
    /// trust, identity and peer policy, and the HTTP/2 SETTINGS exchange. No
    /// request is written and no credential is carried. The pool then holds
    /// the connection, so the first request pays none of that; a peer that
    /// already has a usable connection is left as it is.
    ///
    /// The connection is judged exactly as a request's would be: a URI the
    /// transport does not serve, a peer whose certificate the anchor or the
    /// peer policy refuses, and a transport without the client identity its
    /// mode needs all fail here with the code a send would fail with. The
    /// dial is bounded as a request's is (the mode's establishment bound,
    /// then the same again for the HTTP/2 handshake). A fleet connection then
    /// stays open past the idle timeout and is replaced before its age cap,
    /// like one a request opened; any other mode closes it after its idle
    /// timeout when no request comes.
    ///
    /// Opens the connection of the transport itself: a request that carries a
    /// [`PeerPin`] or a [`ClientPresentation`] may ride a connection of its
    /// own, which this does not open.
    ///
    /// # Errors
    ///
    /// The refusal or `unavailable` a send to `uri` would fail with at
    /// connection time, or `deadline_exceeded` when the dial outlasts its
    /// bound.
    pub async fn preconnect(&self, uri: &Uri) -> Result<(), ConnectError> {
        if let Some(refusal) = self.mode.refuse(uri).or_else(|| self.unidentified(uri)) {
            return Err(refusal);
        }
        #[cfg(feature = "ambient")]
        if let Connections::Ambient(ambient) = &self.connections {
            ambient.admit()?;
        }
        let (_, establishment) = self.mode.bounds();
        let pool = self.connections.pool();
        let dialed = tokio::time::timeout(
            establishment.saturating_mul(2),
            pool.acquire(uri, &Probe::default()),
        )
        .await;
        match dialed {
            Ok(Ok(_open)) => Ok(()),
            Ok(Err(error)) => Err(replay::into_connect_error(error)),
            Err(_elapsed) => Err(ConnectError::deadline_exceeded(
                "the connection did not open within its bound",
            )),
        }
    }

    /// The [`unidentified_refusal`] of a send to `uri` when the transport has
    /// no client certificate for it and is not a bootstrap one.
    fn unidentified(&self, uri: &Uri) -> Option<ConnectError> {
        // An operator is no workload: its credential is what identifies it.
        #[cfg(feature = "operator-credential")]
        if self.mode == Mode::Operator {
            return None;
        }
        let host = uri
            .host()
            .filter(|_| !self.presents_certificate && !self.bootstraps)?;
        unidentified_refusal(uri.scheme_str().unwrap_or_default(), host)
    }

    /// Sets the headers a request leaves with in the transport's mode. Called
    /// once the request has passed every refusal.
    fn dress(&self, head: &mut http::request::Parts) {
        head.headers
            .entry(api_bones::sdk_client::SDK_CLIENT_HEADER)
            .or_insert_with(|| http::HeaderValue::from_static(OWN_IDENTITY));
        if self.mode == Mode::Anchored {
            crate::strip_identifying(&mut head.headers);
            // A pinned request is on an anchored send. Its pin is the only
            // source of `authorization`, and the public lane sends none.
            if let Some(value) = head
                .extensions
                .get::<PeerPin>()
                .and_then(PeerPin::carried)
                .filter(|_| crate::takes_session_path(&head.uri))
            {
                head.headers
                    .insert(http::header::AUTHORIZATION, value.clone());
            }
        }
        // Sensitive: printed as such and never indexed by HPACK.
        #[cfg(feature = "operator-credential")]
        if self.mode == Mode::Operator
            && let http::header::Entry::Occupied(mut authorization) =
                head.headers.entry(http::header::AUTHORIZATION)
        {
            authorization
                .iter_mut()
                .for_each(|value| value.set_sensitive(true));
        }
    }

    /// The one anchored constructor every public one funnels into.
    fn anchored_over(
        anchor: Arc<ServerAnchor>,
        identity: Option<ClientIdentity>,
        policed: Option<Policed>,
    ) -> Self {
        driver::handle();
        let (tcp, establishment) = Mode::Anchored.bounds();
        let mut connector = Connector::anchored(Arc::clone(&anchor), tcp, establishment);
        if let Some(identity) = &identity {
            connector = connector.presenting(identity.clone());
        }
        if let Some(policed) = &policed {
            connector = connector.policed(policed.clone());
        }
        Self {
            mode: Mode::Anchored,
            presents_certificate: identity.is_some(),
            bootstraps: false,
            anchoring: Some(Arc::new(Anchoring {
                anchor,
                identity,
                policed,
                pinned: Mutex::default(),
            })),
            connections: Connections::Held(Arc::new(Pool::new(
                connector,
                Mode::Anchored.lifecycle(),
            ))),
        }
    }

    /// The one constructor every public one funnels into.
    fn build(mode: Mode, tls: Option<Arc<ClientConfig>>) -> Self {
        driver::handle();
        let tls = tls.map(|config| {
            // ALPN offers `h2` alone; the clone shares the config's resolver
            // and verifier.
            let mut config = (*config).clone();
            config.alpn_protocols = vec![b"h2".to_vec()];
            if mode == Mode::Fleet {
                config.resumption = connectrpc::rustls::client::Resumption::disabled();
            }
            Arc::new(config)
        });
        let (tcp, establishment) = mode.bounds();
        let presents_certificate = tls
            .as_ref()
            .is_some_and(|config| config.client_auth_cert_resolver.has_certs());
        Self {
            mode,
            anchoring: None,
            presents_certificate,
            bootstraps: false,
            connections: Connections::Held(Arc::new(Pool::new(
                Connector::new(tls, tcp, establishment),
                mode.lifecycle(),
            ))),
        }
    }
}

/// What a request that names no SDK is sent naming: this transport.
const OWN_IDENTITY: &str = concat!(
    "rust/",
    env!("CARGO_PKG_VERSION"),
    ";core=",
    env!("CARGO_PKG_VERSION"),
    ";runtime=native"
);

impl fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpTransport")
            .field("mode", &self.mode.as_str())
            .finish_non_exhaustive()
    }
}

impl SendsThrough for HttpTransport {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        visit(self);
    }
}

impl ClientTransport for HttpTransport {
    type ResponseBody = ResponseBody;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<ResponseBody>, ConnectError>> {
        if self.bootstraps
            && let Some(refusal) =
                crate::identified_refusal(request.headers(), request.extensions())
        {
            return Box::pin(std::future::ready(Err(refusal)));
        }
        // Before a presentation is handed on: an operator transport has no
        // anchoring to judge one by.
        #[cfg(feature = "operator-credential")]
        if self.mode == Mode::Operator
            && let Some(refusal) = refuse_beside_operator(&request)
        {
            return Box::pin(std::future::ready(Err(refusal)));
        }
        // An anchored transport keeps to its own anchor and identity and
        // refuses a request presenting others; any other hands a presenting
        // request on whole, so it never leaves without the certificate.
        let pin = request.extensions().get::<PeerPin>();
        // A presentation would replace the workload identity and its policy.
        #[cfg(feature = "ambient")]
        if self.mode == Mode::Ambient && request.extensions().get::<ClientPresentation>().is_some()
        {
            return Box::pin(std::future::ready(Err(ConnectError::failed_precondition(
                "the transport keeps to the workload identity and its peer policy: the request presents a client identity",
            ))));
        }
        if let Some(presented) = request.extensions().get::<ClientPresentation>() {
            let Some(own) = &self.anchoring else {
                let presenting = presented.transport().clone();
                return presenting.send(request);
            };
            if let Err(refusal) = presented.agrees_with(
                &own.anchor,
                own.identity.as_ref(),
                own.policed.as_ref(),
                pin,
            ) {
                return Box::pin(std::future::ready(Err(refusal)));
            }
            // An identity that expects no peer admits the server by host name,
            // which a pinned request never accepts.
            let by_host_name = own
                .identity
                .as_ref()
                .is_some_and(|identity| identity.peers().is_empty());
            if let Some(pin) = pin.filter(|_| by_host_name) {
                return match own.pinned_to(pin) {
                    Ok(pinned) => pinned.send(request),
                    Err(refusal) => Box::pin(std::future::ready(Err(refusal))),
                };
            }
        } else if pin.is_some() {
            return Box::pin(std::future::ready(Err(Refusal::PeerSetUnanchored.into_error(
                "the request is pinned to a peer set and presents no client identity to root it",
            ))));
        }
        if let Some(refusal) = self
            .mode
            .refuse(request.uri())
            .or_else(|| self.unidentified(request.uri()))
        {
            return Box::pin(std::future::ready(Err(refusal)));
        }
        // A pooled connection meets no dial, where the identity is judged.
        #[cfg(feature = "ambient")]
        if let Connections::Ambient(ambient) = &self.connections
            && let Err(refusal) = ambient.admit()
        {
            return Box::pin(std::future::ready(Err(refusal)));
        }
        let (mut head, body) = request.into_parts();
        self.dress(&mut head);
        let remaining = match deadline::bound(&mut head.headers, &head.extensions) {
            Ok(remaining) => remaining,
            Err(expired) => return Box::pin(std::future::ready(Err(expired))),
        };
        let anchored = self.mode == Mode::Anchored;
        let visit = Visit::of(&head.extensions, &head.method, &head.uri, anchored);
        let recorder = head.extensions.get::<WireRecorder>().cloned();
        let request = Request::from_parts(head, body);
        // The deadline and the caller drop the attempt, so what it rode is
        // kept outside it.
        let probe = Probe::default();
        let unfinished = Unfinished::new(probe.clone(), recorder);
        let sent = replay::send(self.connections.pool(), request, visit, probe.clone());
        let sent = deadline::within(remaining, sent, move |refusal| probe.attach(refusal));
        Box::pin(async move {
            let unfinished = unfinished;
            let outcome = sent.await;
            let recorder = unfinished.finished();
            outcome.map(|mut response| {
                // Only the response the caller gets: one replayed away is not
                // its attempt.
                if let Some(recorder) = recorder {
                    response.body_mut().record_in(recorder);
                }
                response
            })
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Fleet,
    Tls,
    Anchored,
    #[cfg(feature = "ambient")]
    Ambient,
    #[cfg(feature = "operator-credential")]
    Operator,
    H2c,
}

impl Mode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Fleet => "fleet",
            Self::Tls => "tls",
            Self::Anchored => "anchored",
            #[cfg(feature = "ambient")]
            Self::Ambient => "ambient",
            #[cfg(feature = "operator-credential")]
            Self::Operator => "operator",
            Self::H2c => "h2c",
        }
    }

    /// How the mode's connections end: a fleet connection is kept and
    /// replaced before it ends, every other one closes when unused.
    const fn lifecycle(self) -> Lifecycle {
        match self {
            Self::Fleet => Lifecycle::Pinned,
            #[cfg(feature = "ambient")]
            Self::Ambient => Lifecycle::Pinned,
            Self::Tls | Self::Anchored | Self::H2c => Lifecycle::IdleClose,
            #[cfg(feature = "operator-credential")]
            Self::Operator => Lifecycle::IdleClose,
        }
    }

    /// The `(TCP connect, whole establishment)` bounds of the mode.
    const fn bounds(self) -> (Duration, Duration) {
        match self {
            Self::Fleet => (FLEET_CONNECT_BOUND, FLEET_CONNECT_BOUND),
            #[cfg(feature = "ambient")]
            Self::Ambient => (FLEET_CONNECT_BOUND, FLEET_CONNECT_BOUND),
            Self::Tls | Self::Anchored | Self::H2c => {
                (DEFAULT_TCP_CONNECT_TIMEOUT, DEFAULT_ESTABLISHMENT_TIMEOUT)
            }
            #[cfg(feature = "operator-credential")]
            Self::Operator => (DEFAULT_TCP_CONNECT_TIMEOUT, DEFAULT_ESTABLISHMENT_TIMEOUT),
        }
    }

    /// Refuses a URI whose scheme the mode does not serve, so a TLS transport
    /// never falls back to cleartext and a cleartext one never meets a TLS
    /// endpoint.
    fn refuse(self, uri: &Uri) -> Option<ConnectError> {
        let scheme = uri.scheme_str();
        #[cfg(feature = "ambient")]
        if self == Self::Ambient {
            return refuse_outside_fleet(uri);
        }
        #[cfg(feature = "operator-credential")]
        if self == Self::Operator {
            return refuse_operator_url(uri);
        }
        if self == Self::Anchored {
            let authority = uri.authority().map_or("", |authority| authority.as_str());
            return anchor::check_anchored_url(scheme.unwrap_or(""), authority)
                .err()
                .map(|refusal| {
                    refusal.into_error("an anchored peer is reached over https without userinfo")
                });
        }
        match self {
            Self::H2c if scheme == Some("https") => Some(ConnectError::invalid_argument(
                "HttpTransport::h2c() received an https:// URI; use HttpTransport::tls or fleet",
            )),
            Self::Fleet | Self::Tls if scheme == Some("http") => {
                Some(ConnectError::invalid_argument(format!(
                    "HttpTransport::{}() received an http:// URI; use HttpTransport::h2c for cleartext",
                    self.as_str()
                )))
            }
            _ => None,
        }
    }
}

/// Refuses a URI that is not `https`, without userinfo, to a workload of the
/// fleet: the peer policy is asked about workloads alone, so nothing else is
/// dialed with the workload identity.
#[cfg(feature = "ambient")]
fn refuse_outside_fleet(uri: &Uri) -> Option<ConnectError> {
    let authority = uri.authority().map_or("", |authority| authority.as_str());
    let reached = anchor::check_anchored_url(uri.scheme_str().unwrap_or(""), authority).is_ok()
        && uri.host().is_some_and(|host| {
            crate::identity::in_fleet_label(&host.to_ascii_lowercase()).is_some()
        });
    (!reached).then(|| {
        Refusal::PeerDestinationRefused.into_error(
            "an ambient transport reaches a workload of the fleet over https without userinfo",
        )
    })
}

/// Refuses a URI that is not `https`, without userinfo, to a workload of the
/// fleet.
#[cfg(feature = "operator-credential")]
fn refuse_operator_url(uri: &Uri) -> Option<ConnectError> {
    let authority = uri.authority().map_or("", |authority| authority.as_str());
    if let Err(refusal) = anchor::check_anchored_url(uri.scheme_str().unwrap_or(""), authority) {
        return Some(refusal.into_error("an operator reaches a peer over https without userinfo"));
    }
    let in_fleet = uri
        .host()
        .is_some_and(|host| crate::identity::in_fleet_label(&host.to_ascii_lowercase()).is_some());
    (!in_fleet).then(|| {
        Refusal::PeerDestinationRefused
            .into_error("an operator transport reaches a workload of the fleet alone")
    })
}

/// The refusal of a request that carries, beside or instead of
/// `authorization`, anything else that identifies a caller. It names no value
/// of the request.
#[cfg(feature = "operator-credential")]
fn refuse_beside_operator(request: &Request<ClientBody>) -> Option<ConnectError> {
    let (headers, extensions) = (request.headers(), request.extensions());
    let carried = crate::IDENTIFYING
        .iter()
        .filter(|name| **name != "authorization")
        .any(|name| headers.contains_key(*name))
        || extensions.get::<crate::CookieJar>().is_some()
        || extensions.get::<ClientPresentation>().is_some()
        || extensions.get::<PeerPin>().is_some();
    carried.then(|| {
        ConnectError::failed_precondition(
            "an operator transport sends no credential but authorization: the request carries another",
        )
        .with_source(api_bones::connect::LocalPeerRefusal::new())
    })
}

#[cfg(all(test, feature = "ambient"))]
#[path = "ambient_transport_tests.rs"]
mod ambient_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "operator-credential")]
    fn operator() -> HttpTransport {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let root = params.self_signed(&key).expect("root").pem();
        let anchor = ServerAnchor::from_pem(root.as_bytes()).expect("anchor");
        HttpTransport::operator(&anchor, "spiffe://td/o/A/svc/peer")
    }

    #[cfg(feature = "operator-credential")]
    fn call(uri: &str, header: (&str, &str)) -> Request<ClientBody> {
        Request::post(uri)
            .header(header.0, header.1)
            .body(connectrpc::client::full_body(bytes::Bytes::new()))
            .expect("request")
    }

    #[cfg(feature = "operator-credential")]
    fn code_of(error: &ConnectError) -> String {
        api_bones::connect::error_info(error)
            .expect("info")
            .code
            .clone()
    }

    #[cfg(feature = "operator-credential")]
    async fn failure(transport: &HttpTransport, request: Request<ClientBody>) -> ConnectError {
        let Err(error) = transport.send(request).await else {
            panic!("the request was sent");
        };
        error
    }

    #[cfg(feature = "operator-credential")]
    #[tokio::test]
    async fn an_operator_reaches_https_fleet_urls_without_userinfo_alone() {
        let transport = operator();
        for (uri, code) in [
            ("http://peer:8443", "INSECURE_ANCHORED_PEER"),
            ("https://user@peer:8443", "INSECURE_ANCHORED_PEER"),
            ("https://peer.example.com:8443", "PEER_DESTINATION_REFUSED"),
            ("https://192.0.2.1:8443", "PEER_DESTINATION_REFUSED"),
            ("https://localhost:8443", "PEER_DESTINATION_REFUSED"),
        ] {
            let refused = transport
                .preconnect(&uri.parse().expect("uri"))
                .await
                .expect_err(uri);
            assert_eq!(code_of(&refused), code, "{uri}");
        }
        let fleet: Uri = "https://Peer.ns.svc:8443".parse().expect("uri");
        assert!(Mode::Operator.refuse(&fleet).is_none());
        assert!(transport.unidentified(&fleet).is_none());
    }

    #[cfg(feature = "operator-credential")]
    #[tokio::test]
    async fn an_operator_refuses_every_credential_but_authorization_before_it_dials() {
        let transport = operator();
        let uri = "https://no-such-operator-peer:8443/a.B/C";
        let mut refused: Vec<Request<ClientBody>> =
            ["cookie", "brefwiz-relayed-credential", crate::CSRF_HEADER]
                .into_iter()
                .map(|name| call(uri, (name, "value")))
                .collect();
        let mut jarred = call(uri, ("x-other", "value"));
        jarred
            .extensions_mut()
            .insert(crate::CookieJar::new("https://no-such-operator-peer:8443").expect("jar"));
        refused.push(jarred);
        for request in refused {
            let error = failure(&transport, request).await;
            assert_eq!(error.code, connectrpc::ErrorCode::FailedPrecondition);
            assert!(
                error.message.as_deref().is_some_and(|message| {
                    message.starts_with("an operator transport sends no credential")
                }),
                "{error:?}"
            );
        }
        // `authorization` passes the refusals and fails only at the dial.
        let error = failure(&transport, call(uri, ("authorization", "value"))).await;
        assert_eq!(error.code, connectrpc::ErrorCode::Unavailable, "{error:?}");
    }

    #[cfg(feature = "operator-credential")]
    #[test]
    fn an_operator_marks_its_authorization_sensitive() {
        let transport = operator();
        let (mut head, _) =
            call("https://peer:8443/a.B/C", ("authorization", "value")).into_parts();
        head.headers
            .append(http::header::AUTHORIZATION, "other".parse().expect("value"));
        transport.dress(&mut head);
        let sent: Vec<_> = head
            .headers
            .get_all(http::header::AUTHORIZATION)
            .iter()
            .collect();
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|value| value.is_sensitive()));
        assert_eq!(
            format!("{transport:?}"),
            r#"HttpTransport { mode: "operator", .. }"#
        );
    }

    #[test]
    fn debug_names_the_mode_only() {
        assert_eq!(
            format!("{:?}", HttpTransport::h2c()),
            r#"HttpTransport { mode: "h2c", .. }"#
        );
    }

    #[test]
    fn each_mode_refuses_the_other_scheme() {
        let https: Uri = "https://peer.example:443".parse().expect("uri");
        let http: Uri = "http://127.0.0.1:8080".parse().expect("uri");
        assert!(Mode::H2c.refuse(&https).is_some());
        assert!(Mode::H2c.refuse(&http).is_none());
        assert!(Mode::Fleet.refuse(&http).is_some());
        assert!(Mode::Tls.refuse(&http).is_some());
        assert!(Mode::Tls.refuse(&https).is_none());
    }

    #[test]
    fn an_anchored_mode_refuses_http_and_userinfo_with_its_code() {
        for refused in ["http://peer.test:8443", "https://user:pass@peer.test:8443"] {
            let uri: Uri = refused.parse().expect("uri");
            let error = Mode::Anchored.refuse(&uri).expect("refused");
            assert_eq!(
                error.code,
                connectrpc::ErrorCode::FailedPrecondition,
                "{refused}"
            );
            let info = api_bones::connect::error_info(&error).expect("info");
            assert_eq!(
                (info.code.as_str(), info.emitter.as_str()),
                (crate::identity::INSECURE_ANCHORED_PEER, "bones")
            );
        }
        let https: Uri = "https://peer.test:8443".parse().expect("uri");
        assert!(Mode::Anchored.refuse(&https).is_none());
        assert_eq!(Mode::Anchored.as_str(), "anchored");
    }

    #[test]
    fn without_a_client_certificate_the_fleet_is_refused_and_not_retried() {
        let transport = HttpTransport::h2c();
        for (url, code) in [
            (
                "https://billing.prod.svc.cluster.local:8443",
                crate::identity::WORKLOAD_IDENTITY_UNAVAILABLE,
            ),
            (
                "http://billing.prod.svc",
                crate::identity::INSECURE_IN_FLEET,
            ),
        ] {
            let uri: Uri = url.parse().expect("uri");
            let refused = transport.unidentified(&uri).expect("refused");
            let info = api_bones::connect::error_info(&refused).expect("info");
            assert_eq!(info.code, code, "{url}");
            assert!(api_bones::connect::is_local_peer_refusal(&refused), "{url}");
        }
        let public: Uri = "https://api.example.com".parse().expect("uri");
        assert!(transport.unidentified(&public).is_none());
    }

    #[test]
    fn only_fleet_keeps_its_connection_past_the_idle_timeout() {
        assert_eq!(Mode::Fleet.lifecycle(), Lifecycle::Pinned);
        for mode in [Mode::Tls, Mode::Anchored, Mode::H2c] {
            assert_eq!(mode.lifecycle(), Lifecycle::IdleClose, "{}", mode.as_str());
        }
    }

    #[test]
    fn only_fleet_carries_the_fleet_bound() {
        assert_eq!(
            Mode::Fleet.bounds(),
            (FLEET_CONNECT_BOUND, FLEET_CONNECT_BOUND)
        );
        assert_eq!(
            Mode::Tls.bounds(),
            (DEFAULT_TCP_CONNECT_TIMEOUT, DEFAULT_ESTABLISHMENT_TIMEOUT)
        );
    }
}

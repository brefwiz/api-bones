// SPDX-License-Identifier: MIT
//! [`HttpTransport::fetch`]: the host's `fetch` as a Connect client transport.
//!
//! The transport calls `globalThis.fetch`, so it runs in a Window, a Worker
//! and Node 18 or later, and the host supplies nothing. Under Node (with the
//! `node-exchange` feature) a call to a workload of the fleet, and one bound to
//! an anchor, a client identity, a pinned peer set or an ambient peer policy,
//! goes through the runtime's host exchange instead; see the `node` module.
//! Every other call is the host's `fetch`'s, with the dispatcher and proxy the
//! application configured for it. It sits under
//! connectrpc's client core, which is built without its `client` features: the
//! host owns the connection.
//!
//! - **Credentials** follow the request's lane. A path whose first segment is
//!   `public` is the public read lane: `omit`, with every header that
//!   identifies the caller removed. Any other path is the session lane:
//!   `include`, so the session cookie goes along, and a credentialed `GET`
//!   bypasses the HTTP cache.
//! - **Cookie jar.** A browser keeps its own cookies: a request carrying a
//!   `CookieJar` is refused with `failed_precondition` on every host but Node,
//!   where the request is sent as the session the jar holds, by `fetch` or by
//!   the exchange.
//! - **CSRF.** Outside Node, the session lane echoes the token its BFF handed
//!   out for the request's origin, remembers the token every response carries (a
//!   401 included, so the call renewing the session carries it), forgets it on a
//!   401 carrying none, and replays a refused call once when the
//!   refusal carries a different token. Tokens live in
//!   `globalThis[Symbol.for("brefwiz.api-bones.page-shared")].csrfTokens`, an
//!   object keyed by origin, so every wasm module on a page shares them. Under
//!   Node one process serves many callers: a request with no `CookieJar` that
//!   applies to it echoes no token, keeps none and is not replayed.
//! - **Deadline.** A [`Deadline`](crate::Deadline) in the request's extensions
//!   is stated in the timeout header, and the fetch is aborted when it passes
//!   before the response head arrives.
//! - **Abort on drop.** Dropping the call's future aborts its fetch; dropping
//!   the response body cancels its reader.
//! - **Errors.** A failed fetch (a `TypeError`) is `unavailable`; an abort is
//!   `canceled`.
//!
//! Browser wasm is single-threaded, which `api-bones-rt` enforces by refusing
//! to compile with `atomics`, so wrapping the futures and bodies that hold JS
//! values in `SendWrapper` meets connectrpc's `Send` bounds soundly.

use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use api_bones::connect::SendsThrough;
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport};
use http::header::{CONTENT_ENCODING, CONTENT_LENGTH};
use http::request::Parts;
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri};
use http_body::{Body, Frame};
use http_body_util::BodyExt as _;
use js_sys::{Function, Object, Promise, Reflect, Symbol, Uint8Array};
use send_wrapper::SendWrapper;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, AbortSignal, Headers, ReadableStream, ReadableStreamDefaultReader,
    RequestCache, RequestCredentials, RequestInit, RequestRedirect,
};

use crate::{CSRF_HEADER, deadline, strip_identifying};

/// The key under which every wasm module of a page shares its state.
const PAGE_SHARED: &str = "brefwiz.api-bones.page-shared";

/// The Connect client transport of a browser or Node host: `globalThis.fetch`.
///
/// Clones share the page's CSRF tokens, as every instance does.
#[derive(Clone)]
pub struct HttpTransport {
    #[cfg(feature = "node-exchange")]
    anchoring: Option<Anchoring>,
    /// The policy an ambient transport keeps to; never beside an anchoring.
    #[cfg(feature = "node-exchange")]
    ambient: Option<std::sync::Arc<crate::node::Ambient>>,
}

/// The closed trust a call is pinned to, the identity presented under it and
/// the policy its peer must pass.
#[cfg(feature = "node-exchange")]
#[derive(Clone)]
pub(crate) struct Anchoring {
    pub(crate) anchor: std::sync::Arc<crate::anchor::ServerAnchor>,
    pub(crate) identity: Option<crate::ClientIdentity>,
    pub(crate) policing: Option<std::sync::Arc<crate::node::Policing>>,
    /// Set by [`HttpTransport::bootstrap_with`] alone: a request that identifies
    /// its caller is refused.
    pub(crate) bootstrap: bool,
    /// Set by `HttpTransport::presenting_each` alone: the identity is read
    /// again for every request.
    rotating: Option<IdentityRead>,
    /// Set by `HttpTransport::operator` alone: the operator rule stands in
    /// place of the host name, and the caller's `authorization` is sent.
    #[cfg(feature = "operator-credential")]
    pub(crate) operator: Option<std::sync::Arc<crate::node::Operator>>,
}

#[cfg(feature = "node-exchange")]
type IdentityRead =
    std::sync::Arc<SendWrapper<Box<dyn Fn() -> Result<crate::ClientIdentity, ConnectError>>>>;

#[cfg(feature = "node-exchange")]
impl Anchoring {
    /// What the next request is anchored to and presents.
    fn current(mut self) -> Result<Self, ConnectError> {
        if let Some(read) = &self.rotating {
            self.identity = Some((read)()?);
        }
        Ok(self)
    }

    /// Whether the call is an operator's: the caller's `authorization`, no
    /// client certificate.
    pub(crate) fn operated(&self) -> bool {
        #[cfg(feature = "operator-credential")]
        {
            self.operator.is_some()
        }
        #[cfg(not(feature = "operator-credential"))]
        {
            let _ = self;
            false
        }
    }
}

impl HttpTransport {
    /// The transport over the host's `fetch`. It takes no arguments: the host,
    /// the credentials mode and the CSRF token all come from the runtime and
    /// the request.
    #[must_use]
    pub fn fetch() -> Self {
        Self {
            #[cfg(feature = "node-exchange")]
            anchoring: None,
            #[cfg(feature = "node-exchange")]
            ambient: None,
        }
    }

    /// [`fetch`](Self::fetch) for workloads of the fleet, admitting a server by
    /// `policy` in place of the SPIFFE ID the URL label names: its leaf
    /// presents exactly one URI subjectAltName, one `policy` accepts for the
    /// caller's current workload identity, and `policy` admits the chain the
    /// host verified against that identity's bundle. The policy is asked on
    /// each new connection, and a new identity opens new connections.
    ///
    /// Every call is made with the workload identity or refused: a URL outside
    /// the fleet is `PEER_DESTINATION_REFUSED`, a host that is not Node holds
    /// no identity, and a request presenting a client identity of its own is
    /// refused. The transport and its clones share no connection with any
    /// other transport.
    #[cfg(feature = "node-exchange")]
    #[must_use]
    pub fn ambient_with(policy: std::sync::Arc<dyn crate::PeerPolicy>) -> Self {
        Self {
            anchoring: None,
            ambient: Some(std::sync::Arc::new(crate::node::Ambient::new(policy))),
        }
    }

    /// [`ambient_with`](Self::ambient_with) over the Workload API at `socket`.
    /// For a test lane that serves one of its own; never part of a release
    /// build.
    #[cfg(all(feature = "node-exchange", feature = "testkit"))]
    #[must_use]
    pub fn ambient_at(socket: &str, policy: std::sync::Arc<dyn crate::PeerPolicy>) -> Self {
        Self {
            anchoring: None,
            ambient: Some(std::sync::Arc::new(crate::node::Ambient::at(
                socket, policy,
            ))),
        }
    }

    /// The SPIFFE ID the transport names its caller with now: of the workload
    /// identity for an ambient transport, following each rotation, and of the
    /// [`ClientIdentity`](crate::ClientIdentity) for a presenting one. `None`
    /// for a transport presenting no client certificate, and for a leaf that
    /// does not carry exactly one `spiffe://` URI. It is the public name
    /// alone: no certificate or key is handed out.
    ///
    /// # Errors
    ///
    /// For an ambient transport, `WORKLOAD_IDENTITY_UNAVAILABLE` when the host
    /// is not Node, no Workload API answers or the identity it delivered has
    /// expired. For one that reads its identity for every request, why that
    /// read is refused.
    #[cfg(feature = "node-exchange")]
    pub async fn own_spiffe_id(&self) -> Result<Option<String>, ConnectError> {
        match &self.ambient {
            Some(ambient) => crate::node::own_spiffe_id(ambient).await.map(Some),
            None => Ok(match self.anchoring.clone() {
                Some(anchoring) => anchoring
                    .current()?
                    .identity
                    .as_ref()
                    .and_then(crate::ClientIdentity::spiffe_id),
                None => None,
            }),
        }
    }

    /// Server-only TLS to a peer whose CA certificates are `anchor`, through
    /// the Node host exchange. A host without the exchange refuses the call
    /// (no `fetch` fallback), identifying headers are never sent, and the
    /// destination and the certificate's host name are checked as on the native
    /// lane.
    #[cfg(feature = "node-exchange")]
    #[must_use]
    pub fn anchored(anchor: &crate::anchor::ServerAnchor) -> Self {
        Self {
            anchoring: Some(Anchoring {
                anchor: std::sync::Arc::new(anchor.clone()),
                identity: None,
                policing: None,
                bootstrap: false,
                rotating: None,
                #[cfg(feature = "operator-credential")]
                operator: None,
            }),
            ambient: None,
        }
    }

    /// The transport of an operator's tool through the Node host exchange: it
    /// sends the caller's `authorization` to one peer under the caller's anchor,
    /// with no client certificate.
    ///
    /// The peer's chain leads to `anchor`. Where `server_id` is given, the
    /// leaf's one URI subjectAltName is that SPIFFE ID, signed by a self-signed
    /// certificate of `anchor` directly or through intermediates that each name
    /// the bare trust domain or the organization holding the ID; origin's names
    /// pass none and the edge's only trust domain ones. The URL host names
    /// nothing.
    /// With no `server_id`, the leaf names the URL host and no intermediate of
    /// the path names a SPIFFE ID. A chain not proven to the anchor is
    /// `PEER_ANCHOR_REFUSED`; a proven peer that is not the one named is
    /// `PEER_IDENTITY_REFUSED`. Under Node the
    /// path is proven with Ed25519 and ECDSA P-256 with SHA-256 certificate
    /// signatures only.
    /// A `server_id` that is given and is not an exact SPIFFE ID refuses every
    /// call before any connection, as this client's own verdict.
    ///
    /// Only `https://` URIs without userinfo to a workload of the fleet are
    /// served, and the destination is checked as [`anchored`](Self::anchored)
    /// checks it. `authorization` is optional, marked sensitive and never
    /// logged. A request carrying a cookie, a relayed credential, a CSRF
    /// token, a cookie jar, a client presentation or a pinned peer set is
    /// refused before it is sent. The transport and its clones share no
    /// connection with any other transport. A browser refuses the call with
    /// `invalid_argument`. Rotation is a new transport from the new anchor.
    #[cfg(all(feature = "node-exchange", feature = "operator-credential"))]
    #[must_use]
    pub fn operator(anchor: &crate::anchor::ServerAnchor, server_id: Option<&str>) -> Self {
        let mut transport = Self::anchored(anchor);
        if let Some(anchoring) = &mut transport.anchoring {
            anchoring.operator = Some(std::sync::Arc::new(crate::node::Operator::new(server_id)));
        }
        transport
    }

    /// [`anchored`](Self::anchored), presenting `identity` as the client
    /// certificate. An identity that [expects a
    /// peer](crate::ClientIdentity::expecting_peer) admits the server by that
    /// SPIFFE ID in place of a name of the URL host. No ambient workload
    /// identity is read. A browser refuses the call with `invalid_argument`.
    #[cfg(feature = "node-exchange")]
    #[must_use]
    pub fn presenting(
        anchor: &crate::anchor::ServerAnchor,
        identity: &crate::ClientIdentity,
    ) -> Self {
        Self {
            anchoring: Some(Anchoring {
                anchor: std::sync::Arc::new(anchor.clone()),
                identity: Some(identity.clone()),
                policing: None,
                bootstrap: false,
                rotating: None,
                #[cfg(feature = "operator-credential")]
                operator: None,
            }),
            ambient: None,
        }
    }

    /// [`presenting`](Self::presenting) whatever `read` answers when a request
    /// is sent, so every connection the host opens presents the identity
    /// current at that time: a changed identity is a new connection. A request
    /// `read` refuses is not sent. The seam `CallEnv` builds on.
    ///
    /// # Errors
    ///
    /// `WORKLOAD_IDENTITY_UNAVAILABLE` on a host that is not Node.
    #[cfg(feature = "node-exchange")]
    #[doc(hidden)]
    pub fn presenting_each(
        anchor: &crate::anchor::ServerAnchor,
        read: impl Fn() -> Result<crate::ClientIdentity, ConnectError> + 'static,
    ) -> Result<Self, ConnectError> {
        if !crate::node::is_node() {
            return Err(crate::identity::Refusal::WorkloadIdentityUnavailable
                .into_error("a browser presents its own certificates"));
        }
        let mut transport = Self::anchored(anchor);
        if let Some(anchoring) = &mut transport.anchoring {
            anchoring.rotating = Some(std::sync::Arc::new(SendWrapper::new(Box::new(read))));
        }
        Ok(transport)
    }

    /// [`anchored`](Self::anchored), admitting a server by `policy` in place
    /// of a name of the URL host: its leaf presents exactly one URI
    /// subjectAltName, one `policy` accepts for a caller of no identity, and
    /// `policy` admits the verified chain. The host's chain verification and
    /// the destination rule run first and are unchanged. The transport and its
    /// clones share no connection with any other transport.
    #[cfg(feature = "node-exchange")]
    #[must_use]
    pub fn anchored_with(
        anchor: &crate::anchor::ServerAnchor,
        policy: std::sync::Arc<dyn crate::PeerPolicy>,
    ) -> Self {
        Self::anchored(anchor).policed(crate::policy::Policed::new(policy, None))
    }

    /// Server-only TLS through the Node host exchange to the one peer a caller
    /// without an identity yet has to reach, a workload of the fleet included:
    /// its chain leads to `anchor` and its leaf presents exactly one URI
    /// subjectAltName, equal to the SPIFFE ID `server_id`. That policy is
    /// built in. Everything else is as
    /// [`bootstrap_with`](Self::bootstrap_with) does it.
    #[cfg(feature = "node-exchange")]
    #[must_use]
    pub fn bootstrap(anchor: &crate::anchor::ServerAnchor, server_id: &str) -> Self {
        let policy = std::sync::Arc::new(crate::policy::ExactPeer(server_id.to_owned()));
        Self::bootstrap_with(anchor, policy)
    }

    /// [`anchored_with`](Self::anchored_with) for a caller without an identity
    /// yet: the server `policy` admits is called even when it is a workload of
    /// the fleet. Only `https` is dialed, a request carrying `authorization`, a
    /// cookie, a relayed credential, a CSRF token, a cookie jar, a client
    /// presentation or a pinned peer set is refused before it is sent, and the
    /// transport and its clones share no connection with any other transport.
    /// A browser refuses the call with `WORKLOAD_IDENTITY_UNAVAILABLE`.
    #[cfg(feature = "node-exchange")]
    #[must_use]
    pub fn bootstrap_with(
        anchor: &crate::anchor::ServerAnchor,
        policy: std::sync::Arc<dyn crate::PeerPolicy>,
    ) -> Self {
        let mut transport = Self::anchored_with(anchor, policy);
        if let Some(anchoring) = &mut transport.anchoring {
            anchoring.bootstrap = true;
        }
        transport
    }

    /// [`presenting`](Self::presenting), requiring `policy` of the server as
    /// [`anchored_with`](Self::anchored_with) does, with the SPIFFE ID of
    /// `identity`'s leaf as the caller's own. SPIFFE IDs `identity` expects
    /// are required as well. A request pinned to a peer set sends as
    /// `authorization` and `brefwiz-relayed-credential` the values its pin
    /// carries, if any, taken from nowhere else.
    #[cfg(feature = "node-exchange")]
    #[must_use]
    pub fn presenting_with(
        anchor: &crate::anchor::ServerAnchor,
        identity: &crate::ClientIdentity,
        policy: std::sync::Arc<dyn crate::PeerPolicy>,
    ) -> Self {
        let policed = crate::policy::Policed::new(policy, identity.spiffe_id());
        Self::presenting(anchor, identity).policed(policed)
    }

    /// The same anchored transport requiring `policed` of its peer too.
    #[cfg(feature = "node-exchange")]
    fn policed(mut self, policed: crate::policy::Policed) -> Self {
        if let Some(anchoring) = &mut self.anchoring {
            anchoring.policing = Some(std::sync::Arc::new(crate::node::Policing::new(policed)));
        }
        self
    }
}

impl fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpTransport")
            .field("mode", &"fetch")
            .finish_non_exhaustive()
    }
}

impl SendsThrough for HttpTransport {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        visit(self);
    }
}

impl ClientTransport for HttpTransport {
    type ResponseBody = FetchBody;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<FetchBody>, ConnectError>> {
        #[cfg(feature = "node-exchange")]
        let anchoring = match self.anchoring.clone().map(Anchoring::current).transpose() {
            Ok(anchoring) => anchoring,
            Err(refusal) => return Box::pin(std::future::ready(Err(refusal))),
        };
        Box::pin(SendWrapper::new(call(
            #[cfg(feature = "node-exchange")]
            anchoring,
            #[cfg(feature = "node-exchange")]
            self.ambient.clone(),
            request,
        )))
    }
}

/// The anchor of a server and optionally its SPIFFE ID, for a caller that holds
/// no client certificate. In the extensions of a request under Node, the request is sent
/// as [`HttpTransport::operator`] would send it. A transport with an anchor or
/// a peer policy of its own, an ambient one included, refuses it with
/// `failed_precondition` before any connection. The clones of one trust share
/// its connections, and a new one opens its own: hold one for as long as what
/// it states.
#[cfg(all(feature = "node-exchange", feature = "operator-credential"))]
#[derive(Clone)]
pub struct ServerTrust {
    transport: HttpTransport,
}

#[cfg(all(feature = "node-exchange", feature = "operator-credential"))]
impl ServerTrust {
    /// The server `anchor` vouches for, verified as
    /// [`HttpTransport::operator`] verifies it: under the SPIFFE ID
    /// `server_id` where one is given, under the URL host where none is.
    #[must_use]
    pub fn new<'a>(
        anchor: &crate::anchor::ServerAnchor,
        server_id: impl Into<Option<&'a str>>,
    ) -> Self {
        Self {
            transport: HttpTransport::operator(anchor, server_id.into()),
        }
    }

    /// The trust a host language describes in PEM text: `trust` is the closed
    /// CA set of the server.
    ///
    /// # Errors
    /// `UNUSABLE_ANCHOR` for a trust that is not a usable anchor.
    pub fn from_pem<'a>(
        trust: &[u8],
        server_id: impl Into<Option<&'a str>>,
    ) -> Result<Self, ConnectError> {
        let anchor = crate::anchor::ServerAnchor::from_pem(trust)
            .map_err(crate::anchor::AnchorError::into_error)?;
        Ok(Self::new(&anchor, server_id))
    }

    /// Refuses a server address, or a host, the trust cannot be used with.
    ///
    /// # Errors
    /// `invalid_argument` in a browser; `INSECURE_ANCHORED_PEER` for an
    /// address that is not `https` or carries userinfo;
    /// `PEER_DESTINATION_REFUSED` for one that is no workload of the fleet.
    pub fn admit(&self, base: &Uri) -> Result<(), ConnectError> {
        if !crate::node::is_node() {
            return Err(browser_verifies_its_own_servers());
        }
        crate::refuse_operator_url(base).map_or(Ok(()), Err)
    }
}

#[cfg(all(feature = "node-exchange", feature = "operator-credential"))]
impl fmt::Debug for ServerTrust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerTrust").finish_non_exhaustive()
    }
}

/// What a request is anchored to once its own [`ServerTrust`], if any, and the
/// operator refusals are applied.
#[cfg(all(feature = "node-exchange", feature = "operator-credential"))]
fn operator_applied(
    anchoring: Option<Anchoring>,
    ambient: bool,
    head: &Parts,
) -> Result<Option<Anchoring>, ConnectError> {
    let anchoring = match (anchoring, head.extensions.get::<ServerTrust>()) {
        (own, None) => own,
        (None, Some(trust)) if !ambient => trust.transport.anchoring.clone(),
        _ => {
            return Err(ConnectError::failed_precondition(
                "the transport keeps to its own trust and identity: the request states a server trust",
            )
            .with_source(api_bones::connect::LocalPeerRefusal::new()));
        }
    };
    if anchoring.as_ref().is_some_and(Anchoring::operated)
        && let Some(refusal) = crate::refuse_operator_url(&head.uri)
            .or_else(|| crate::refuse_beside_operator(&head.headers, &head.extensions))
            .or_else(|| {
                let operator = anchoring.as_ref()?.operator.as_ref()?;
                operator.server_id().and_then(crate::refuse_operator_id)
            })
    {
        return Err(refusal);
    }
    Ok(anchoring)
}

/// The refusal of a host that verifies the servers it connects to itself.
#[cfg(feature = "node-exchange")]
fn browser_verifies_its_own_servers() -> ConnectError {
    ConnectError::invalid_argument(
        "a browser verifies its own servers: a server trust is for a host that is not one",
    )
    .with_source(api_bones::connect::LocalPeerRefusal::new())
}

/// Which of a service's two paths a request takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    /// The session-bearing path.
    Session,
    /// The public read path, under a `public` first path segment.
    Public,
}

impl Lane {
    fn of(uri: &Uri) -> Self {
        if crate::takes_session_path(uri) {
            Self::Session
        } else {
            Self::Public
        }
    }

    const fn credentials(self) -> RequestCredentials {
        match self {
            Self::Session => RequestCredentials::Include,
            Self::Public => RequestCredentials::Omit,
        }
    }
}

/// A request as `fetch` will take it: the body is buffered, so a replay can
/// send it again.
pub(crate) struct Outgoing {
    pub(crate) method: Method,
    pub(crate) uri: Uri,
    pub(crate) headers: HeaderMap,
    pub(crate) payload: Bytes,
    /// The request carries [`Background`](crate::Background).
    #[cfg(feature = "node-exchange")]
    pub(crate) background: bool,
    lane: Lane,
}

async fn call(
    #[cfg(feature = "node-exchange")] anchoring: Option<Anchoring>,
    #[cfg(feature = "node-exchange")] ambient: Option<std::sync::Arc<crate::node::Ambient>>,
    request: Request<ClientBody>,
) -> Result<Response<FetchBody>, ConnectError> {
    let (mut head, body) = request.into_parts();
    let remaining = deadline::bound(&mut head.headers, &head.extensions)?;
    let payload = body.collect().await?.to_bytes();
    #[cfg(feature = "node-exchange")]
    let recorder = head.extensions.get::<crate::WireRecorder>().cloned();
    deadline::within(
        remaining,
        exchange(
            #[cfg(feature = "node-exchange")]
            anchoring,
            #[cfg(feature = "node-exchange")]
            ambient,
            head,
            payload,
        ),
        |refusal| {
            // The attempt is dropped by now, and its abort recorded what it
            // rode.
            #[cfg(feature = "node-exchange")]
            if let Some(facts) = recorder.as_ref().and_then(crate::WireRecorder::recorded) {
                return crate::wire::Carried::attach(refusal, facts);
            }
            refusal
        },
    )
    .await
}

/// Sends the request, with the CSRF echo of its lane, up to the response head.
async fn exchange(
    #[cfg(feature = "node-exchange")] anchoring: Option<Anchoring>,
    #[cfg(feature = "node-exchange")] ambient: Option<std::sync::Arc<crate::node::Ambient>>,
    head: Parts,
    payload: Bytes,
) -> Result<Response<FetchBody>, ConnectError> {
    let lane = Lane::of(&head.uri);
    #[cfg(feature = "node-exchange")]
    if anchoring.as_ref().is_some_and(|own| own.bootstrap)
        && let Some(refusal) = crate::identified_refusal(&head.headers, &head.extensions)
    {
        return Err(refusal);
    }
    // A presentation would replace the workload identity and its policy.
    #[cfg(feature = "node-exchange")]
    if ambient.is_some() && head.extensions.get::<crate::ClientPresentation>().is_some() {
        return Err(ConnectError::failed_precondition(
            "the transport keeps to the workload identity and its peer policy: the request presents a client identity",
        ));
    }
    #[cfg(all(feature = "node-exchange", feature = "operator-credential"))]
    let anchoring = operator_applied(anchoring, ambient.is_some(), &head)?;
    #[cfg(feature = "node-exchange")]
    let pin = head.extensions.get::<crate::PeerPin>().cloned();
    // An anchored transport keeps to its own anchor, identity and policy and
    // refuses a request presenting another anchor or identity. A pinned set is
    // required of the peer on top of both.
    #[cfg(feature = "node-exchange")]
    let anchoring = match (
        anchoring,
        head.extensions.get::<crate::ClientPresentation>(),
    ) {
        (Some(mut own), Some(presented)) => {
            presented.agrees_with(
                &own.anchor,
                own.identity.as_ref(),
                own.policing.as_deref().map(crate::node::Policing::policed),
                pin.as_ref(),
            )?;
            if let (Some(pin), Some(identity)) = (&pin, &own.identity) {
                own.identity = Some(pin.expected_of(identity)?);
            }
            Some(own)
        }
        (None, Some(presented)) => {
            let mut own = presented.transport().anchoring.clone();
            if let Some(own) = &mut own
                && let (Some(pin), Some(identity)) = (&pin, &own.identity)
            {
                own.identity = Some(pin.expected_of(identity)?);
            }
            own
        }
        // A transport's own anchor is no root of a pinned set: the session
        // states it.
        (Some(_), None) if pin.is_some() => {
            return Err(crate::identity::Refusal::PeerSetUnanchored
                .into_error("the request is pinned and presents no client identity to root it"));
        }
        (own, None) => own,
    };
    #[cfg(feature = "node-exchange")]
    let visit = crate::cookies::Visit::of(
        &head.extensions,
        &head.method,
        &head.uri,
        anchoring.is_some() || pin.is_some(),
    );
    #[cfg(feature = "node-exchange")]
    let jarred = head.extensions.get::<crate::CookieJar>().is_some();
    #[cfg(feature = "node-exchange")]
    let recorder = head.extensions.get::<crate::WireRecorder>().cloned();
    #[cfg(feature = "node-exchange")]
    let background = head.extensions.get::<crate::Background>().is_some();
    let mut outgoing = Outgoing {
        #[cfg(feature = "node-exchange")]
        background,
        method: head.method,
        uri: head.uri,
        headers: head.headers,
        payload,
        lane,
    };
    #[cfg(feature = "node-exchange")]
    let anchored = anchoring.is_some();
    #[cfg(not(feature = "node-exchange"))]
    let anchored = false;
    #[cfg(feature = "node-exchange")]
    let pinned = pin.is_some();
    #[cfg(not(feature = "node-exchange"))]
    let pinned = false;
    #[cfg(feature = "node-exchange")]
    let operated = anchoring.as_ref().is_some_and(Anchoring::operated);
    #[cfg(not(feature = "node-exchange"))]
    let operated = false;
    // An operator's `authorization` is the caller's own, on every lane; every
    // other identifying header is already refused.
    if operated {
        if let Some(value) = outgoing.headers.get_mut(http::header::AUTHORIZATION) {
            value.set_sensitive(true);
        }
    } else if lane == Lane::Public || anchored || pinned {
        strip_identifying(&mut outgoing.headers);
    }
    // The pin is the only source of a pinned request's credential headers.
    #[cfg(feature = "node-exchange")]
    if let Some(pin) = pin.as_ref().filter(|_| lane == Lane::Session) {
        pin.write_carried(&mut outgoing.headers);
    }
    // Under Node there is no browser session: a request's own cookie jar is
    // its session. A call that needs an identity or a trust of its own, or one
    // to the fleet, is the host exchange's and never reaches `fetch`.
    #[cfg(feature = "node-exchange")]
    if crate::node::is_node() {
        if crate::identity::takes_node_exchange(
            anchoring.is_some() || ambient.is_some() || pin.is_some(),
            outgoing.uri.scheme_str().unwrap_or_default(),
            outgoing.uri.host().unwrap_or_default(),
        ) {
            return crate::node::send(
                anchoring.as_ref(),
                ambient.as_deref(),
                pin.as_ref(),
                &outgoing,
                visit,
                recorder,
            )
            .await;
        }
        // One process serves many callers: without a jar of its own, a request
        // takes no token from the page store, leaves none there and is sent
        // once.
        return match visit {
            Some(visit) => fetch_visit(outgoing, visit).await,
            None => into_response(&fetch_head(&outgoing).await?),
        };
    } else {
        // `fetch` would ask no policy.
        if ambient.is_some() {
            return Err(crate::identity::no_workload_identity(
                outgoing.uri.host().unwrap_or_default(),
            ));
        }
        if jarred {
            return Err(ConnectError::failed_precondition(
                "a browser keeps its own cookies: a cookie jar is for a host that is not one",
            ));
        }
        if anchoring.as_ref().is_some_and(|own| own.bootstrap) {
            return Err(crate::identity::no_workload_identity(
                outgoing.uri.host().unwrap_or_default(),
            )
            .with_source(api_bones::connect::LocalPeerRefusal::new()));
        }
        if operated {
            return Err(browser_verifies_its_own_servers());
        }
        if anchoring.is_some_and(|pinned| pinned.identity.is_some()) {
            return Err(crate::client_identity::browser_refusal());
        }
        // Deno, Bun, a Node process that fakes a browser global and any other
        // non-browser host have no exchange on this lane; an in-fleet URL
        // needs the workload identity only the Node exchange provides.
        if anchored {
            return Err(crate::identity::Refusal::UnusableAnchor
                .into_error("an anchored peer needs the Node host exchange; this host has none"));
        }
        if refuses_fleet() {
            refuse_in_fleet(&outgoing.uri)?;
        }
        // `fetch` would verify no pinned set.
        if pin.is_some() {
            return Err(crate::identity::Refusal::PeerSetUnanchored
                .into_error("a pinned peer set needs the Node host exchange; this host has none"));
        }
    }
    let origin = origin_of(&outgoing.uri);
    if lane == Lane::Session {
        let echoed = csrf_token(&origin).and_then(|token| HeaderValue::from_str(&token).ok());
        if let Some(token) = echoed {
            outgoing.headers.insert(CSRF_HEADER, token);
        }
    }

    let mut response = fetch_head(&outgoing).await?;
    if lane == Lane::Session {
        let sent = outgoing
            .headers
            .get(CSRF_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        learn(&origin, &response);
        let fresh = csrf_of(&response);
        if let Some(token) = replay_token(response.status(), fresh.as_deref(), sent.as_deref()) {
            discard(&response);
            outgoing.headers.insert(CSRF_HEADER, token);
            response = fetch_head(&outgoing).await?;
            learn(&origin, &response);
        }
    }
    into_response(&response)
}

/// Sends a request as the session of `visit` through Node's `fetch`: the jar
/// states the `cookie` and CSRF headers, keeps what the response sets, and a
/// refusal handing over a new token is replayed once. The page's CSRF tokens
/// are neither sent nor learned. A stream the peer refused unprocessed is sent
/// once more, taking the request's one replay.
#[cfg(feature = "node-exchange")]
async fn fetch_visit(
    mut outgoing: Outgoing,
    mut visit: crate::cookies::Visit,
) -> Result<Response<FetchBody>, ConnectError> {
    // Refused before anything is sent: a response whose cookies cannot be read
    // must not follow a request the server has processed.
    require_get_set_cookie()?;
    let unstated = outgoing.headers.clone();
    visit.state(&mut outgoing.headers);
    let sent = api_bones_rt::Instant::now();
    let first = match fetch_response(&outgoing).await {
        Ok(response) => {
            let answer = answer_with_cookies(&response)?;
            if !visit.keep(answer.status(), answer.headers()) {
                return Ok(answer);
            }
            Ok(answer)
        }
        Err(Unanswered::Failed(error)) if refused_unprocessed(&error) => {
            Err(Unanswered::Failed(error))
        }
        Err(failure) => return Err(failure.with_causes()),
    };
    let Some(again) = crate::node::replay_headers(&unstated, sent) else {
        return first.map_err(Unanswered::with_causes);
    };
    // Dropping the refused response cancels its body.
    drop(first);
    outgoing.headers = again;
    visit.state(&mut outgoing.headers);
    let response = fetch_response(&outgoing)
        .await
        .map_err(Unanswered::with_causes)?;
    let answer = answer_with_cookies(&response)?;
    visit.keep(answer.status(), answer.headers());
    Ok(answer)
}

/// A failed fetch and the causes under it, outermost first.
#[cfg(feature = "node-exchange")]
fn cause_chain(error: &JsValue) -> impl Iterator<Item = JsValue> {
    std::iter::successors(Some(error.clone()), |link| {
        Reflect::get(link, &JsValue::from_str("cause"))
            .ok()
            .filter(JsValue::is_object)
    })
    .take(8)
}

/// Whether Node's `fetch` failed on an HTTP/2 stream closed with
/// `REFUSED_STREAM` (code 7), which proves the request never ran: the rule the
/// native transport's `never_ran` applies to that reset. Node and undici state
/// the code only in the message of a cause.
#[cfg(feature = "node-exchange")]
fn refused_unprocessed(error: &JsValue) -> bool {
    cause_chain(error).any(|link| {
        matches!(
            Reflect::get(&link, &JsValue::from_str("message"))
                .ok()
                .and_then(|message| message.as_string())
                .as_deref(),
            Some(
                "Stream closed with error code NGHTTP2_REFUSED_STREAM"
                    | "HTTP/2: \"stream error\" received - code 7"
            )
        )
    })
}

/// Refuses a host whose `Headers` cannot state each cookie of a response.
#[cfg(feature = "node-exchange")]
fn require_get_set_cookie() -> Result<(), ConnectError> {
    ["Headers", "prototype", "getSetCookie"]
        .iter()
        .try_fold(JsValue::from(js_sys::global()), |at, key| {
            Reflect::get(&at, &JsValue::from_str(key)).ok()
        })
        .filter(JsValue::is_function)
        .map(drop)
        .ok_or_else(no_get_set_cookie)
}

#[cfg(feature = "node-exchange")]
fn no_get_set_cookie() -> ConnectError {
    ConnectError::failed_precondition(
        "this host's fetch has no Headers.getSetCookie, which a cookie jar needs",
    )
}

/// [`into_response`] with one `set-cookie` header per cookie, as
/// `Headers.getSetCookie()` states them.
#[cfg(feature = "node-exchange")]
fn answer_with_cookies(response: &web_sys::Response) -> Result<Response<FetchBody>, ConnectError> {
    let mut answer = into_response(response)?;
    let headers: JsValue = response.headers().into();
    let lines = Reflect::get(&headers, &JsValue::from_str("getSetCookie"))
        .ok()
        .and_then(|value| value.dyn_into::<Function>().ok())
        .ok_or_else(no_get_set_cookie)?
        .call0(&headers)
        .map_err(|error| js_error(&error))?;
    answer.headers_mut().remove(http::header::SET_COOKIE);
    for line in js_sys::Array::from(&lines).iter() {
        if let Some(mut value) = line
            .as_string()
            .and_then(|line| HeaderValue::from_str(&line).ok())
        {
            value.set_sensitive(true);
            answer.headers_mut().append(http::header::SET_COOKIE, value);
        }
    }
    Ok(answer)
}

/// Calls `fetch` and waits for the response head. Dropping the future before
/// the head arrives aborts the fetch.
async fn fetch_head(outgoing: &Outgoing) -> Result<web_sys::Response, ConnectError> {
    fetch_response(outgoing)
        .await
        .map_err(Unanswered::into_error)
}

/// Why a fetch yielded no response head.
enum Unanswered {
    /// The transport could not call `fetch`.
    Unstarted(ConnectError),
    /// What `fetch` threw or rejected with.
    Failed(JsValue),
}

impl Unanswered {
    fn into_error(self) -> ConnectError {
        match self {
            Self::Unstarted(error) => error,
            Self::Failed(error) => js_error(&error),
        }
    }

    /// [`into_error`](Self::into_error), naming each cause of a failed fetch.
    /// A cause that speaks of a header is named without its message, which can
    /// quote the header's value.
    #[cfg(feature = "node-exchange")]
    fn with_causes(self) -> ConnectError {
        let Self::Failed(error) = &self else {
            return self.into_error();
        };
        let causes: String = cause_chain(error)
            .skip(1)
            .map(|link| {
                let text = |key: &str| {
                    Reflect::get(&link, &JsValue::from_str(key))
                        .ok()
                        .and_then(|value| value.as_string())
                        .unwrap_or_default()
                };
                let mut message = text("message");
                if message.to_ascii_lowercase().contains("header") {
                    message.clear();
                }
                format!("; cause: {} {} {message}", text("name"), text("code"))
            })
            .collect();
        let mut failure = self.into_error();
        if let Some(message) = &mut failure.message {
            message.push_str(&causes);
        }
        failure
    }
}

/// [`fetch_head`], keeping what `fetch` failed with.
async fn fetch_response(outgoing: &Outgoing) -> Result<web_sys::Response, Unanswered> {
    let guard = AbortOnDrop::new().map_err(Unanswered::Unstarted)?;
    let init = request_init(outgoing, &guard.controller.signal()).map_err(Unanswered::Unstarted)?;
    let fetch = global_fetch().map_err(Unanswered::Unstarted)?;
    let global = js_sys::global();
    let promise = fetch
        .call2(
            &global,
            &JsValue::from_str(&outgoing.uri.to_string()),
            &init,
        )
        .map_err(Unanswered::Failed)?;
    let response = JsFuture::from(promise.unchecked_into::<Promise>())
        .await
        .map_err(Unanswered::Failed)?;
    guard.disarm();
    Ok(response.unchecked_into())
}

/// Aborts the fetch it was made for unless disarmed, so a dropped call
/// frees its connection.
pub(crate) struct AbortOnDrop {
    pub(crate) controller: AbortController,
    armed: bool,
}

impl AbortOnDrop {
    pub(crate) fn new() -> Result<Self, ConnectError> {
        let controller = AbortController::new().map_err(|error| js_error(&error))?;
        Ok(Self {
            controller,
            armed: true,
        })
    }

    pub(crate) fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.controller.abort();
        }
    }
}

fn request_init(outgoing: &Outgoing, signal: &AbortSignal) -> Result<JsValue, ConnectError> {
    let headers = Headers::new().map_err(|error| js_error(&error))?;
    for (name, value) in &outgoing.headers {
        headers
            .append(name.as_str(), &String::from_utf8_lossy(value.as_bytes()))
            .map_err(|error| js_error(&error))?;
    }
    let init = RequestInit::new();
    init.set_method(outgoing.method.as_str());
    init.set_headers_headers(&headers);
    init.set_credentials(outgoing.lane.credentials());
    init.set_redirect(unfollowed_redirect());
    init.set_signal(Some(signal));
    let reads = outgoing.method == Method::GET;
    if reads && outgoing.lane == Lane::Session {
        init.set_cache(RequestCache::NoCache);
    }
    if !reads && outgoing.method != Method::HEAD && !outgoing.payload.is_empty() {
        init.set_body_opt_u8_array(Some(&Uint8Array::from(&outgoing.payload[..])));
    }
    Ok(init.into())
}

/// A redirect is never followed: it would carry the call's credentials and CSRF
/// token to another origin. Node hands the 3xx back as the response; every
/// other host fails the fetch.
fn unfollowed_redirect() -> RequestRedirect {
    #[cfg(feature = "node-exchange")]
    if crate::node::is_node() {
        return RequestRedirect::Manual;
    }
    RequestRedirect::Error
}

/// `globalThis.fetch`, read on every call.
fn global_fetch() -> Result<Function, ConnectError> {
    Reflect::get(&js_sys::global(), &JsValue::from_str("fetch"))
        .ok()
        .and_then(|value| value.dyn_into::<Function>().ok())
        .ok_or_else(|| ConnectError::unavailable("globalThis.fetch is not a function in this host"))
}

/// A failure the host raised: an abort is `canceled`, anything else (a fetch
/// `TypeError` included) is `unavailable`.
pub(crate) fn js_error(error: &JsValue) -> ConnectError {
    let text = |key: &str| {
        Reflect::get(error, &JsValue::from_str(key))
            .ok()
            .and_then(|value| value.as_string())
    };
    let message = text("message").unwrap_or_else(|| "the host's fetch failed".to_owned());
    match text("name").as_deref() {
        Some("AbortError" | "TimeoutError") => ConnectError::canceled(message),
        _ => ConnectError::unavailable(message),
    }
}

/// The CSRF token a response carries.
fn csrf_of(response: &web_sys::Response) -> Option<String> {
    response
        .headers()
        .get(CSRF_HEADER)
        .ok()
        .flatten()
        .filter(|token| !token.is_empty())
}

/// Keeps the token a response carries, whatever its status, and drops the
/// origin's token when a 401 carries none. A revoked session still in its
/// renewal window is handed a token on the 401, which the refresh must echo.
fn learn(origin: &str, response: &web_sys::Response) {
    if let Some(token) = csrf_of(response) {
        remember_csrf(origin, &token);
    } else if response.status() == 401 {
        forget_csrf(origin);
    }
}

/// The token to replay a refused call with, or `None` when it must not be
/// replayed: exactly when the refusal is a 403 carrying a token different from
/// the one sent (including when none was sent). `api-bones-connect` states the
/// same rule as `csrf_replay_token`; it depends on this crate, so it cannot be
/// imported here.
fn replay_token(status: u16, refusal: Option<&str>, sent: Option<&str>) -> Option<HeaderValue> {
    let token =
        refusal.filter(|token| status == 403 && !token.is_empty() && Some(*token) != sent)?;
    HeaderValue::from_str(token).ok()
}

/// Releases the body of a response nobody will read.
fn discard(response: &web_sys::Response) {
    if let Some(body) = response.body() {
        cancel_in_background(body.cancel());
    }
}

/// Lets a cancellation finish without the caller waiting for it; a rejection
/// (the stream already errored) is of no interest.
fn cancel_in_background(cancelled: Promise) {
    wasm_bindgen_futures::spawn_local(async move {
        let _outcome = JsFuture::from(cancelled).await;
    });
}

fn origin_of(uri: &Uri) -> String {
    match (uri.scheme_str(), uri.authority()) {
        (Some(scheme), Some(authority)) => format!("{scheme}://{authority}"),
        _ => String::new(),
    }
}

/// Builds the response the codec layer reads. The host has already inflated
/// the body, so `Content-Encoding` and `Content-Length` no longer describe it
/// and are not carried over.
fn into_response(response: &web_sys::Response) -> Result<Response<FetchBody>, ConnectError> {
    let status = StatusCode::from_u16(response.status())
        .map_err(|_| ConnectError::internal("the host answered a status outside 100-999"))?;
    let mut headers = HeaderMap::new();
    let entries = response.headers();
    let iterator = js_sys::try_iter(&entries).map_err(|error| js_error(&error))?;
    for entry in iterator.into_iter().flatten() {
        let entry = entry.map_err(|error| js_error(&error))?;
        if let Some((name, value)) = header_of(&entry)
            && name != CONTENT_ENCODING
            && name != CONTENT_LENGTH
        {
            headers.append(name, value);
        }
    }
    let mut answer = Response::new(FetchBody::new(response.body()));
    *answer.status_mut() = status;
    *answer.headers_mut() = headers;
    Ok(answer)
}

/// A `[name, value]` entry of a `Headers` iteration, when both are valid.
pub(crate) fn header_of(entry: &JsValue) -> Option<(HeaderName, HeaderValue)> {
    let text = |index: f64| Reflect::get_f64(entry, index).ok()?.as_string();
    let name = HeaderName::from_bytes(text(0.0)?.as_bytes()).ok()?;
    let value = HeaderValue::from_str(&text(1.0)?).ok()?;
    Some((name, value))
}

/// The page's CSRF token for `origin`.
fn csrf_token(origin: &str) -> Option<String> {
    Reflect::get(&csrf_tokens(), &JsValue::from_str(origin))
        .ok()
        .and_then(|value| value.as_string())
        .filter(|token| !token.is_empty())
}

fn remember_csrf(origin: &str, token: &str) {
    let _stored = Reflect::set(
        &csrf_tokens(),
        &JsValue::from_str(origin),
        &JsValue::from_str(token),
    );
}

/// The page's CSRF token of the origin `base` names; `None` when the page holds
/// none for it. It is the synchronizer the BFF issued to the page's session.
#[must_use]
pub fn session_csrf(base: &Uri) -> Option<String> {
    csrf_token(&origin_of(base))
}

/// Forgets the page's CSRF token of the origin `base` names, for example when
/// the session behind it ended.
pub fn forget_session_csrf(base: &Uri) {
    forget_csrf(&origin_of(base));
}

fn forget_csrf(origin: &str) {
    let _deleted = Reflect::delete_property(&csrf_tokens(), &JsValue::from_str(origin));
}

/// The per-origin token object inside the page-shared slot, made on first use
/// by whichever wasm module of the page gets here first.
fn csrf_tokens() -> Object {
    let slot: JsValue = Symbol::for_(PAGE_SHARED).into();
    let shared = child(&js_sys::global(), &slot);
    child(&shared, &JsValue::from_str("csrfTokens"))
}

/// The object at `parent[key]`, created when there is none.
fn child(parent: &JsValue, key: &JsValue) -> Object {
    let existing = Reflect::get(parent, key)
        .ok()
        .and_then(|value| value.dyn_into::<Object>().ok());
    if let Some(existing) = existing {
        return existing;
    }
    let created = Object::new();
    let _stored = Reflect::set(parent, key, &created);
    created
}

/// A fetch response body, read through its `ReadableStreamDefaultReader`.
///
/// Dropping it before the stream ended cancels the reader, which stops the
/// transfer.
pub struct FetchBody {
    reading: SendWrapper<Reading>,
}

impl FetchBody {
    pub(crate) fn new(stream: Option<ReadableStream>) -> Self {
        let reader = stream.map(|stream| stream.get_reader().unchecked_into());
        Self {
            reading: SendWrapper::new(Reading {
                reader,
                pending: None,
                #[cfg(feature = "node-exchange")]
                held: None,
                #[cfg(feature = "node-exchange")]
                reporting: None,
            }),
        }
    }

    /// Keeps `held` alive until the body is dropped.
    #[cfg(feature = "node-exchange")]
    pub(crate) fn holding(mut self, held: std::rc::Rc<dyn std::any::Any>) -> Self {
        self.reading.held = Some(held);
        self
    }

    /// States the socket facts of a failed read, as `reporting` completes them.
    #[cfg(feature = "node-exchange")]
    pub(crate) fn reporting(mut self, reporting: crate::node::Reporting) -> Self {
        self.reading.reporting = Some(reporting);
        self
    }
}

impl fmt::Debug for FetchBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchBody").finish_non_exhaustive()
    }
}

impl Body for FetchBody {
    type Data = Bytes;
    type Error = ConnectError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, ConnectError>>> {
        self.get_mut().reading.poll_next(cx)
    }
}

struct Reading {
    /// `None` once the stream ended or failed.
    reader: Option<ReadableStreamDefaultReader>,
    /// The read in flight, kept across polls.
    pending: Option<Pin<Box<JsFuture>>>,
    /// What the response needs for as long as it is read.
    #[cfg(feature = "node-exchange")]
    held: Option<std::rc::Rc<dyn std::any::Any>>,
    #[cfg(feature = "node-exchange")]
    reporting: Option<crate::node::Reporting>,
}

impl Reading {
    fn poll_next(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, ConnectError>>> {
        let Some(reader) = &self.reader else {
            return Poll::Ready(None);
        };
        let pending = self
            .pending
            .get_or_insert_with(|| Box::pin(JsFuture::from(reader.read())));
        let outcome = ready!(pending.as_mut().poll(cx));
        self.pending = None;
        let chunk = match outcome {
            Ok(chunk) => chunk,
            Err(error) => {
                self.reader = None;
                let failure = js_error(&error);
                #[cfg(feature = "node-exchange")]
                let failure = match &self.reporting {
                    Some(reporting) => reporting.attach(failure, &error, None, None),
                    None => failure,
                };
                return Poll::Ready(Some(Err(failure)));
            }
        };
        let done = Reflect::get(&chunk, &JsValue::from_str("done"))
            .ok()
            .and_then(|done| done.as_bool())
            .unwrap_or(true);
        if done {
            self.reader = None;
            return Poll::Ready(None);
        }
        let value = Reflect::get(&chunk, &JsValue::from_str("value")).unwrap_or(JsValue::UNDEFINED);
        match value.dyn_into::<Uint8Array>() {
            Ok(bytes) => Poll::Ready(Some(Ok(Frame::data(Bytes::from(bytes.to_vec()))))),
            Err(_) => {
                self.reader = None;
                Poll::Ready(Some(Err(ConnectError::internal(
                    "the host's response stream produced a chunk that is not bytes",
                ))))
            }
        }
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            cancel_in_background(reader.cancel());
        }
    }
}

/// Whether this host must not carry an in-fleet call on the `fetch` lane.
#[cfg(feature = "node-exchange")]
fn refuses_fleet() -> bool {
    let global: JsValue = js_sys::global().into();
    crate::identity::fetch_lane_refuses_fleet(crate::node::has_node_version(), |name| {
        Reflect::get(&global, &JsValue::from_str(name)).is_ok_and(|v| !v.is_undefined())
    })
}

/// Refuses an in-fleet URL on a host that cannot carry the workload identity,
/// before any request is sent.
#[cfg(feature = "node-exchange")]
fn refuse_in_fleet(uri: &Uri) -> Result<(), ConnectError> {
    crate::identity::refuse_without_identity(
        uri.scheme_str().unwrap_or("https"),
        uri.host().unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    fn refusal(token: Option<&str>) -> web_sys::Response {
        Function::new_with_args(
            "token",
            "return new Response(null, \
             { status: 401, headers: token ? { 'x-csrf-token': token } : {} });",
        )
        .call1(
            &JsValue::NULL,
            &token.map_or(JsValue::NULL, JsValue::from_str),
        )
        .expect("the host builds a Response")
        .unchecked_into()
    }

    #[wasm_bindgen_test]
    fn a_401_handing_back_a_token_keeps_it() {
        let origin = "https://kept-on-401.example";
        remember_csrf(origin, "old");
        learn(origin, &refusal(Some("back")));
        assert_eq!(csrf_token(origin).as_deref(), Some("back"));
        forget_csrf(origin);
    }

    #[wasm_bindgen_test]
    fn a_401_without_a_token_drops_the_held_one() {
        let origin = "https://dropped-on-401.example";
        remember_csrf(origin, "old");
        learn(origin, &refusal(None));
        assert_eq!(csrf_token(origin), None);
    }
}

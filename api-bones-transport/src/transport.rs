// SPDX-License-Identifier: MIT
//! [`HttpTransport`]: the h2 client behind every fleet Connect client.
//!
//! A request carrying a [`Deadline`](crate::Deadline) extension has its
//! timeout header set to the time remaining and gets `deadline_exceeded`
//! when that time passes before the response head arrives. One carrying a
//! [`CookieJar`](crate::CookieJar) is sent as the session the jar holds. One
//! carrying a [`ClientPresentation`](crate::ClientPresentation) is sent over
//! the connections that present its certificate; an anchored transport refuses
//! one naming another anchor or identity.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use connectrpc::ConnectError;
use connectrpc::client::{
    BoxFuture, ClientBody, ClientTransport, DEFAULT_ESTABLISHMENT_TIMEOUT,
    DEFAULT_TCP_CONNECT_TIMEOUT,
};
use connectrpc::rustls::ClientConfig;
use http::{Request, Response, Uri};

use crate::anchor::{self, ServerAnchor};
use crate::body::ResponseBody;
use crate::client_identity::{ClientIdentity, ClientPresentation};
use crate::conn::Lifecycle;
use crate::connector::Connector;
use crate::cookies::Visit;
use crate::policy::{PeerPolicy, Policed};
use crate::pool::Pool;
use crate::{FLEET_CONNECT_BOUND, deadline, driver, replay};

/// The fleet's Connect client transport: HTTP/2 only, one connection per
/// peer, a request that never ran replayed once, connections driven by the
/// process driver runtime. See the [crate documentation](crate).
///
/// Clones share one connection pool.
#[derive(Clone)]
pub struct HttpTransport {
    mode: Mode,
    pool: Arc<Pool>,
    /// The trust and identity an anchored transport keeps to.
    anchoring: Option<Arc<(Arc<ServerAnchor>, Option<ClientIdentity>)>>,
}

impl HttpTransport {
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
        let (tcp, establishment) = Mode::Anchored.bounds();
        let anchor = Arc::new(anchor.clone());
        let connector = Connector::anchored(Arc::clone(&anchor), tcp, establishment);
        Self::over_anchor(connector, anchor, None)
    }

    /// [`anchored`](Self::anchored), presenting `identity` as the client
    /// certificate. Everything else is as there: the anchor is the only trust,
    /// identifying headers and cookie jars are never sent, and the destination
    /// is checked. An identity that [expects a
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
        let (tcp, establishment) = Mode::Anchored.bounds();
        let anchor = Arc::new(anchor.clone());
        let connector = Connector::anchored(Arc::clone(&anchor), tcp, establishment)
            .presenting(identity.clone());
        Self::over_anchor(connector, anchor, Some(identity.clone()))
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
        let (tcp, establishment) = Mode::Anchored.bounds();
        let anchor = Arc::new(anchor.clone());
        let connector = Connector::anchored(Arc::clone(&anchor), tcp, establishment)
            .policed(Policed::new(policy, None));
        Self::over_anchor(connector, anchor, None)
    }

    /// [`presenting`](Self::presenting), requiring `policy` of the server as
    /// [`anchored_with`](Self::anchored_with) does, with the SPIFFE ID of
    /// `identity`'s leaf as the caller's own. SPIFFE IDs `identity` expects
    /// are required as well.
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
        let (tcp, establishment) = Mode::Anchored.bounds();
        let anchor = Arc::new(anchor.clone());
        let connector = Connector::anchored(Arc::clone(&anchor), tcp, establishment)
            .presenting(identity.clone())
            .policed(Policed::new(policy, identity.spiffe_id()));
        Self::over_anchor(connector, anchor, Some(identity.clone()))
    }

    fn over_anchor(
        connector: Connector,
        anchor: Arc<ServerAnchor>,
        identity: Option<ClientIdentity>,
    ) -> Self {
        driver::handle();
        Self {
            mode: Mode::Anchored,
            anchoring: Some(Arc::new((anchor, identity))),
            pool: Arc::new(Pool::new(connector, Mode::Anchored.lifecycle())),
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
        Self {
            mode,
            anchoring: None,
            pool: Arc::new(Pool::new(
                Connector::new(tls, tcp, establishment),
                mode.lifecycle(),
            )),
        }
    }
}

impl fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpTransport")
            .field("mode", &self.mode.as_str())
            .finish_non_exhaustive()
    }
}

impl ClientTransport for HttpTransport {
    type ResponseBody = ResponseBody;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<ResponseBody>, ConnectError>> {
        // An anchored transport keeps to its own anchor and identity and
        // refuses a request presenting others; any other hands a presenting
        // request on whole, so it never leaves without the certificate.
        if let Some(presented) = request.extensions().get::<ClientPresentation>() {
            let Some(own) = &self.anchoring else {
                let presenting = presented.transport().clone();
                return presenting.send(request);
            };
            if let Err(refusal) = presented.agrees_with(&own.0, own.1.as_ref()) {
                return Box::pin(std::future::ready(Err(refusal)));
            }
        }
        if let Some(refusal) = self.mode.refuse(request.uri()) {
            return Box::pin(std::future::ready(Err(refusal)));
        }
        let (mut head, body) = request.into_parts();
        if self.mode == Mode::Anchored {
            crate::strip_identifying(&mut head.headers);
        }
        let remaining = match deadline::bound(&mut head.headers, &head.extensions) {
            Ok(remaining) => remaining,
            Err(expired) => return Box::pin(std::future::ready(Err(expired))),
        };
        let anchored = self.mode == Mode::Anchored;
        let visit = Visit::of(&head.extensions, &head.method, &head.uri, anchored);
        let request = Request::from_parts(head, body);
        Box::pin(deadline::within(
            remaining,
            replay::send(Arc::clone(&self.pool), request, visit),
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Fleet,
    Tls,
    Anchored,
    H2c,
}

impl Mode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Fleet => "fleet",
            Self::Tls => "tls",
            Self::Anchored => "anchored",
            Self::H2c => "h2c",
        }
    }

    /// How the mode's connections end: a fleet connection is kept and
    /// replaced before it ends, every other one closes when unused.
    const fn lifecycle(self) -> Lifecycle {
        match self {
            Self::Fleet => Lifecycle::Pinned,
            Self::Tls | Self::Anchored | Self::H2c => Lifecycle::IdleClose,
        }
    }

    /// The `(TCP connect, whole establishment)` bounds of the mode.
    const fn bounds(self) -> (Duration, Duration) {
        match self {
            Self::Fleet => (FLEET_CONNECT_BOUND, FLEET_CONNECT_BOUND),
            Self::Tls | Self::Anchored | Self::H2c => {
                (DEFAULT_TCP_CONNECT_TIMEOUT, DEFAULT_ESTABLISHMENT_TIMEOUT)
            }
        }
    }

    /// Refuses a URI whose scheme the mode does not serve, so a TLS transport
    /// never falls back to cleartext and a cleartext one never meets a TLS
    /// endpoint.
    fn refuse(self, uri: &Uri) -> Option<ConnectError> {
        let scheme = uri.scheme_str();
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

#[cfg(test)]
mod tests {
    use super::*;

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

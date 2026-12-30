// SPDX-License-Identifier: MIT
//! The one Connect client transport of the fleet.
//!
//! Every Rust Connect client is built from [`HttpTransport`], a
//! [`connectrpc::client::ClientTransport`] with no options. Inside and outside
//! the fleet it is built by:
//!
//! - [`HttpTransport::fleet`]: mutual TLS to a peer inside the fleet, with
//!   connection establishment bounded by [`FLEET_CONNECT_BOUND`];
//! - [`HttpTransport::tls`]: TLS to a public endpoint;
//! - [`HttpTransport::h2c`]: prior-knowledge cleartext HTTP/2, for loopback
//!   and contract tests.
//!
//! A peer outside the host's root store is reached through
//! [`HttpTransport::anchored`] (the caller's anchor is the only trust) or
//! [`HttpTransport::presenting`] (the same, presenting a client certificate).
//! [`HttpTransport::bootstrap`] is the one transport that calls a workload of
//! the fleet with no client certificate: it admits one exact SPIFFE ID and
//! sends no credential, for the call a caller makes before it has an identity.
//! [`HttpTransport::bootstrap_with`] is the same under the caller's
//! [`PeerPolicy`] in place of the exact SPIFFE ID.
//! [`HttpTransport::server_only`] is bound to one `host:port` under the
//! platform's roots, for a caller with an `authorization` of its own and no
//! client certificate.
//! [`HttpTransport::anchored_with`] and [`HttpTransport::presenting_with`] add
//! a [`PeerPolicy`], whose `admits` decides on the server's one SPIFFE ID (by
//! default, membership in the set it accepts) in place of a name of the URL
//! host, and which then checks the verified chain. The anchor and destination
//! rules run first: a policy only refuses.
//!
//! With the `ambient` feature, `HttpTransport::ambient_with` takes the
//! identity and the trust of both from the SPIFFE Workload API: it presents the
//! current SVID to a workload of the fleet, trusts that SVID's bundle alone and
//! admits the server by a [`PeerPolicy`]. On `wasm32` the Node exchange offers
//! the same constructor under `node-exchange`.
//!
//! Three behaviours hold on every constructor.
//!
//! **HTTP/2 only, one connection per peer.** ALPN offers `h2` alone, so the
//! pool knows before connecting that the connection multiplexes: a burst of
//! calls to one peer waits on one connect and shares one connection as
//! streams, instead of opening one connection per call.
//!
//! **A request that never ran is replayed once.** When the peer provably did
//! not process a request (the connection refused it before opening a stream,
//! a GOAWAY with `NO_ERROR` excluded its stream, or the peer refused the
//! stream with `REFUSED_STREAM`, the cases RFC 9113 section 8.7 defines as
//! not processed, or TCP connect was refused or timed out; never a TLS or
//! peer-identity failure), the transport sends it once more on a fresh connection,
//! inside the caller's deadline, with the timeout header rewritten to the
//! time remaining. The verdict is taken where the failure arose: a GOAWAY
//! counts only when it reached the request's own stream. A request that may
//! have run (an error-coded GOAWAY, an I/O error, a keepalive timeout, a
//! reset after the request was taken, a streaming request body) goes back to
//! the caller unchanged. See [`never_ran`] and [`reach_of`].
//!
//! **Connections are driven by one process runtime.** The transport starts a
//! runtime of its own on first construction and never drops it; connection
//! tasks, the connector (DNS, TCP, TLS) and the transport's timers run on it.
//! The connections are driven through `h2::client` directly, with one stream
//! opened at a time per connection, so a request the connection never opened
//! can move to a fresh connection.
//! A connection therefore outlives the runtime of the caller that opened it,
//! and a client shared across runtimes keeps working when one of them ends.
//!
//! **A fleet connection is replaced before it ends.** A connection of
//! [`HttpTransport::fleet`] is never closed for want of use. When its server
//! announces the end of the connection with a GOAWAY, or the connection
//! reaches a fixed age (the longest a fleet server keeps one, plus its grace
//! period), the transport dials the successor at once, off the request path,
//! and swaps it in when it is ready; the old connection finishes the requests
//! it has and closes. At most one successor is in flight per peer, and a
//! request that arrives meanwhile waits for it instead of dialing. The
//! successor's handshake reads the current client certificate through the TLS
//! configuration, so it presents rotated material. The first connection to a
//! peer is still dialed by the first request, and a failed successor is
//! logged and left to the next request, which dials for itself under
//! [`FLEET_CONNECT_BOUND`]. [`HttpTransport::tls`], [`HttpTransport::h2c`] and
//! [`HttpTransport::anchored`] close a connection unused for
//! [`POOL_IDLE_TIMEOUT`] and open the next one when a request needs it.
//!
//! Timings are fixed constants: [`POOL_IDLE_TIMEOUT`] (all but the fleet),
//! [`KEEPALIVE_INTERVAL`] and [`KEEPALIVE_TIMEOUT`] apply everywhere,
//! [`FLEET_CONNECT_BOUND`] to [`HttpTransport::fleet`].
//!
//! The transport logs `connection_opened` and `connection_closed` per
//! connection, `connection_replaced` when a fleet successor takes over (with
//! its `reason`, `drain` or `age_cap`), and `request_failed` and `retry`
//! events carrying the never-ran classification, so a client shows which
//! requests a server drain caught and which it replayed.
//!
//! **The browser.** On `wasm32` the same type has one constructor,
//! `HttpTransport::fetch()`, with no arguments: it calls the host's
//! `globalThis.fetch` (a Window, a Worker or Node 18+), over connectrpc's
//! client core with its `client` features off. The credentials mode follows the
//! request's lane (`include` on the session lane, `omit` under `/public/`),
//! the BFF's CSRF token is echoed per origin and shared between wasm modules on
//! one page, an eligible read goes as a Connect GET, a failed fetch is
//! `unavailable`, and dropping a call aborts its fetch. Server streams are read
//! through the response's `ReadableStream`. A request that never ran is not
//! replayed in a browser; under Node it is replayed once, from what the host
//! exchange reports.
//!
//! **A session outside a browser.** A request that carries a `CookieJar` in
//! its extensions is sent as the browser session the jar holds, natively and
//! under Node, with the CSRF replay sharing the one replay a request gets. A
//! browser keeps its own cookies and refuses a jar. See `cookies.rs`.
//!
//! **One deadline source.** A [`Deadline`] in the request's extensions makes
//! either transport state the time remaining in the timeout header and answer
//! `deadline_exceeded` when it passes before the response head arrives.
//!
//! This crate depends on no api-bones major, so a consumer on any major can
//! use it, and service-kit can hand one transport to every SDK.
//!
//! ```rust,no_run
//! use api_bones_transport::HttpTransport;
//! use connectrpc::client::ClientConfig;
//!
//! let transport = HttpTransport::h2c();
//! let config = ClientConfig::new("http://127.0.0.1:8080".parse().unwrap());
//! # let _ = (transport, config);
//! ```

#[cfg(all(feature = "ambient", not(target_arch = "wasm32")))]
mod ambient;
#[cfg(not(target_arch = "wasm32"))]
pub mod anchor;
#[cfg(all(target_arch = "wasm32", feature = "node-exchange"))]
pub mod anchor;
#[cfg(not(target_arch = "wasm32"))]
mod body;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod capture;
#[cfg(not(target_arch = "wasm32"))]
mod classify;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
mod client_identity;
#[cfg(not(target_arch = "wasm32"))]
mod conn;
#[cfg(not(target_arch = "wasm32"))]
mod connector;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
mod cookies;
mod deadline;
#[cfg(not(target_arch = "wasm32"))]
mod driver;
#[cfg(target_arch = "wasm32")]
mod fetch;
pub mod host;
#[cfg(not(target_arch = "wasm32"))]
pub mod identity;
#[cfg(all(target_arch = "wasm32", feature = "node-exchange"))]
pub mod identity;
#[cfg(all(target_arch = "wasm32", feature = "node-exchange"))]
mod node;
#[cfg(all(target_arch = "wasm32", feature = "operator-wasm"))]
mod operator_wasm;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
mod path;
#[cfg(not(target_arch = "wasm32"))]
mod peer;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
mod policy;
#[cfg(not(target_arch = "wasm32"))]
mod pool;
#[cfg(not(target_arch = "wasm32"))]
mod replay;
#[cfg(not(target_arch = "wasm32"))]
mod server_only;
#[cfg(not(target_arch = "wasm32"))]
mod socket;
#[cfg(not(target_arch = "wasm32"))]
mod transport;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
mod wire;

use std::time::Duration;

// Outside `identity`, which a browser build without `node-exchange` lacks,
// while every build has to name this refusal.
mod peer_set {
    /// A request pinned to a set of peers that cannot be verified: no trust
    /// root of the set, or a transport that does not honor it.
    pub const PEER_SET_UNANCHORED: &str = "PEER_SET_UNANCHORED";
}
/// The refusal codes a browser build names; it runs no workload identity policy.
#[cfg(all(target_arch = "wasm32", not(feature = "node-exchange")))]
pub mod identity {
    pub use crate::peer_set::PEER_SET_UNANCHORED;
}

#[cfg(not(target_arch = "wasm32"))]
pub use body::{ResponseBody, ResponseBodyError};
#[cfg(not(target_arch = "wasm32"))]
pub use classify::{NeverRan, failed_to_connect, never_ran, reach_of};
#[cfg(feature = "testkit")]
pub use client_identity::ClientIdentityPem;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub use client_identity::{
    ClientIdentity, ClientIdentityError, ClientPresentation, MAX_CLIENT_CHAIN_CERTIFICATES,
    MAX_CLIENT_PEM, PeerPin,
};
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub use cookies::{CookieJar, JarContents, JarHolder, SessionCookie};
pub use deadline::Deadline;
#[cfg(all(
    target_arch = "wasm32",
    feature = "node-exchange",
    feature = "operator-credential"
))]
pub use fetch::ServerTrust;
#[cfg(target_arch = "wasm32")]
pub use fetch::{FetchBody, HttpTransport, forget_session_csrf, session_csrf};
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub use policy::PeerPolicy;
#[cfg(not(target_arch = "wasm32"))]
pub use transport::HttpTransport;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub use wire::{
    CertificateFault, HopHeader, PresentedIdentity, TlsVersion, WireErrorCode, WireFacts,
    WireRecorder, WireStage, hop_headers, stream_was_reset, wire_facts,
};
#[cfg(feature = "testkit")]
pub use zeroize::Zeroizing;

/// Marks a request nobody waits for, such as a watch kept for the life of the
/// process, as a request extension. Under Node its connection does not keep
/// the process alive; no other host reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Background;

/// Whether a request for `uri` takes the session-bearing path, on which a
/// browser sends its cookies: every path but one under a `public` first
/// segment.
#[must_use]
pub fn takes_session_path(uri: &http::Uri) -> bool {
    uri.path().trim_start_matches('/').split('/').next() != Some("public")
}

/// The request and response header that carries the BFF's CSRF token.
pub(crate) const CSRF_HEADER: &str = "x-csrf-token";

/// The header that carries a credential its sender relays beside its own.
pub(crate) const RELAYED_HEADER: &str = "brefwiz-relayed-credential";

/// Marks every [`RELAYED_HEADER`] value sensitive: printed as such and never
/// indexed by HPACK.
pub(crate) fn mark_relayed(headers: &mut http::HeaderMap) {
    if let http::header::Entry::Occupied(mut relayed) = headers.entry(RELAYED_HEADER) {
        relayed
            .iter_mut()
            .for_each(|value| value.set_sensitive(true));
    }
}

/// The headers that identify the caller. A public request and a request to an
/// anchored peer carry none of the request's own, on every lane. A request
/// pinned to a peer set sends `authorization` and [`RELAYED_HEADER`] alone,
/// only with the values its `PeerPin` carries, and the second never without
/// the first; on the public lane it sends neither.
const IDENTIFYING: [&str; 4] = ["authorization", RELAYED_HEADER, "cookie", CSRF_HEADER];

/// Removes every header that identifies the caller.
pub(crate) fn strip_identifying(headers: &mut http::HeaderMap) {
    for name in IDENTIFYING {
        headers.remove(name);
    }
}

/// The refusal a bootstrap transport gives a request that identifies its
/// caller: one carrying an [`IDENTIFYING`] header, a cookie jar, a client
/// presentation or a pinned peer set. It names no value of the request.
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub(crate) fn identified_refusal(
    headers: &http::HeaderMap,
    extensions: &http::Extensions,
) -> Option<connectrpc::ConnectError> {
    let identified = IDENTIFYING.iter().any(|name| headers.contains_key(*name))
        || extensions.get::<CookieJar>().is_some()
        || extensions.get::<ClientPresentation>().is_some()
        || extensions.get::<PeerPin>().is_some();
    identified.then(|| {
        connectrpc::ConnectError::failed_precondition(
            "a bootstrap transport sends no credential: the request carries one",
        )
        .with_source(api_bones::connect::LocalPeerRefusal::new())
    })
}

/// The refusal of an operator whose SPIFFE ID is not exact: `spiffe://`, a
/// trust domain of `a-z 0-9 . _ -`, then path segments of
/// `A-Z a-z 0-9 . _ -`, none of them empty, `.` or `..`.
#[cfg(all(
    feature = "operator-credential",
    any(not(target_arch = "wasm32"), feature = "node-exchange")
))]
pub(crate) fn refuse_operator_id(server_id: &str) -> Option<connectrpc::ConnectError> {
    let plain = |byte: u8| byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-');
    let exact = server_id.len() <= 2048
        && server_id.strip_prefix("spiffe://").is_some_and(|rest| {
            let mut parts = rest.split('/');
            parts.next().is_some_and(|domain| {
                !domain.is_empty() && domain.bytes().all(|b| b.is_ascii_lowercase() || plain(b))
            }) && parts.all(|segment| {
                !matches!(segment, "" | "." | "..")
                    && segment.bytes().all(|b| b.is_ascii_alphabetic() || plain(b))
            })
        });
    (!exact).then(|| {
        connectrpc::ConnectError::failed_precondition("an operator's peer is one exact SPIFFE ID")
            .with_source(api_bones::connect::LocalPeerRefusal::new())
    })
}

/// The port `uri` is dialed on: `default` when it states none, and `None` when
/// it states one that is no port number.
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub(crate) fn dialed_port(uri: &http::Uri, default: u16) -> Option<u16> {
    if let Some(port) = uri.port_u16() {
        return Some(port);
    }
    let authority = uri.authority().map_or("", http::uri::Authority::as_str);
    let host_and_port = authority.rsplit('@').next().unwrap_or(authority);
    let after_host = host_and_port
        .rsplit_once(']')
        .map_or(host_and_port, |(_, rest)| rest);
    (!after_host.contains(':')).then_some(default)
}

/// Whether `authority` is a host name, not an address, with no port or one in
/// 1 to 65535. A last label that is decimal or `0x` hexadecimal makes a host
/// an address to a URL parser.
#[cfg(all(
    feature = "operator-credential",
    any(not(target_arch = "wasm32"), feature = "node-exchange")
))]
fn names_a_host(authority: &str) -> bool {
    let (host, port) = authority
        .split_once(':')
        .map_or((authority, None), |(host, port)| (host, Some(port)));
    let port_admitted = port.is_none_or(|port| {
        port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port != 0)
    });
    let last = host
        .trim_end_matches('.')
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let numeric = last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()));
    !host.is_empty() && !host.starts_with('[') && !numeric && port_admitted
}

/// Refuses a URI that is not `https`, without userinfo, to a workload of the
/// fleet named by host name, with no port or one in 1 to 65535: the one
/// destination of an operator's call.
#[cfg(all(
    feature = "operator-credential",
    any(not(target_arch = "wasm32"), feature = "node-exchange")
))]
pub(crate) fn refuse_operator_url(uri: &http::Uri) -> Option<connectrpc::ConnectError> {
    let authority = uri.authority().map_or("", |authority| authority.as_str());
    if let Err(refusal) = anchor::check_anchored_url(uri.scheme_str().unwrap_or(""), authority) {
        return Some(refusal.into_error("an operator reaches a peer over https without userinfo"));
    }
    let in_fleet = names_a_host(authority)
        && uri
            .host()
            .is_some_and(|host| identity::in_fleet_label(&host.to_ascii_lowercase()).is_some());
    (!in_fleet).then(|| {
        identity::Refusal::PeerDestinationRefused
            .into_error("an operator transport reaches a workload of the fleet alone")
    })
}

/// The refusal of an operator's request that carries, beside or instead of
/// `authorization`, anything else that identifies a caller. It names no value
/// of the request.
#[cfg(all(
    feature = "operator-credential",
    any(not(target_arch = "wasm32"), feature = "node-exchange")
))]
pub(crate) fn refuse_beside_operator(
    headers: &http::HeaderMap,
    extensions: &http::Extensions,
) -> Option<connectrpc::ConnectError> {
    let carried = IDENTIFYING
        .iter()
        .filter(|name| **name != "authorization")
        .any(|name| headers.contains_key(*name))
        || extensions.get::<CookieJar>().is_some()
        || extensions.get::<ClientPresentation>().is_some()
        || extensions.get::<PeerPin>().is_some();
    carried.then(|| {
        connectrpc::ConnectError::failed_precondition(
            "an operator transport sends no credential but authorization: the request carries another",
        )
        .with_source(api_bones::connect::LocalPeerRefusal::new())
    })
}

/// Bound on establishing a connection to a peer inside the fleet (DNS, TCP and
/// TLS), applied by [`HttpTransport::fleet`].
///
/// In-cluster establishment takes single-digit milliseconds (failing attempts
/// complete in 9-51 ms on a loaded CI cluster), and a lost SYN is not
/// retransmitted before Linux's 1 s initial RTO, so a connect not done by then
/// cannot finish within a 1 s RPC budget anyway. 250 ms is about five times the
/// slowest observed establishment and leaves 750 ms of a 1 s budget for the
/// response.
pub const FLEET_CONNECT_BOUND: Duration = Duration::from_millis(250);

/// How long an unused pooled connection is kept before it is closed. A
/// connection of [`HttpTransport::fleet`] is not closed for want of use.
pub const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// The oldest a connection to a fleet server gets before the server ends it:
/// its 300 s connection age, plus the 20 % jitter the server adds on top.
#[cfg(not(target_arch = "wasm32"))]
const SERVER_MAX_AGE: Duration = Duration::from_secs(300 * 120 / 100);

/// How long a fleet server lets the requests of a connection it is ending
/// finish before it closes the connection.
#[cfg(not(target_arch = "wasm32"))]
const SERVER_DRAIN_GRACE: Duration = Duration::from_secs(30);

/// The age at which a connection to a fleet peer is replaced whether or not
/// the server has announced its end: the server's longest age and its grace.
/// A connection ends by the server's announcement long before this in
/// practice; the cap bounds the one that outlives it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const CONNECTION_AGE_CAP: Duration =
    Duration::from_secs(SERVER_MAX_AGE.as_secs() + SERVER_DRAIN_GRACE.as_secs());

/// Interval between HTTP/2 keepalive PINGs, sent while the connection is idle
/// too. The value the server side of the fleet uses.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// How long a keepalive PING may go unanswered before the connection is
/// closed.
pub const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
mod session_path_tests {
    use super::takes_session_path;

    #[test]
    fn only_a_public_first_segment_leaves_the_session_path() {
        for (uri, session) in [
            ("https://a.example", true),
            ("https://a.example/api/public", true),
            ("https://a.example/publicity", true),
            ("https://a.example/public", false),
            ("https://a.example/public/acme.v1.Widgets/Get", false),
        ] {
            assert_eq!(takes_session_path(&uri.parse().unwrap()), session, "{uri}");
        }
    }
}

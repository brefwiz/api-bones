// SPDX-License-Identifier: MIT
//! The Node half of [`HttpTransport::fetch`](crate::HttpTransport::fetch): a
//! request that [takes the exchange](crate::identity::takes_node_exchange) goes
//! through the host exchange the runtime's `node` entry installs, and Rust
//! decides everything that is policy. Every other request is the host's
//! `fetch`'s.
//!
//! The host keeps the sockets (`node:http2`) and nothing else. Rust speaks the
//! SPIFFE Workload API at the platform socket over the exchange's unix form,
//! keeps the X509-SVID stream open, and picks the profile
//! of each URL (see [`crate::identity`]). The browser path is untouched: Window
//! and Worker hosts (and Deno and Bun) never reach this module.
//!
//! # The exchange
//!
//! The slot is `globalThis[Symbol.for("brefwiz.api-bones.node-exchange")]`:
//!
//! ```ts
//! type Exchange = (request: ExchangeRequest) => Promise<ExchangeResponse>;
//!
//! type ExchangeRequest = {
//!   connect:
//!     | { tcp: { host: string; port: number; servername: string;
//!                tls: null | { ca: string | null; cert: string | null;
//!                              key: string | null } } }
//!     | { unix: string };
//!   owner: string;                    // opaque per wasm module instance, stable for its life
//!   generation: number;               // integer >= 0
//!   method: string;                   // "POST" for every Connect call
//!   path: string;                     // path and query, e.g. "/pkg.Svc/Method"
//!   headers: [string, string][];      // lower-case names, no pseudo-headers
//!   sensitive: string[];              // names in `headers` HPACK never indexes
//!   body: Uint8Array;                 // empty when the request has none
//!   signal: AbortSignal;
//!   peerAdmissible: ((chain: Uint8Array[]) => string | undefined) | null;
//!   destinationAdmissible: ((address: string) => string | undefined) | null;
//!   recordWire: ((wire: ExchangeWire) => void) | null;
//!   peers: string[] | null;           // the pinned peer set, sorted
//!   background: boolean;              // never keeps the process alive
//! };
//!
//! type ExchangeWire = {
//!   stage: string;                    // a `WireStage` name
//!   remoteAddress?: string;           // IP literal, no brackets
//!   remotePort?: number;              // present exactly with `remoteAddress`
//!   tlsVersion?: "TLSv1.2" | "TLSv1.3";
//!   alpn?: string;
//!   bytesWritten?: number;
//!   bytesRead?: number;
//!   h2Code?: number;                  // the RST_STREAM or GOAWAY error code
//!   streamReset?: true;               // neither a GOAWAY nor this client reset the stream
//! };
//!
//! type ExchangeResponse = {
//!   status: number;
//!   headers: [string, string][];      // lower-case names, no pseudo-headers
//!   body: ReadableStream<Uint8Array>;
//!   trailers?(): [string, string][];  // as `headers`; empty until `body` has ended
//! };
//!
//! // Properties of the exchange function.
//! type Release = (owner: string) => void;
//! type KeysPeers = true;
//! type ReadText = (path: string) => Promise<string | null>;
//! ```
//!
//! - `tcp.tls === null` is plaintext HTTP/2 (h2c) and happens only for a public
//!   `http:` URL. Otherwise TLS with ALPN `h2`, `servername` as the SNI name
//!   (the runtime omits it when the host is an IP literal).
//! - `tls.ca`, `tls.cert` and `tls.key` are PEM text. `ca === null` means the
//!   platform's default roots (Node's, which honour `NODE_EXTRA_CA_CERTS`);
//!   `cert` and `key` are `null` together, and then no client certificate is
//!   presented. A non-null `ca` is the only trust of the connection.
//! - `unix` is a socket path. It carries only the Workload API stream; the
//!   runtime should `unref()` such a session so a long-lived stream never keeps
//!   the process alive, and speaks h2c over it with `:authority` of the runtime's
//!   choosing.
//! - **Generation.** `0` is a connection with no identity (public, plaintext and
//!   the unix form). Every other value is the identity generation the request
//!   was minted under: it grows by one each time the Workload API delivers a
//!   new X509-SVID. Every request also carries `owner`, an opaque id of the wasm
//!   module instance, stable for its life. The runtime pools sessions per
//!   `(owner, connect, generation)`, compares generations only within one owner, never
//!   serves a request from a session of another generation, and closes the idle
//!   sessions of a connect once it sees a newer generation on it, within that owner. A call in
//!   flight finishes on its own generation's session.
//! - **`release`.** `exchange.release(owner)` says no further request will state
//!   `owner`: the runtime forgets its sessions and closes each once the calls on
//!   it finished. It is called when the last holder of a transport with a
//!   [`PeerPolicy`] (its clones and calls awaiting a response head) is dropped.
//!   An exchange without the property keeps those sessions.
//! - **`peers` and `keysPeers`.** `peers` is non-null only for a pinned call:
//!   the SPIFFE IDs one of which the peer must present. The runtime keeps a
//!   session per peer set and states so with `exchange.keysPeers === true`; a
//!   pinned call on an exchange without it is refused with
//!   `PEER_SET_UNANCHORED`.
//! - **`readText`.** `exchange.readText(path)` resolves to the text of the file,
//!   or `null` when it is missing or unreadable; it never throws, logs or
//!   caches. It is asked for the projected workload token each time the Workload
//!   API stream opens, and the trimmed text is that call's
//!   `x-brefwiz-workload-token` header, on the `unix` form only. No property, an
//!   empty file or text that is no header value: no header.
//! - **`readEnv`.** `exchange.readEnv(name)` answers the current value of the
//!   process environment variable, or `null` when it is unset; it never logs or
//!   caches. [`host`](crate::host) is its one caller.
//! - **`background`.** True for the Workload API stream and for a request
//!   carrying [`Background`](crate::Background): the runtime never references
//!   its session for it, and a session it shares with another call stays
//!   referenced while that call holds it.
//! - **`destinationAdmissible`.** Present (non-null) only for an anchored call
//!   (`tls.ca` is the anchor; `cert` and `key` are the caller's own identity,
//!   or both null). The exchange resolves
//!   the host itself, calls it with every resolved address (an IP-literal host
//!   is checked before any socket is opened, the connected address again after
//!   `connect`), and fails the call with `code: "PEER_DESTINATION_REFUSED"`
//!   when any is refused. An anchored call also carries `peerAdmissible`, the
//!   check over the chain: of the leaf (the host name, or the SPIFFE ID the
//!   caller or its [`PeerPolicy`] accepts), then, with a policy, the path
//!   proof below and the policy's own chain check. Its sessions never mix with an
//!   unguarded call's, and the calls of a policed transport state an `owner`
//!   of their own, so no session is shared with a call the policy did not
//!   guard.
//! - **`peerAdmissible`.** Present (non-null) only for an in-fleet call, where
//!   it is a wasm-bindgen `Closure` built by this module: bound to the wasm
//!   module instance that built it and to the expected peer of the request's
//!   generation. The runtime installs it as the connection's
//!   `checkServerIdentity`, replacing the hostname check (an SVID names no DNS
//!   host): it walks the verified peer chain from the leaf (`cert.raw`, then
//!   each `issuerCertificate` until it repeats) into a `Uint8Array[]` of DER,
//!   calls `peerAdmissible(chain)` synchronously, and fails the handshake with
//!   `new Error(<returned string>)` when it returns a string; `undefined`
//!   admits. Node calls `checkServerIdentity` only after the chain verified
//!   against `ca`. **The host's chain is trusted for its leaf alone**: its
//!   issuer walk goes by name and key identifier, so the certificates after the
//!   leaf need not be the ones whose signatures verified. The runtime must use the closure of the request that opens
//!   the connection, and never cache it past that request: it is dropped when
//!   the identity generation it belongs to is replaced and its calls have
//!   finished, and calling a dropped closure throws, which refuses the
//!   connection. The in-fleet calls of a transport with an ambient
//!   [`PeerPolicy`] (`HttpTransport::ambient_with`) carry a closure that asks
//!   the policy in place of the rule over the URL label, one per identity
//!   generation, under an `owner` of the transport's own.
//! - **Path proof.** On a policed call Rust takes the presented certificates
//!   only as candidates and proves the leaf, for server authentication and
//!   within the root's path length, to the anchor it set as `ca` (an anchored
//!   call) or to the trust bundle of its own identity (an ambient one). The
//!   policy is shown that proven path alone; a chain that does not prove is
//!   `PEER_ANCHOR_REFUSED`. The proof verifies Ed25519 and ECDSA P-256 with
//!   SHA-256 certificate signatures only: a policed call over a chain signed
//!   any other way (RSA, P-384) is refused, and the refusal says so. A bundle
//!   that is not a usable anchor is `UNUSABLE_ANCHOR`.
//! - **Response.** `body` carries the response bytes as the server sent them: the
//!   runtime sends no `accept-encoding` and inflates nothing. Cancelling the
//!   stream, or aborting `signal` at any point, resets the HTTP/2 stream with
//!   `CANCEL`. No redirect is followed.
//!
//! # Errors
//!
//! The exchange's promise rejects with an `Error`, optionally with a string
//! `code` (Node's TLS and system error codes). Rust maps a rejection as:
//!
//! - an in-fleet call whose `peerAdmissible` refused, or whose `code` is a chain
//!   verification failure (`UNABLE_TO_VERIFY_LEAF_SIGNATURE`,
//!   `SELF_SIGNED_CERT_IN_CHAIN`, `CERT_HAS_EXPIRED`, `ERR_TLS_CERT_*` and the
//!   like): `PEER_IDENTITY_REFUSED`, `unavailable`;
//! - a chain that does not prove to the anchor or, for an ambient policy, to
//!   the identity's trust bundle: `PEER_ANCHOR_REFUSED`, `unavailable`;
//! - `name === "AbortError"` or `"TimeoutError"`: `canceled`;
//! - anything else: `unavailable` with the error's `message`.
//!
//! **Socket facts.** The rejection, and the error of a failed response body
//! stream, carry `wire: ExchangeWire` once a dial started or a session was
//! picked. The host passes Node's `code` and the HTTP/2 code as raised; Rust
//! names the failure and adds the certificate it set as `tls.cert`. An unknown
//! `stage` or a malformed field drops `wire` whole.
//!
//! An exchange this side abandons raises no error in time to be read, so a
//! call that wants its facts passes `recordWire`. The host calls it
//! synchronously, before it tears the stream down: from the `signal`'s `abort`
//! listener with the stage reached, and from the body source's `cancel()` with
//! `after_response_head` or `reused_after_response_head`. It does not call it
//! once the exchange ended, and never throws from it.
//!
//! **A cookie jar.** A request carrying a `CookieJar` is sent as the session
//! the jar holds (see `cookies.rs`): the cookie, origin and CSRF headers are
//! plain entries of `headers`, and each `set-cookie` of a response is its own
//! pair. A refusal handing over a new CSRF token is replayed with it, and that
//! replay is the one replay of the request.
//!
//! **A request that never ran is replayed once.** The host marks a rejection
//! `neverRan: true` when the peer provably did not process the request: a
//! connection that was already established closed before a stream was opened
//! for it, or the stream was refused with `REFUSED_STREAM`, which is also how
//! `node:http2` ends a stream a GOAWAY with `NO_ERROR` excluded. The mark is a
//! fact; the replay is decided here: once, on the same identity generation,
//! with the timeout header rewritten to the time remaining, and not at all when
//! none remains. The host keeps no connection that earned the mark. A failure to
//! establish a connection carries no mark.
//!
//! Refusals Rust makes before it calls the exchange are typed errors too:
//! `INSECURE_IN_FLEET` (an in-fleet `http:` URL), `WORKLOAD_IDENTITY_UNAVAILABLE`
//! (no Workload API at the platform socket, or its stream failed) and
//! `UNUSABLE_PEER_IDENTITY` (an SVID that names no `/svc/<workload>`). A Node
//! host without the slot gets `failed_precondition`; the call never falls back to
//! `fetch`.
//!
//! Browser wasm and Node wasm are single-threaded here, which `api-bones-rt`
//! enforces by refusing `atomics`, so holding JS values in `Rc` and
//! thread-locals is sound.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use connectrpc::{ConnectError, ErrorCode};
use http::{HeaderMap, HeaderValue, Response, StatusCode, Uri};
use http_body_util::BodyExt as _;
use js_sys::{Array, Function, Object, Promise, Reflect, Symbol, Uint8Array};
use pki_types::UnixTime;
use send_wrapper::SendWrapper;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortSignal, ReadableStream};
use x509_parser::pem::parse_x509_pem;

use crate::anchor::{self, ServerAnchor};
use crate::client_identity::{ClientIdentity, PeerPin};
use crate::cookies::Visit;
use crate::deadline;
use crate::fetch::{AbortOnDrop, Anchoring, FetchBody, Outgoing, header_of, js_error};
use crate::host::{self, EXCHANGE_SLOT};
use crate::identity::{self, Profile, Refusal, Svid};
use crate::path::{self, Unproven};
use crate::policy::{PeerPolicy, Pinning, Policed};
use crate::wire::Carried;
use crate::{
    CertificateFault, PresentedIdentity, TlsVersion, WireErrorCode, WireFacts, WireRecorder,
    WireStage,
};

/// The Workload API call that streams the caller's X509-SVID.
const FETCH_X509_SVID: &str = "/SpiffeWorkloadAPI/FetchX509SVID";

/// The header the Workload API agent reads the projected token from.
const WORKLOAD_TOKEN_HEADER: &str = "x-brefwiz-workload-token";

fn lookup(root: &JsValue, path: &[&str]) -> Option<JsValue> {
    let mut at = root.clone();
    for key in path {
        at = Reflect::get(&at, &JsValue::from_str(key)).ok()?;
        if at.is_undefined() || at.is_null() {
            return None;
        }
    }
    Some(at)
}

/// Whether the host reports a Node version (`process.versions.node`).
pub(crate) fn has_node_version() -> bool {
    let global: JsValue = js_sys::global().into();
    lookup(&global, &["process", "versions", "node"]).is_some_and(|v| v.as_string().is_some())
}

/// Whether the host is Node: a `process` with a Node version, and none of the
/// globals of a browser (or of Deno and Bun).
pub(crate) fn is_node() -> bool {
    let global: JsValue = js_sys::global().into();
    identity::is_node_host(
        |name| lookup(&global, &[name]).is_some(),
        has_node_version(),
    )
}

fn installed() -> Result<Function, ConnectError> {
    let global: JsValue = js_sys::global().into();
    let slot: JsValue = Symbol::for_(EXCHANGE_SLOT).into();
    Reflect::get(&global, &slot)
        .ok()
        .and_then(|value| value.dyn_into::<Function>().ok())
        .ok_or_else(|| {
            ConnectError::failed_precondition(
                "this Node host has no api-bones exchange: load the SDK runtime's node entry",
            )
        })
}

fn object(entries: &[(&str, JsValue)]) -> Object {
    let object = Object::new();
    for (key, value) in entries {
        let _stored = Reflect::set(&object, &JsValue::from_str(key), value);
    }
    object
}

fn text(value: &str) -> JsValue {
    JsValue::from_str(value)
}

/// Why a peer check refused, and what it states in place of the identity the
/// call expected.
#[derive(Clone, Copy)]
struct Refused {
    refusal: Refusal,
    detail: Option<&'static str>,
}

impl Refused {
    fn stated(self, expected: &str) -> String {
        self.detail.map_or_else(
            || format!("the server did not present {expected}"),
            str::to_owned,
        )
    }
}

impl From<Refusal> for Refused {
    fn from(refusal: Refusal) -> Self {
        Self {
            refusal,
            detail: None,
        }
    }
}

impl From<Unproven> for Refused {
    fn from(unproven: Unproven) -> Self {
        Self {
            refusal: Refusal::PeerAnchorRefused,
            detail: Some(unproven.detail()),
        }
    }
}

/// The chain a peer policy is shown: what the host presented, proven to the
/// certificates of `anchor` live now, with the algorithms Rust verifies. The
/// host's own chain never reaches a policy.
fn proven(presented: &[Vec<u8>], anchor: &ServerAnchor) -> Result<Vec<Vec<u8>>, Refused> {
    let now = anchor::now_unix();
    let live = anchor
        .live_chain(now)
        .map_err(|_| Refusal::UnusableAnchor)?;
    let at = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(now).unwrap_or(0)));
    Ok(path::prove(presented, &live, at, path::pure_algs())?)
}

/// What a rule of the leaf alone reads of a presented chain.
fn leaf_of(chain: &[Vec<u8>]) -> &[Vec<u8>] {
    &chain[..chain.len().min(1)]
}

/// What a call needs of the identity of the current generation to check one
/// peer.
struct PeerCheck {
    expected: String,
    /// Refusals the closure has made, so a failed exchange can say whether it
    /// was a refused peer.
    refusals: Rc<Cell<u32>>,
    /// What the last refusal was.
    refused: Rc<Cell<Refused>>,
    closure: Closure<dyn Fn(JsValue) -> JsValue>,
}

impl PeerCheck {
    /// The check of the in-fleet rule: the leaf is `expected`'s.
    fn new(expected: String) -> Self {
        let want = expected.clone();
        Self::checking(expected, move |chain| {
            Ok(identity::admits(leaf_of(chain), &want)?)
        })
    }

    /// The check of a policy, in place of the in-fleet rule. The policy is
    /// shown the chain proven to `bundle`, the trust bundle of the identity.
    fn policed(policed: Policed, bundle: &str) -> Self {
        Self::proving(
            "an identity the caller's peer policy admits".to_owned(),
            policed,
            bundle,
        )
    }

    /// The check of a pinned set, in place of the in-fleet rule: the chain is
    /// proven to the bundle of `svid` as for a policy, the leaf is one of the
    /// set's, and `policy`, when there is one, admits it too.
    fn pinned(pin: &PeerPin, policy: Option<Arc<dyn PeerPolicy>>, svid: &Svid) -> Self {
        let ids: Vec<&str> = pin.ids().iter().map(String::as_str).collect();
        // The check outlives the request: it holds the set, never the pin's credentials.
        let pinning = Pinning {
            ids: Arc::clone(pin.ids()),
            policy,
        };
        Self::proving(
            ids.join(" or "),
            Policed::new(Arc::new(pinning), Some(svid.spiffe_id.clone())),
            &svid.bundle_pem,
        )
    }

    fn proving(expected: String, policed: Policed, bundle: &str) -> Self {
        let anchor = ServerAnchor::from_pem_bundle(bundle.as_bytes());
        Self::checking(expected, move |chain| {
            let anchor = anchor.as_ref().map_err(|_| Refused {
                refusal: Refusal::UnusableAnchor,
                detail: Some("the trust bundle of the identity is not a usable anchor"),
            })?;
            Ok(policed.admit(&proven(chain, anchor)?)?)
        })
    }

    /// The check that admits what `rule` admits of the `Uint8Array[]` of DER
    /// the host hands over, answering the message the host fails the handshake
    /// with.
    fn checking(
        expected: String,
        rule: impl Fn(&[Vec<u8>]) -> Result<(), Refused> + 'static,
    ) -> Self {
        let refusals = Rc::new(Cell::new(0_u32));
        let counted = Rc::clone(&refusals);
        let refused = Rc::new(Cell::new(Refused::from(Refusal::PeerIdentityRefused)));
        let last = Rc::clone(&refused);
        let want = expected.clone();
        let closure =
            Closure::<dyn Fn(JsValue) -> JsValue>::new(move |chain: JsValue| {
                match der_of(&chain)
                    .map_err(Refused::from)
                    .and_then(|der| rule(&der))
                {
                    Ok(()) => JsValue::UNDEFINED,
                    Err(refused) => {
                        counted.set(counted.get().saturating_add(1));
                        last.set(refused);
                        text(&format!(
                            "{}: {}",
                            refused.refusal.code(),
                            refused.stated(&want)
                        ))
                    }
                }
            });
        Self {
            expected,
            refusals,
            refused,
            closure,
        }
    }

    fn function(&self) -> &JsValue {
        self.closure.as_ref()
    }
}

/// The DER of a `Uint8Array[]`; anything else in it refuses the peer.
fn der_of(chain: &JsValue) -> Result<Vec<Vec<u8>>, Refusal> {
    Array::from(chain)
        .iter()
        .map(|item| {
            item.dyn_into::<Uint8Array>()
                .map(|bytes| bytes.to_vec())
                .map_err(|_| Refusal::PeerIdentityRefused)
        })
        .collect()
}

/// The checks of one anchored peer (a host and port), and the generation of the
/// anchor they belong to.
struct AnchoredPeer {
    fingerprint: String,
    generation: u32,
    /// Refusals each closure has made, so a failed exchange can say which
    /// check refused.
    chain_refusals: Rc<Cell<u32>>,
    /// What the last chain refusal states, when the chain did not prove.
    unproven: Rc<Cell<Option<&'static str>>>,
    destination_refusals: Rc<Cell<u32>>,
    /// How often the caller's policy refused, and with what the last time.
    policy_refused: Rc<Cell<(u32, Option<Refusal>)>>,
    /// Whether a SPIFFE ID is expected, by the identity or a policy, in place
    /// of a name of the host: the chain check then refuses an identity, the
    /// host having verified the chain.
    expects_identity: bool,
    chain: Closure<dyn Fn(JsValue) -> JsValue>,
    destination: Closure<dyn Fn(JsValue) -> JsValue>,
}

impl AnchoredPeer {
    fn new(
        host: &str,
        spiffe_ids: Arc<BTreeSet<String>>,
        fingerprint: String,
        generation: u32,
        policy: Option<(Policed, ServerAnchor)>,
    ) -> Self {
        let chain_refusals = Rc::new(Cell::new(0_u32));
        let counted = Rc::clone(&chain_refusals);
        let policy_refused = Rc::new(Cell::new((0_u32, None::<Refusal>)));
        let by_policy = Rc::clone(&policy_refused);
        let expects_identity = !spiffe_ids.is_empty() || policy.is_some();
        let want = if !spiffe_ids.is_empty() {
            let ids: Vec<&str> = spiffe_ids.iter().map(String::as_str).collect();
            ids.join(" or ")
        } else if policy.is_some() {
            "an identity the peer policy accepts".to_owned()
        } else {
            host.to_owned()
        };
        let refusal = if expects_identity {
            identity::PEER_IDENTITY_REFUSED
        } else {
            identity::PEER_ANCHOR_REFUSED
        };
        let unproven = Rc::new(Cell::new(None::<&'static str>));
        let why = Rc::clone(&unproven);
        let chain = Closure::<dyn Fn(JsValue) -> JsValue>::new(move |chain: JsValue| {
            why.set(None);
            let der = der_of(&chain).ok();
            let admitted = der.as_deref().filter(|der| {
                if !spiffe_ids.is_empty() {
                    identity::admits_any(leaf_of(der), &spiffe_ids).is_ok()
                } else if policy.is_none() {
                    anchor::admits_host(leaf_of(der), &want).is_ok()
                } else {
                    // The policy's `admits`, asked next, stands in place of
                    // the host name.
                    true
                }
            });
            let Some(der) = admitted else {
                why.set(None);
                counted.set(counted.get().saturating_add(1));
                return text(&format!(
                    "{refusal}: the server's certificate does not name {want}"
                ));
            };
            let Some((policed, anchor)) = &policy else {
                return JsValue::UNDEFINED;
            };
            let chain = match proven(der, anchor) {
                Ok(chain) => chain,
                Err(unproven) => {
                    why.set(unproven.detail);
                    counted.set(counted.get().saturating_add(1));
                    return text(&format!(
                        "{}: {}",
                        unproven.refusal.code(),
                        unproven.stated(&want)
                    ));
                }
            };
            if let Err(refused) = policed.admit(&chain) {
                let (count, _) = by_policy.get();
                by_policy.set((count.saturating_add(1), Some(refused)));
                let stated = format!(
                    "{}: the peer was refused by the caller's peer policy",
                    refused.code()
                );
                text(&match refused {
                    Refusal::PeerChainRefused(rule) => format!("{stated}: {rule}"),
                    _ => stated,
                })
            } else {
                JsValue::UNDEFINED
            }
        });
        let destination_refusals = Rc::new(Cell::new(0_u32));
        let counted = Rc::clone(&destination_refusals);
        let destination = Closure::<dyn Fn(JsValue) -> JsValue>::new(move |address: JsValue| {
            let address = address.as_string().unwrap_or_default();
            match anchor::admit_destination(&address) {
                Ok(()) => JsValue::UNDEFINED,
                Err(_) => {
                    counted.set(counted.get().saturating_add(1));
                    text(&format!(
                        "{}: the peer is at an address that is never dialed",
                        identity::PEER_DESTINATION_REFUSED
                    ))
                }
            }
        });
        Self {
            fingerprint,
            generation,
            chain_refusals,
            unproven,
            destination_refusals,
            policy_refused,
            expects_identity,
            chain,
            destination,
        }
    }
}

/// The operator rule, in place of the name of the host: see
/// [`path::names_operator_peer`].
#[cfg(feature = "operator-credential")]
fn operator_admits(
    chain: &[Vec<u8>],
    anchor: &ServerAnchor,
    server_id: Option<&str>,
    host: &str,
) -> Result<(), Refused> {
    // States why a chain does not verify at all.
    proven(chain, anchor)?;
    let now = anchor::now_unix();
    let live = anchor
        .live_chain(now)
        .map_err(|_| Refusal::UnusableAnchor)?;
    let at = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(now).unwrap_or(0)));
    let name = pki_types::ServerName::try_from(host).ok();
    path::names_operator_peer(
        chain,
        &live,
        at,
        path::pure_algs(),
        server_id,
        name.as_ref(),
    )
    .then_some(())
    .ok_or_else(|| Refused::from(Refusal::PeerIdentityRefused))
}

#[cfg(feature = "operator-credential")]
impl AnchoredPeer {
    /// The checks of an operator's peer: the chain check is the operator rule.
    fn operator(host: &str, server_id: Option<Arc<str>>, anchor: ServerAnchor) -> Self {
        let mut peer = Self::new(
            host,
            Arc::default(),
            anchor.fingerprint().to_owned(),
            1,
            None,
        );
        let counted = Rc::clone(&peer.chain_refusals);
        let why = Rc::clone(&peer.unproven);
        let host = host.to_owned();
        peer.expects_identity = true;
        peer.chain = Closure::<dyn Fn(JsValue) -> JsValue>::new(move |chain: JsValue| {
            let admitted = der_of(&chain)
                .map_err(Refused::from)
                .and_then(|der| operator_admits(&der, &anchor, server_id.as_deref(), &host));
            match admitted {
                Ok(()) => JsValue::UNDEFINED,
                Err(refused) => {
                    why.set(refused.detail);
                    counted.set(counted.get().saturating_add(1));
                    text(&format!(
                        "{}: {}",
                        refused.refusal.code(),
                        refused.stated(server_id.as_deref().unwrap_or(&host))
                    ))
                }
            }
        });
        peer
    }
}

/// The anchored peers called, by `host:port`.
type AnchoredPeers = HashMap<String, Rc<AnchoredPeer>>;

thread_local! {
    /// The anchored peers this module instance has called without a policy. A
    /// peer whose anchor changed gets the next generation, so the exchange
    /// closes the sessions of the old anchor.
    static ANCHORED: RefCell<AnchoredPeers> = RefCell::default();
}

/// The policy of one transport and its clones. Their calls keep peer checks of
/// their own and state an exchange owner of their own, so neither side of the
/// policy is served a session the other opened.
pub(crate) struct Policing {
    policed: Policed,
    /// Unique among the policed transports of this module instance.
    id: u64,
    peers: SendWrapper<RefCell<AnchoredPeers>>,
}

impl Policing {
    pub(crate) fn new(policed: Policed) -> Self {
        Self {
            policed,
            id: next_policy_id(),
            peers: SendWrapper::new(RefCell::default()),
        }
    }

    pub(crate) fn policed(&self) -> &Policed {
        &self.policed
    }

    /// The exchange owner of these calls, under the module's `owner`.
    fn owner(&self, owner: &str) -> String {
        policed_owner(owner, self.id)
    }
}

impl Drop for Policing {
    fn drop(&mut self) {
        release_owner(self.id);
    }
}

/// The server of one operator transport and its clones. Their calls keep peer
/// checks of their own and state an exchange owner of their own, so no session
/// opened under another rule serves them, nor theirs another.
#[cfg(feature = "operator-credential")]
pub(crate) struct Operator {
    server_id: Option<Arc<str>>,
    /// Unique among the policed transports of this module instance.
    id: u64,
    peers: SendWrapper<RefCell<AnchoredPeers>>,
}

#[cfg(feature = "operator-credential")]
impl Operator {
    pub(crate) fn new(server_id: Option<&str>) -> Self {
        Self {
            server_id: server_id.map(Arc::from),
            id: next_policy_id(),
            peers: SendWrapper::new(RefCell::default()),
        }
    }

    /// The SPIFFE ID as the caller stated it.
    pub(crate) fn server_id(&self) -> Option<&str> {
        self.server_id.as_deref()
    }

    /// The exchange owner of these calls, under the module's `owner`.
    fn owner(&self, owner: &str) -> String {
        policed_owner(owner, self.id)
    }

    /// The checks of `target`; the anchor of one transport never changes.
    fn peer(&self, target: &Target, anchor: &ServerAnchor) -> Rc<AnchoredPeer> {
        let key = format!("{}:{}", target.host, target.port);
        Rc::clone(self.peers.borrow_mut().entry(key).or_insert_with(|| {
            Rc::new(AnchoredPeer::operator(
                &target.host,
                self.server_id.clone(),
                anchor.clone(),
            ))
        }))
    }
}

#[cfg(feature = "operator-credential")]
impl Drop for Operator {
    fn drop(&mut self) {
        release_owner(self.id);
    }
}

impl Drop for Ambient {
    fn drop(&mut self) {
        release_owner(self.id);
    }
}

/// Tells the exchange to close the sessions of the transport `id`. A call holds
/// its transport's policy until the response head arrived, so none is left to
/// open a session afterwards. A host without the slot or without `release` holds
/// nothing to tell.
fn release_owner(id: u64) {
    let Ok(exchange) = installed() else {
        return;
    };
    let release = Reflect::get(&exchange, &text("release"))
        .ok()
        .and_then(|value| value.dyn_into::<Function>().ok());
    let owner = WORKLOAD
        .try_with(|workload| workload.owner.clone())
        .ok()
        .flatten();
    if let (Some(release), Some(owner)) = (release, owner) {
        let _released = release.call1(&exchange, &text(&policed_owner(&owner, id)));
    }
}

/// An id no other policed transport of this module instance has.
fn next_policy_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn policed_owner(owner: &str, id: u64) -> String {
    format!("{owner}/p{id}")
}

/// The policy of one ambient transport and its clones, standing in place of the
/// in-fleet rule over the URL label. The check is built for the identity the
/// call is made with, so a new identity is a new check, told its SPIFFE ID, on
/// sessions of a new generation.
pub(crate) struct Ambient {
    policy: Arc<dyn PeerPolicy>,
    id: u64,
    /// The check of the newest identity called with, and its generation.
    check: SendWrapper<RefCell<Option<(u32, Rc<PeerCheck>)>>>,
    /// The same, for each pinned set called with.
    pinned: SendWrapper<RefCell<PinnedChecks>>,
    /// The Workload API a test lane named in place of the platform one.
    workload: Option<SendWrapper<Rc<Workload>>>,
}

/// The newest check of each pinned set, and the identity generation it was
/// built for.
type PinnedChecks = HashMap<Arc<BTreeSet<String>>, (u32, Rc<PeerCheck>)>;

impl Ambient {
    pub(crate) fn new(policy: Arc<dyn PeerPolicy>) -> Self {
        Self {
            policy,
            id: next_policy_id(),
            check: SendWrapper::new(RefCell::default()),
            pinned: SendWrapper::new(RefCell::default()),
            workload: None,
        }
    }

    /// Over the Workload API at `socket` in place of the platform one.
    #[cfg(feature = "testkit")]
    pub(crate) fn at(socket: &str, policy: Arc<dyn PeerPolicy>) -> Self {
        let mut ambient = Self::new(policy);
        ambient.workload = Some(SendWrapper::new(Rc::new(Workload::at(socket))));
        ambient
    }

    /// The Workload API connection the identity is read from.
    fn workload(&self) -> Rc<Workload> {
        self.workload
            .as_ref()
            .map_or_else(platform_workload, |own| Rc::clone(own))
    }

    fn owner(&self, owner: &str) -> String {
        policed_owner(owner, self.id)
    }

    fn check_for(&self, identity: &Identity) -> Rc<PeerCheck> {
        let mut held = self.check.borrow_mut();
        match &*held {
            Some((generation, check)) if *generation == identity.generation => {
                return Rc::clone(check);
            }
            _ => {}
        }
        let own = Some(identity.svid.spiffe_id.clone());
        let check = Rc::new(PeerCheck::policed(
            Policed::new(Arc::clone(&self.policy), own),
            &identity.svid.bundle_pem,
        ));
        *held = Some((identity.generation, Rc::clone(&check)));
        check
    }

    /// The check of a peer that must pass this policy and be one of `pin`.
    fn pinned_check_for(&self, identity: &Identity, pin: &PeerPin) -> Rc<PeerCheck> {
        let mut held = self.pinned.borrow_mut();
        match held.get(pin.ids()) {
            Some((generation, check)) if *generation == identity.generation => {
                return Rc::clone(check);
            }
            _ => {}
        }
        let policy = Some(Arc::clone(&self.policy));
        let check = Rc::new(PeerCheck::pinned(pin, policy, &identity.svid));
        held.insert(
            Arc::clone(pin.ids()),
            (identity.generation, Rc::clone(&check)),
        );
        check
    }
}

fn anchored_peer(
    target: &Target,
    anchor: &ServerAnchor,
    presented: Option<&ClientIdentity>,
    policing: Option<&Policing>,
) -> Rc<AnchoredPeer> {
    match policing {
        Some(policing) => peer_in(
            &mut policing.peers.borrow_mut(),
            target,
            anchor,
            presented,
            Some(&policing.policed),
        ),
        None => {
            ANCHORED.with(|peers| peer_in(&mut peers.borrow_mut(), target, anchor, presented, None))
        }
    }
}

/// The checks of `target` kept in `peers`, built anew when what they check
/// changed.
fn peer_in(
    peers: &mut AnchoredPeers,
    target: &Target,
    anchor: &ServerAnchor,
    presented: Option<&ClientIdentity>,
    policed: Option<&Policed>,
) -> Rc<AnchoredPeer> {
    // A change of anchor, of presented identity or of expected peer is a new
    // generation, so no session outlives what it was opened under.
    let fingerprint = presented.map_or_else(
        || anchor.fingerprint().to_owned(),
        |presented| format!("{} {}", anchor.fingerprint(), presented.fingerprint()),
    );
    let key = format!("{}:{}", target.host, target.port);
    let next = match peers.get(&key) {
        Some(known) if known.fingerprint == fingerprint => {
            return Rc::clone(known);
        }
        Some(known) => known.generation.saturating_add(1),
        None => 1,
    };
    let peer = Rc::new(AnchoredPeer::new(
        &target.host,
        presented.map_or_else(Arc::default, |presented| Arc::clone(presented.peers())),
        fingerprint,
        next,
        policed.map(|policed| (policed.clone(), anchor.clone())),
    ));
    peers.insert(key, Rc::clone(&peer));
    peer
}

/// One generation of the caller's identity: an X509-SVID, and the peer checks
/// built for it. Dropped when the generation is replaced and the calls that
/// took it have finished, which drops the closures with it.
struct Identity {
    generation: u32,
    svid: Svid,
    /// The end of the leaf's validity (unix seconds); `None` when unreadable.
    not_after: Option<i64>,
    peers: RefCell<HashMap<String, Rc<PeerCheck>>>,
    pinned: RefCell<HashMap<Arc<BTreeSet<String>>, Rc<PeerCheck>>>,
}

impl Identity {
    fn pinned_check_for(&self, pin: &PeerPin) -> Rc<PeerCheck> {
        let mut pinned = self.pinned.borrow_mut();
        Rc::clone(
            pinned
                .entry(Arc::clone(pin.ids()))
                .or_insert_with(|| Rc::new(PeerCheck::pinned(pin, None, &self.svid))),
        )
    }

    fn check_for(&self, peer: &str) -> Rc<PeerCheck> {
        let mut peers = self.peers.borrow_mut();
        Rc::clone(
            peers
                .entry(peer.to_owned())
                .or_insert_with(|| Rc::new(PeerCheck::new(peer.to_owned()))),
        )
    }
}

enum State {
    Idle,
    Opening(Promise),
    Live(Rc<Identity>),
}

/// 128 random bits as hex, from the host's `crypto.getRandomValues`. `None`
/// when the host has no such source: the owner isolates the sessions of one
/// module instance from another's, so a guessable one is no owner at all.
fn random_owner() -> Option<String> {
    let bytes = Uint8Array::new_with_length(16);
    let global: JsValue = js_sys::global().into();
    let crypto = lookup(&global, &["crypto"])?;
    Reflect::get(&crypto, &text("getRandomValues"))
        .ok()?
        .dyn_into::<Function>()
        .ok()?
        .call1(&crypto, &bytes)
        .ok()?;
    Some(identity::owner_id(&bytes.to_vec()))
}

fn no_owner() -> ConnectError {
    ConnectError::failed_precondition(
        "this Node host has no crypto.getRandomValues, so the SDK cannot isolate its sessions",
    )
}

/// When the validity of the first certificate of `cert_pem` ends.
fn end_of_leaf(cert_pem: &str) -> Option<i64> {
    let (_, leaf) = parse_x509_pem(cert_pem.as_bytes()).ok()?;
    let end = leaf.parse_x509().ok()?.validity().not_after.timestamp();
    Some(end)
}

/// The caller's Workload API connection, one per socket and wasm module
/// instance.
struct Workload {
    socket: String,
    /// Opaque, random, stable for the life of the module instance. Generations
    /// are comparable only within one owner. `None` when the host has no
    /// randomness; every exchange call then fails closed.
    owner: Option<String>,
    generation: Cell<u32>,
    state: RefCell<State>,
}

thread_local! {
    static WORKLOAD: Rc<Workload> = Rc::new(Workload::at(identity::WORKLOAD_API_SOCKET));
}

fn platform_workload() -> Rc<Workload> {
    WORKLOAD.with(Rc::clone)
}

/// Settles the promise an opening call waits on, once.
#[derive(Clone, Default)]
struct Settle(Rc<RefCell<Option<(Function, Function)>>>);

impl Settle {
    fn arm(&self, resolve: Function, reject: Function) {
        *self.0.borrow_mut() = Some((resolve, reject));
    }

    fn ready(&self) {
        let armed = self.0.borrow_mut().take();
        if let Some((resolve, _)) = armed {
            let _called = resolve.call0(&JsValue::UNDEFINED);
        }
    }

    /// Rejects with `detail`, or with `null` when there is no Workload API.
    fn failed(&self, detail: Option<&str>) {
        let armed = self.0.borrow_mut().take();
        if let Some((_, reject)) = armed {
            let reason = detail.map_or(JsValue::NULL, text);
            let _called = reject.call1(&JsValue::UNDEFINED, &reason);
        }
    }
}

enum Step {
    Ready(Rc<Identity>),
    Wait(Promise),
}

impl Workload {
    fn at(socket: &str) -> Self {
        Self {
            socket: socket.to_owned(),
            owner: random_owner(),
            generation: Cell::new(0),
            state: RefCell::new(State::Idle),
        }
    }

    /// The identity now, or the promise of the first one, opening the stream when
    /// none is open.
    fn step(self: &Rc<Self>) -> Result<Step, ConnectError> {
        match &*self.state.borrow() {
            State::Live(identity) => return Ok(Step::Ready(Rc::clone(identity))),
            State::Opening(ready) => return Ok(Step::Wait(ready.clone())),
            State::Idle => {}
        }
        let owner = self.owner.clone().ok_or_else(no_owner)?;
        let settle = Settle::default();
        let ready = Promise::new(&mut |resolve, reject| settle.arm(resolve, reject));
        *self.state.borrow_mut() = State::Opening(ready.clone());
        wasm_bindgen_futures::spawn_local(Rc::clone(self).run(owner, settle));
        Ok(Step::Wait(ready))
    }

    /// Follows the stream until it ends, then forgets the identity so the next
    /// call opens it again.
    async fn run(self: Rc<Self>, owner: String, settle: Settle) {
        let ended = self.read(&owner, &settle).await;
        *self.state.borrow_mut() = State::Idle;
        settle.failed(ended.as_deref());
    }

    /// Reads X509-SVID updates, installing each as the next generation. Returns
    /// why the stream ended, or `None` when there is no Workload API.
    async fn read(&self, owner: &str, settle: &Settle) -> Option<String> {
        let guard = match AbortOnDrop::new() {
            Ok(guard) => guard,
            Err(error) => return Some(error.to_string()),
        };
        let opened = open_stream(owner, &self.socket, &guard.controller.signal()).await;
        let (head, mut body) = match opened {
            Ok(opened) => opened,
            Err(ended) => return ended,
        };
        let mut pending = Vec::new();
        while let Some(frame) = body.frame().await {
            match frame {
                Ok(frame) => {
                    if let Ok(data) = frame.into_data() {
                        pending.extend_from_slice(&data);
                    }
                }
                Err(error) => return Some(error.to_string()),
            }
            match take_svids(&mut pending) {
                Ok(svids) => {
                    if let Some(svid) = svids.into_iter().last() {
                        self.install(svid);
                        settle.ready();
                    }
                }
                Err(detail) => return Some(detail),
            }
        }
        Some(
            trailers_of(&head)
                .and_then(|trailers| grpc_refusal(&trailers))
                .unwrap_or_else(|| "the Workload API stream ended".to_owned()),
        )
    }

    fn install(&self, svid: Svid) {
        let generation = self.generation.get().saturating_add(1);
        self.generation.set(generation);
        let not_after = end_of_leaf(&svid.cert_pem);
        *self.state.borrow_mut() = State::Live(Rc::new(Identity {
            generation,
            svid,
            not_after,
            peers: RefCell::default(),
            pinned: RefCell::default(),
        }));
    }
}

/// The identity of the caller now, waiting for the Workload API's first answer.
/// An expired certificate is no identity.
async fn current_identity(
    workload: &Rc<Workload>,
    host: &str,
) -> Result<Rc<Identity>, ConnectError> {
    loop {
        match workload.step()? {
            Step::Ready(identity) => {
                return match identity.not_after {
                    Some(end) if anchor::now_unix() < end => Ok(identity),
                    _ => Err(Refusal::WorkloadIdentityUnavailable
                        .into_error("the workload identity expired")),
                };
            }
            Step::Wait(ready) => {
                let _settled = JsFuture::from(ready).await.map_err(|reason| {
                    reason.as_string().map_or_else(
                        || identity::no_workload_identity(host),
                        |detail| Refusal::WorkloadIdentityUnavailable.into_error(&detail),
                    )
                })?;
            }
        }
    }
}

/// The SPIFFE ID of the caller now, on Node alone.
pub(crate) async fn own_spiffe_id(ambient: &Ambient) -> Result<String, ConnectError> {
    if !is_node() {
        return Err(
            Refusal::WorkloadIdentityUnavailable.into_error("this host has no workload identity")
        );
    }
    let identity = current_identity(&ambient.workload(), "the caller").await?;
    Ok(identity.svid.spiffe_id.clone())
}

/// The complete X509-SVID messages of `pending`, removed from it.
fn take_svids(pending: &mut Vec<u8>) -> Result<Vec<Svid>, String> {
    let (messages, rest) = identity::grpc_frames(pending)?;
    let svids = messages
        .into_iter()
        .map(identity::first_svid)
        .collect::<Result<Vec<_>, _>>()?;
    let consumed = pending.len() - rest.len();
    pending.drain(..consumed);
    Ok(svids)
}

/// `object[key]` as `read` takes it: `Some(None)` when the key is absent,
/// `None` when `read` refuses its value.
fn field<T>(
    object: &JsValue,
    key: &str,
    read: impl FnOnce(&JsValue) -> Option<T>,
) -> Option<Option<T>> {
    let value = Reflect::get(object, &text(key)).ok()?;
    if value.is_undefined() {
        return Some(None);
    }
    read(&value).map(Some)
}

/// A JS number that is a whole number of `T`.
fn whole<T: FromStr>(value: &JsValue) -> Option<T> {
    value.as_f64()?.to_string().parse().ok()
}

/// What a host's `ExchangeWire` states, and the HTTP/2 code beside it; `None`
/// for an unknown stage or a malformed field, so no partial record passes.
fn reported(wire: &JsValue) -> Option<(WireFacts, Option<u32>)> {
    let stage = field(wire, "stage", JsValue::as_string)??;
    let address = field(wire, "remoteAddress", |value: &JsValue| {
        value.as_string()?.parse::<IpAddr>().ok()
    })?;
    let remote = match (address, field(wire, "remotePort", whole::<u16>)?) {
        (Some(address), Some(port)) => Some(SocketAddr::new(address, port)),
        (None, None) => None,
        _ => return None,
    };
    let facts = WireFacts {
        remote,
        stage: WireStage::from_name(&stage)?,
        tls_version: field(wire, "tlsVersion", |value: &JsValue| {
            value.as_string()?.parse::<TlsVersion>().ok()
        })?,
        alpn: field(wire, "alpn", JsValue::as_string)?,
        bytes_written: field(wire, "bytesWritten", whole::<u64>)?,
        bytes_read: field(wire, "bytesRead", whole::<u64>)?,
        error_code: WireErrorCode::Other,
        presented: None,
        certificate: None,
        hop_headers: Vec::new(),
    };
    Some((facts, field(wire, "h2Code", whole::<u32>)?))
}

/// What a handshake sending the first certificate of `pem` presents.
fn leaf_presented(pem: &str) -> Option<PresentedIdentity> {
    let (_, block) = parse_x509_pem(pem.as_bytes()).ok()?;
    crate::wire::presented(&block.contents)
}

/// What this side adds to the socket facts a host states of one call.
#[derive(Clone)]
pub(crate) struct Reporting {
    /// The PEM the call set as `tls.cert`, read only when a failure states it.
    cert: Option<Rc<str>>,
}

impl Reporting {
    /// The facts of the host's `wire`, with the code `named` gives them.
    fn facts(
        &self,
        wire: &JsValue,
        named: impl FnOnce(WireStage, Option<u32>) -> WireErrorCode,
    ) -> Option<WireFacts> {
        let (mut facts, h2_code) = reported(wire)?;
        facts.error_code = named(facts.stage, h2_code);
        // No certificate is sent before the handshake.
        if !matches!(facts.stage, WireStage::Dns | WireStage::TcpConnect) {
            facts.presented = self.cert.as_deref().and_then(leaf_presented);
        }
        Some(facts)
    }

    /// `failure`, made of the host's `error`, carrying the facts of
    /// `error.wire`. `refused` is the code of a refusal this side made, and
    /// `fault` the certificate fault of one the host raised no code for.
    pub(crate) fn attach(
        &self,
        failure: ConnectError,
        error: &JsValue,
        refused: Option<WireErrorCode>,
        fault: Option<CertificateFault>,
    ) -> ConnectError {
        let Some(wire) = lookup(error, &["wire"]) else {
            return failure;
        };
        let string = |key: &str| lookup(error, &[key]).and_then(|value| value.as_string());
        let aborted = matches!(
            string("name").as_deref(),
            Some("AbortError" | "TimeoutError")
        );
        let code = string("code");
        let facts = self.facts(&wire, |stage, h2_code| {
            WireErrorCode::of_exchange(stage, aborted, refused, code.as_deref(), h2_code)
        });
        let stream_reset = lookup(&wire, &["streamReset"]).and_then(|value| value.as_bool());
        let facts = facts.map(|mut facts| {
            if facts.error_code == WireErrorCode::CertificateRefused {
                facts.certificate = fault.or_else(|| {
                    Some(
                        code.as_deref()
                            .map_or(CertificateFault::Other, CertificateFault::from_node_code),
                    )
                });
            }
            facts
        });
        match facts {
            Some(facts) => Carried::of_stream(failure, facts, stream_reset == Some(true)),
            None => failure,
        }
    }
}

/// The `recordWire` of one attempt: the host calls it as this side abandons the
/// exchange, and its first well-formed record is kept.
struct Sink {
    listening: Rc<Cell<bool>>,
    closure: Closure<dyn Fn(JsValue)>,
}

impl Sink {
    fn new(recorder: WireRecorder, reporting: Reporting) -> Self {
        let listening = Rc::new(Cell::new(true));
        let open = Rc::clone(&listening);
        let closure = Closure::<dyn Fn(JsValue)>::new(move |wire: JsValue| {
            if !open.get() {
                return;
            }
            if let Some(facts) = reporting.facts(&wire, |_, _| WireErrorCode::Canceled) {
                open.set(false);
                recorder.record(facts);
            }
        });
        Self { listening, closure }
    }

    fn function(&self) -> &JsValue {
        self.closure.as_ref()
    }

    /// Runs `discard`, which ends a response the call does not deliver, and
    /// records nothing of it.
    fn unheard(&self, discard: impl FnOnce()) {
        let open = self.listening.replace(false);
        discard();
        self.listening.set(open);
    }
}

/// One call to the exchange.
struct Call<'a> {
    connect: Object,
    owner: &'a str,
    generation: u32,
    method: &'a str,
    path: &'a str,
    headers: Array,
    /// The names among `headers` the host must send unindexed.
    sensitive: Array,
    body: &'a [u8],
    signal: &'a AbortSignal,
    check: Option<&'a PeerCheck>,
    anchored: Option<&'a AnchoredPeer>,
    record: Option<&'a JsValue>,
    /// The pinned set, which keys the host's connections.
    peers: Option<&'a PeerPin>,
    /// Nobody waits for the call: the host's connection is not held for it.
    background: bool,
}

impl Call<'_> {
    fn request(&self) -> Object {
        object(&[
            ("connect", self.connect.clone().into()),
            ("owner", text(self.owner)),
            ("generation", JsValue::from_f64(f64::from(self.generation))),
            ("method", text(self.method)),
            ("path", text(self.path)),
            ("headers", self.headers.clone().into()),
            ("sensitive", self.sensitive.clone().into()),
            ("body", Uint8Array::from(self.body).into()),
            ("signal", self.signal.clone().into()),
            (
                "peerAdmissible",
                self.check
                    .map(|check| check.function().clone())
                    .or_else(|| self.anchored.map(|peer| peer.chain.as_ref().clone()))
                    .unwrap_or(JsValue::NULL),
            ),
            (
                "destinationAdmissible",
                self.anchored
                    .map_or(JsValue::NULL, |peer| peer.destination.as_ref().clone()),
            ),
            ("recordWire", self.record.cloned().unwrap_or(JsValue::NULL)),
            (
                "peers",
                self.peers.map_or(JsValue::NULL, |pin| {
                    pin.ids()
                        .iter()
                        .map(|id| text(id))
                        .collect::<Array>()
                        .into()
                }),
            ),
            ("background", JsValue::from_bool(self.background)),
        ])
    }

    async fn send(&self, exchange: &Function) -> Result<JsValue, JsValue> {
        let outcome = exchange.call1(&JsValue::UNDEFINED, &self.request())?;
        JsFuture::from(Promise::resolve(&outcome)).await
    }
}

/// The projected workload token, read through the host on every call. Text that
/// is no header value is dropped here, since a host's refusal of a header quotes
/// its value.
async fn workload_token() -> Option<String> {
    let content = host::read_text(identity::WORKLOAD_API_TOKEN).await?;
    let token = content.trim();
    (!token.is_empty() && HeaderValue::from_str(token).is_ok()).then(|| token.to_owned())
}

/// The Workload API stream: `{unix}` form, generation 0, no identity.
async fn open_stream(
    owner: &str,
    socket: &str,
    signal: &AbortSignal,
) -> Result<(JsValue, FetchBody), Option<String>> {
    let exchange = installed().map_err(|error| Some(error.to_string()))?;
    let headers = Array::of3(
        &Array::of2(&text("content-type"), &text("application/grpc")),
        &Array::of2(&text("te"), &text("trailers")),
        &Array::of2(&text("workload.spiffe.io"), &text("true")),
    );
    let sensitive = Array::new();
    if let Some(token) = workload_token().await {
        headers.push(&Array::of2(&text(WORKLOAD_TOKEN_HEADER), &text(&token)));
        sensitive.push(&text(WORKLOAD_TOKEN_HEADER));
    }
    let frame = identity::fetch_request_frame();
    let call = Call {
        connect: object(&[("unix", text(socket))]),
        owner,
        generation: 0,
        method: "POST",
        path: FETCH_X509_SVID,
        headers,
        sensitive,
        body: &frame,
        signal,
        check: None,
        anchored: None,
        record: None,
        peers: None,
        background: true,
    };
    let head = call.send(&exchange).await.map_err(|error| {
        let code = lookup(&error, &["code"]).and_then(|value| value.as_string());
        // No file at the socket path: nothing projects a Workload API here.
        (code.as_deref() != Some("ENOENT")).then(|| js_error(&error).to_string())
    })?;
    let (status, headers, body) = parse_head(&head).map_err(|error| Some(error.to_string()))?;
    // A call refused before any message states its status in the headers.
    if let Some(refusal) = grpc_refusal(&headers) {
        return Err(Some(refusal));
    }
    if status != StatusCode::OK {
        return Err(Some(format!("the Workload API answered {status}")));
    }
    Ok((head, FetchBody::new(body)))
}

/// The trailers of an exchange response whose body has ended; `None` from a
/// host that states none.
fn trailers_of(head: &JsValue) -> Option<HeaderMap> {
    let trailers = lookup(head, &["trailers"])?.dyn_into::<Function>().ok()?;
    let entries = trailers.call0(head).ok()?;
    Some(header_map(&entries))
}

/// The refusal a `grpc-status` other than OK states, with its `grpc-message`.
fn grpc_refusal(headers: &HeaderMap) -> Option<String> {
    let status = headers.get("grpc-status")?.to_str().ok()?;
    if status == "0" {
        return None;
    }
    let code = status
        .parse()
        .ok()
        .and_then(ErrorCode::from_grpc_code)
        .map_or("unrecognized", |code| code.as_str());
    let mut refusal = format!("the Workload API refused the stream: {code} (grpc-status {status})");
    if let Some(message) = headers
        .get("grpc-message")
        .and_then(|value| value.to_str().ok())
    {
        // gRPC percent-encodes the message.
        let message =
            js_sys::decode_uri_component(message).map_or_else(|_| message.to_owned(), String::from);
        refusal.push_str(": ");
        refusal.push_str(&message);
    }
    Some(refusal)
}

/// The status, headers and body stream of an exchange response.
fn parse_head(
    head: &JsValue,
) -> Result<(StatusCode, HeaderMap, Option<ReadableStream>), ConnectError> {
    let status = lookup(head, &["status"])
        .and_then(|value| value.as_f64())
        .and_then(|value| value.to_string().parse::<u16>().ok())
        .and_then(|value| StatusCode::from_u16(value).ok())
        .ok_or_else(|| ConnectError::internal("the exchange answered no valid status"))?;
    let headers = lookup(head, &["headers"])
        .map(|entries| header_map(&entries))
        .unwrap_or_default();
    let body = lookup(head, &["body"])
        .filter(JsValue::is_object)
        .map(JsCast::unchecked_into::<ReadableStream>);
    Ok((status, headers, body))
}

/// The headers of the exchange's `[name, value]` entries.
fn header_map(entries: &JsValue) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for entry in Array::from(entries).iter() {
        if let Some((name, value)) = header_of(&entry) {
            headers.append(name, value);
        }
    }
    headers
}

/// Where a URI is to be reached.
struct Target {
    scheme: String,
    host: String,
    port: u16,
}

impl Target {
    fn of(uri: &Uri) -> Result<Self, ConnectError> {
        let scheme = match uri.scheme_str() {
            Some(scheme @ ("http" | "https")) => scheme.to_owned(),
            _ => {
                return Err(ConnectError::invalid_argument(
                    "the base URL is not an http or https URL",
                ));
            }
        };
        let host = uri
            .host()
            .ok_or_else(|| ConnectError::invalid_argument("the base URL names no host"))?
            .trim_matches(['[', ']'])
            .to_owned();
        let port = crate::dialed_port(uri, if scheme == "https" { 443 } else { 80 })
            .ok_or_else(|| ConnectError::invalid_argument("the base URL states no port number"))?;
        Ok(Self { scheme, host, port })
    }

    fn connect(&self, tls: JsValue) -> Object {
        let tcp = object(&[
            ("host", text(&self.host)),
            ("port", JsValue::from_f64(f64::from(self.port))),
            ("servername", text(&self.host)),
            ("tls", tls),
        ]);
        object(&[("tcp", tcp.into())])
    }
}

/// Whether the installed exchange states that it keeps a session per peer set.
fn keys_peers(exchange: &Function) -> bool {
    Reflect::get(exchange, &text("keysPeers"))
        .ok()
        .and_then(|value| value.as_bool())
        == Some(true)
}

/// Sends a request through the host exchange and returns the response head and
/// its body stream.
pub(crate) async fn send(
    anchoring: Option<&Anchoring>,
    ambient: Option<&Ambient>,
    pin: Option<&PeerPin>,
    outgoing: &Outgoing,
    mut visit: Option<Visit>,
    recorder: Option<WireRecorder>,
) -> Result<Response<FetchBody>, ConnectError> {
    let Outgoing {
        method,
        uri,
        headers,
        payload,
        background,
        ..
    } = outgoing;
    let anchor = anchoring.map(|pinned| &*pinned.anchor);
    let presented = anchoring.and_then(|pinned| pinned.identity.as_ref());
    let policing = anchoring.and_then(|pinned| pinned.policing.as_deref());
    let exchange = installed().map_err(|error| match anchor {
        Some(_) => Refusal::UnusableAnchor.into_error(
            "this Node host has no api-bones exchange: load the SDK runtime's node entry",
        ),
        None => error,
    })?;
    let owner = WORKLOAD
        .with(|workload| workload.owner.clone())
        .ok_or_else(no_owner)?;
    let owner = match (policing, ambient) {
        (Some(policing), _) => policing.owner(&owner),
        (None, Some(ambient)) => ambient.owner(&owner),
        (None, None) => owner,
    };
    #[cfg(feature = "operator-credential")]
    let operator = anchoring.and_then(|pinned| pinned.operator.as_deref());
    #[cfg(feature = "operator-credential")]
    let owner = match operator {
        Some(operator) => operator.owner(&owner),
        None => owner,
    };
    let target = Target::of(uri)?;
    if anchor.is_some() {
        let authority = uri.authority().map_or("", |authority| authority.as_str());
        anchor::check_anchored_url(&target.scheme, authority).map_err(|refusal| {
            refusal.into_error("an anchored peer is reached over https without userinfo")
        })?;
    }
    let profile = identity::profile_of(&target.scheme, &target.host).map_err(|refusal| {
        refusal.into_error(&format!(
            "{} is a workload of the fleet and needs https",
            target.host
        ))
    })?;
    // An ambient policy is asked about workloads of the fleet only: nothing
    // else is checked by it, so nothing else is dialed.
    if ambient.is_some() && profile == Profile::Public {
        return Err(Refusal::PeerDestinationRefused
            .into_error(&format!("{} is not a workload of the fleet", target.host)));
    }
    // A request with no anchor has the bundle of the workload identity as its
    // only root, which no host outside the fleet is verified against.
    let unanchored = || {
        Refusal::PeerSetUnanchored.into_error(&format!(
            "{} is not a workload of the fleet and the request presents no client identity",
            target.host
        ))
    };
    let in_fleet = match (anchor, profile) {
        // Only a bootstrap and an operator transport call a workload of the
        // fleet with no client certificate.
        (Some(_), Profile::InFleet { .. })
            if presented.is_none()
                && !anchoring.is_some_and(|own| own.bootstrap || own.operated()) =>
        {
            return Err(identity::no_workload_identity(&target.host)
                .with_source(api_bones::connect::LocalPeerRefusal::new()));
        }
        (Some(_), _) => None,
        (None, Profile::InFleet { label }) => Some(label),
        (None, Profile::Public) => return Err(unanchored()),
    };
    // An exchange that does not key its sessions by the pinned set could serve
    // this request on a session admitted for another set.
    if pin.is_some() && !keys_peers(&exchange) {
        return Err(Refusal::PeerSetUnanchored.into_error(
            "the installed exchange does not keep a session per peer set: upgrade the SDK runtime",
        ));
    }
    let anchored = anchor.map(|anchor| {
        #[cfg(feature = "operator-credential")]
        if let Some(operator) = operator {
            return (operator.peer(&target, anchor), anchor);
        }
        let peer = anchored_peer(&target, anchor, presented, policing);
        (peer, anchor)
    });

    let anchored_connect = match &anchored {
        Some((peer, anchor)) => {
            let ca = anchor
                .live_pem(anchor::now_unix())
                .map_err(anchor::AnchorError::into_error)?;
            let chain: Option<Rc<str>> = presented.map(|presented| presented.chain_pem().into());
            let (cert, key) = presented
                .zip(chain.as_deref())
                .map_or((JsValue::NULL, JsValue::NULL), |(presented, chain)| {
                    (text(chain), text(&presented.key_pem()))
                });
            let tls = object(&[("ca", text(&ca)), ("cert", cert), ("key", key)]);
            Some((
                target.connect(tls.into()),
                peer.generation,
                Rc::clone(peer) as Rc<dyn Any>,
                chain,
            ))
        }
        None => None,
    };

    // The last of these is the PEM set as `tls.cert`.
    let (connect, generation, check, held, cert): (
        _,
        _,
        Option<Rc<PeerCheck>>,
        Option<Rc<dyn Any>>,
        Option<Rc<str>>,
    ) = match (anchored_connect, in_fleet) {
        (Some((connect, generation, held, chain)), _) => {
            (connect, generation, None, Some(held), chain)
        }
        (None, None) => return Err(unanchored()),
        (None, Some(label)) => {
            let workload = ambient.map_or_else(platform_workload, Ambient::workload);
            let identity = current_identity(&workload, &target.host).await?;
            let check = match (pin, ambient) {
                (Some(pin), ambient) => {
                    // No federation: refused before the peer is dialed.
                    if !pin.within_trust_domain_of(&identity.svid.spiffe_id) {
                        return Err(Refusal::PeerSetUnanchored.into_error(
                            "a pinned peer is outside the trust domain of the workload identity",
                        ));
                    }
                    ambient.map_or_else(
                        || identity.pinned_check_for(pin),
                        |ambient| ambient.pinned_check_for(&identity, pin),
                    )
                }
                (None, Some(ambient)) => ambient.check_for(&identity),
                (None, None) => {
                    let peer = identity::peer_spiffe_id(&identity.svid.spiffe_id, &label)
                        .map_err(|refusal| refusal.into_error(&identity.svid.spiffe_id))?;
                    identity.check_for(&peer)
                }
            };
            let tls = object(&[
                ("ca", text(&identity.svid.bundle_pem)),
                ("cert", text(&identity.svid.cert_pem)),
                ("key", text(&identity.svid.key_pem)),
            ]);
            let generation = identity.generation;
            let cert = Some(Rc::from(identity.svid.cert_pem.as_str()));
            // The body keeps the check's closure as long as the identity.
            let held = Rc::new((identity, Rc::clone(&check)));
            (
                target.connect(tls.into()),
                generation,
                Some(check),
                Some(held as Rc<dyn Any>),
                cert,
            )
        }
    };

    let reporting = Reporting { cert };
    // Declared before the guard, so it is alive when the guard's abort calls it.
    let sink = recorder.map(|recorder| Sink::new(recorder, reporting.clone()));
    let guard = AbortOnDrop::new()?;
    let signal = guard.controller.signal();
    let path = uri
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str);
    let outgoing = stated(headers, &mut visit);
    let mut call = Call {
        connect,
        owner: &owner,
        generation,
        method: method.as_str(),
        path,
        headers: pairs_of(&outgoing),
        sensitive: sensitive_of(&outgoing),
        body: payload,
        signal: &signal,
        check: check.as_deref(),
        anchored: anchored.as_ref().map(|(peer, _)| &**peer),
        record: sink.as_ref().map(Sink::function),
        peers: pin,
        background: *background,
    };
    let refusals_before = check.as_ref().map_or(0, |check| check.refusals.get());
    let anchored_before = anchored.as_ref().map_or((0, 0, 0), |(peer, _)| {
        (
            peer.chain_refusals.get(),
            peer.destination_refusals.get(),
            peer.policy_refused.get().0,
        )
    });
    let failed = |error: JsValue| {
        let (failure, refused) = match &anchored {
            Some((peer, _)) => anchored_error(&error, peer, anchored_before),
            None => exchange_error(&error, check.as_deref(), refusals_before),
        };
        // Without an expected identity the chain check refuses a name alone.
        let misnamed = anchored
            .as_ref()
            .filter(|(peer, _)| {
                !peer.expects_identity && peer.chain_refusals.get() > anchored_before.0
            })
            .map(|_| CertificateFault::NotValidForName);
        reporting.attach(failure, &error, refused, misnamed)
    };
    // The request's one replay, taken by a send that never ran or by a refusal
    // that handed the session a new CSRF token.
    let sent = api_bones_rt::Instant::now();
    let first = match call.send(&exchange).await {
        Ok(head) => {
            let head = parse_head(&head)?;
            if keep(visit.as_ref(), &head) {
                Ok(head)
            } else {
                return Ok(answered(guard, head, held, sink, reporting.clone()));
            }
        }
        Err(error) if never_ran(&error) => Err(error),
        Err(error) => return Err(failed(error)),
    };
    let Some(again) = replay_headers(headers, sent) else {
        return match first {
            Ok(head) => Ok(answered(guard, head, held, sink, reporting.clone())),
            Err(error) => Err(failed(error)),
        };
    };
    if let Ok((_, _, Some(refused))) = &first {
        match &sink {
            Some(sink) => sink.unheard(|| release(refused)),
            None => release(refused),
        }
    }
    let outgoing = stated(&again, &mut visit);
    call.headers = pairs_of(&outgoing);
    call.sensitive = sensitive_of(&outgoing);
    let head = parse_head(&call.send(&exchange).await.map_err(failed)?)?;
    keep(visit.as_ref(), &head);
    Ok(answered(guard, head, held, sink, reporting))
}

/// A response head as the host answered it.
type Head = (StatusCode, HeaderMap, Option<ReadableStream>);

/// The headers of one send, stating what the session of `visit` sends.
fn stated(headers: &HeaderMap, visit: &mut Option<Visit>) -> HeaderMap {
    let mut headers = headers.clone();
    if let Some(visit) = visit {
        visit.state(&mut headers);
    }
    headers
}

/// Keeps what `head` sets in the session of `visit`, and answers whether it
/// asks for the request to be replayed with the session's new CSRF token.
fn keep(visit: Option<&Visit>, head: &Head) -> bool {
    visit.is_some_and(|visit| visit.keep(head.0, &head.1))
}

/// Releases the body of a response nobody will read.
fn release(body: &ReadableStream) {
    let cancelled = body.cancel();
    wasm_bindgen_futures::spawn_local(async move {
        let _outcome = JsFuture::from(cancelled).await;
    });
}

/// The response the codec layer reads, holding what its connection needs until
/// the body is done with. The body keeps `sink` for its own cancellation.
fn answered(
    guard: AbortOnDrop,
    head: Head,
    held: Option<Rc<dyn Any>>,
    sink: Option<Sink>,
    reporting: Reporting,
) -> Response<FetchBody> {
    guard.disarm();
    let (status, headers, body) = head;
    let body = FetchBody::new(body)
        .reporting(reporting)
        .holding(Rc::new((held, sink)));
    let mut answer = Response::new(body);
    *answer.status_mut() = status;
    *answer.headers_mut() = headers;
    answer
}

/// The headers of a request as the pairs the exchange takes.
fn pairs_of(headers: &HeaderMap) -> Array {
    headers
        .iter()
        .map(|(name, value)| {
            Array::of2(
                &text(name.as_str()),
                &text(&String::from_utf8_lossy(value.as_bytes())),
            )
        })
        .collect()
}

/// The names of the headers holding a value marked sensitive.
fn sensitive_of(headers: &HeaderMap) -> Array {
    headers
        .keys()
        .filter(|name| {
            headers
                .get_all(*name)
                .iter()
                .any(http::HeaderValue::is_sensitive)
        })
        .map(|name| text(name.as_str()))
        .collect()
}

/// Whether the host marked the rejection as one of a request that never ran.
fn never_ran(error: &JsValue) -> bool {
    lookup(error, &["neverRan"]).and_then(|value| value.as_bool()) == Some(true)
}

/// The headers to replay a request with, its timeout stating what is left of
/// the budget it stated when it was `sent`; `None` when nothing is left.
pub(crate) fn replay_headers(
    headers: &HeaderMap,
    sent: api_bones_rt::Instant,
) -> Option<HeaderMap> {
    let mut again = headers.clone();
    let Some(budget) = deadline::timeout(headers) else {
        return Some(again);
    };
    let spent = api_bones_rt::Instant::now().saturating_duration_since(sent);
    let left = budget.checked_sub(spent).filter(|left| !left.is_zero())?;
    deadline::rewrite(&mut again, left).then_some(again)
}

/// The Connect error of a rejected exchange: a refused peer when the call was
/// in-fleet and the host's rejection is the peer check's or a chain
/// verification failure, otherwise what the host raised. A refusal comes with
/// the code the socket facts state for it.
fn exchange_error(
    error: &JsValue,
    check: Option<&PeerCheck>,
    refusals_before: u32,
) -> (ConnectError, Option<WireErrorCode>) {
    let Some(check) = check else {
        return (js_error(error), None);
    };
    let code = lookup(error, &["code"]).and_then(|value| value.as_string());
    let refused = if check.refusals.get() > refusals_before {
        check.refused.get()
    } else if code
        .as_deref()
        .is_some_and(identity::is_verification_failure)
    {
        Refused::from(Refusal::PeerIdentityRefused)
    } else {
        return (js_error(error), None);
    };
    (
        refused.refusal.into_error(&refused.stated(&check.expected)),
        Some(WireErrorCode::CertificateRefused),
    )
}

/// The Connect error of a rejected anchored exchange: a refused destination
/// when the destination check refused, the policy's own refusal when the
/// policy refused, a refused peer when the chain check
/// refused or the host's rejection is a chain verification failure, otherwise
/// what the host raised. A refusal comes with the code the socket facts state
/// for it.
fn anchored_error(
    error: &JsValue,
    peer: &AnchoredPeer,
    before: (u32, u32, u32),
) -> (ConnectError, Option<WireErrorCode>) {
    let unadmitted = |refusal: ConnectError| (refusal, Some(WireErrorCode::CertificateRefused));
    let code = lookup(error, &["code"]).and_then(|value| value.as_string());
    if peer.destination_refusals.get() > before.1
        || code.as_deref() == Some(identity::PEER_DESTINATION_REFUSED)
    {
        let refusal = Refusal::PeerDestinationRefused
            .into_error("the peer is at an address that is never dialed");
        return (refusal, Some(WireErrorCode::Other));
    }
    let (count, refused) = peer.policy_refused.get();
    if let Some(refused) = refused.filter(|_| count > before.2) {
        return unadmitted(refused.into_error("the peer was refused by the caller's peer policy"));
    }
    if peer.expects_identity && peer.chain_refusals.get() > before.0 {
        // A detail is stated by an unproven chain alone.
        let (refusal, detail) = peer.unproven.get().map_or(
            (
                Refusal::PeerIdentityRefused,
                "the peer did not present the expected identity",
            ),
            |detail| (Refusal::PeerAnchorRefused, detail),
        );
        return unadmitted(refusal.into_error(detail));
    }
    if peer.chain_refusals.get() > before.0
        || code
            .as_deref()
            .is_some_and(identity::is_verification_failure)
    {
        return unadmitted(
            Refusal::PeerAnchorRefused
                .into_error("the anchor does not vouch for the peer's chain under this host"),
        );
    }
    (js_error(error), None)
}

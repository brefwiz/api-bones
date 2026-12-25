// SPDX-License-Identifier: MIT
//! The call helper every Layer 2 method runs through.
//!
//! One helper decides, once and in Rust, what every language binding would
//! otherwise decide again:
//!
//! - **The call budget.** [`CALL_BUDGET`] is one fixed platform constant, with
//!   no policy field and no caller knob. The deadline is computed once, when
//!   the call starts, and that one instant feeds the [`Deadline`] a request
//!   carries, the [`rt::timeout`] around the whole call, and the `deadline` of
//!   the retry loop. A unary call owns the whole budget. A batch owns it too,
//!   but its deadline is fixed when its work starts, at the first read of its
//!   handle, not when the call is built. A list
//!   owns one budget per page fetch, not one for the walk. A server stream
//!   owns it only until its response head arrives; its lifetime afterwards
//!   belongs to the stream, never to a timeout.
//! - **The caller's identity.** It is read when the call starts, and checked
//!   again before every send and retry and once more after an answer arrived,
//!   before it is delivered. A change refuses the call and clears the revision
//!   cache; the credential a send carries is the one read just before it. A
//!   list walk reads it once, when its first page is requested, and every page
//!   is checked against that one identity, so the walk never continues as
//!   another; a page that was fetched ahead, or replayed from the revision
//!   cache, is checked again before it is delivered. A server stream reads
//!   the identity at open and checks it again before each item is delivered.
//!   A change ends the stream with `IDENTITY_CHANGED`.
//! - **A refused credential.** A server that refuses a request as
//!   unauthenticated is not believed at once: the source is asked once to
//!   renew the credential, and a renewal for the same caller is sent in place
//!   of the refused one, apart from the retry budget. A source with nothing
//!   newer, or a renewal that is refused too, tells the host and fails the
//!   call as unauthenticated; a renewal for another caller is
//!   `IDENTITY_CHANGED`. Nothing is replayed once an item reached the caller:
//!   a refusal before a stream's first item is the open's and is renewed and
//!   replayed once; after an item it tells the host and is not replayed.
//!   Calls refused on the same credential share one renewal: they wait for
//!   it together, each replays the credential it brings, and when it brings
//!   nothing newer the host is told once for all of them.
//! - **Shared reads.** Concurrent identical calls of a method the generated
//!   descriptor declares as a read share one request: [`Call::unary_shared`]
//!   joins every caller of the same method, request, caller headers, budget and
//!   caller identity to one flight, and each gets its own copy of the answer.
//!   The caller's identity is still checked for each caller before its answer
//!   is delivered, a caller that leaves leaves alone, and the request is
//!   cancelled only when the last caller has left. The table lives as long as
//!   its flights do: nothing is kept after a flight settles, and there is no
//!   option to turn the sharing on, off or to tune it.
//! - **The trace context.** The call reads [`CallCtx::current`] synchronously
//!   when it starts, opens its spans against the env's sink, and sends the
//!   `traceparent` (and `tracestate`) of the span it opened.
//! - **Abort.** An [`AbortFlag`] abandons the call and fails it with
//!   `canceled`. A call made inside a browser export takes the export's flag
//!   unless it is given its own.
//!
//! The helper does not build requests: the caller's fetch closure gets an
//! [`Attempt`] and makes the one RPC with it.
//!
//! [`Deadline`]: api_bones_transport::Deadline
//! [`rt::timeout`]: api_bones_rt::timeout

mod abort;
mod attempt;
#[doc(hidden)]
pub mod host;
mod identity;
#[cfg(all(exchange, any(test, all(feature = "wasm", target_arch = "wasm32"))))]
mod jar;
#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
mod observer;
pub(crate) mod peers;
pub mod raw;
mod refusal;
mod reopen;
mod rotate;
mod run;
mod share;
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
mod signals;
mod stamp;
mod store;
#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
mod web_signals;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones::connect::{Idempotency, retries_for};
use api_bones_batch::{Anonymous, CredentialSource, RefreshFlights};
use api_bones_page::{
    ListCall as PageCall, MetadataFetch, Page, PageOptions, PagedRequest, PagedResponse,
    RevisionCache,
};
use api_bones_rt::{BoxFuture, MaybeSend, MaybeSync, SharedFn};
#[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
use api_bones_transport::ServerTrust;
#[cfg(exchange)]
use api_bones_transport::anchor::ServerAnchor;
#[cfg(exchange)]
use api_bones_transport::identity::Refusal;
#[cfg(exchange)]
use api_bones_transport::{ClientIdentity, ClientPresentation, HttpTransport, PeerPolicy};
use connectrpc::ConnectError;
use connectrpc::client::ClientConfig;
use futures_util::{Stream as FutureStream, StreamExt as _, stream};

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
pub(crate) use abort::offering;
pub use abort::{AbortFlag, Aborted};
pub use api_bones::connect::RetryEvent;
pub use api_bones_batch::not_modified;
pub use api_bones_page::{CanonicalPagedRequest, ListMetadata, ListResponse};
pub use api_bones_stream::{MalformedControl, StreamControl, StreamControlled, stream_controlled};
#[cfg(exchange)]
pub use api_bones_transport::{CookieJar, SessionCookie};
pub(crate) use attempt::LatestAttempt;
pub use attempt::{Attempt, WithCall};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use store::service_origin;
pub use store::{HostStore, KEY_PREFIX, Store, StoreFault, StoreScope};

use crate::ctx::CallCtx;
use crate::error::Error;
use crate::handle::{self, Batch, Handle, ListCall, Stream};
use crate::span::{ActiveSpan, SpanKind, Tracer};
use identity::{Session, WalkGuard};
use reopen::Reopen;
use run::{Expects, Plan, Route};
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
use signals::{SessionSignals, SignalHost};
use stamp::ClientStamp;
use store::HostStores;

/// The whole-call time limit, retries included. A fixed platform constant:
/// there is no policy field and no consumer knob.
pub const CALL_BUDGET: Duration = Duration::from_secs(30);

/// A callback with no arguments, shared by the clones of an env.
#[cfg(not(target_arch = "wasm32"))]
pub type Notify = Arc<dyn Fn() + Send + Sync>;
/// A callback with no arguments, shared by the clones of an env.
#[cfg(target_arch = "wasm32")]
pub type Notify = Arc<dyn Fn()>;

/// A page fetch: the request of one page and the [`Attempt`] to send it with.
/// The answer carries whether the server confirmed the cached revision, read
/// with [`not_modified`] from the response headers.
pub type PageSend<Req, Resp> =
    SharedFn<(Req, Attempt), BoxFuture<'static, Result<ListResponse<Resp>, ConnectError>>>;

/// The locale a session names at the time it is asked.
pub(crate) type LocaleSource = SharedFn<(), Option<String>>;

/// Takes the host's page to an address; `false` when the host did not take it.
pub(crate) type Navigator = SharedFn<String, bool>;

/// The client identity a host states at the time it is asked.
#[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
pub(crate) type Restated = SharedFn<(), Option<Result<ClientPresentation, ConnectError>>>;

/// What every call of one client shares: where its credential comes from, where
/// its spans go and what a failure of the credential touches.
#[derive(Clone)]
pub struct CallEnv {
    /// Origin pauses, retry budget and observer, shared by every clone.
    pub(crate) retry: api_bones::connect::RetryState,
    pub(crate) credentials: Arc<dyn CredentialSource>,
    pub(crate) tracer: Tracer,
    pub(crate) cache: Option<RevisionCache>,
    /// Who the env's calls say they are.
    pub(crate) client: ClientStamp,
    /// The locale the env's calls ask their answers in.
    pub(crate) locale: Option<LocaleSource>,
    /// What the env filled of `cache`; `credentials` reads through it.
    pub(crate) session: Option<Session>,
    /// The server the env's calls go to, as [`CallEnv::at`] parsed it. The
    /// revision cache is scoped to it; an env without one caches nothing.
    pub(crate) origin: Option<Arc<str>>,
    /// The scheme, host and port of that server as a page spells its origin;
    /// the host's stores are partitioned by it.
    service_origin: Option<Arc<str>>,
    /// The Layer 2 surface the env's client belongs to; the host's stores are
    /// partitioned by it.
    surface: Option<Arc<str>>,
    /// The browser session a host that is not a browser calls as.
    #[cfg(exchange)]
    pub(crate) jar: Option<CookieJar>,
    /// Set on the env of one call by [`Call::in_background`].
    pub(crate) background: bool,
    /// The client identity the env presents, or why what a host language
    /// stated is unusable:
    /// [`CallEnv::at`] admits the server it is presented to, and every send
    /// carries it.
    #[cfg(exchange)]
    pub(crate) presentation: Option<Result<ClientPresentation, ConnectError>>,
    /// Why this build refuses what its host states: it carries no client
    /// identity and no cookie jar. Such an env sends nothing.
    #[cfg(not(exchange))]
    pub(crate) refused_host: Option<ConnectError>,
    /// The peers the credential source declared when the env was made.
    peers: Option<Arc<BTreeSet<String>>>,
    /// Reads again what a Node or browser host states as its client identity.
    #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
    pub(crate) restated: Option<Restated>,
    /// The server trust a Node or browser host states, or why it is unusable.
    #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
    pub(crate) server_trust: Option<Result<Arc<ServerTrust>, ConnectError>>,
    /// The bytes of the session a host language holds; [`CallEnv::at`] makes
    /// the env's jar over them.
    #[cfg(all(exchange, any(test, all(feature = "wasm", target_arch = "wasm32"))))]
    jar_cell: Option<Arc<dyn jar::JarCell>>,
    /// What the host supplied to keep entries in. An env of a native process
    /// has none.
    stores: HostStores,
    /// How the host moves its page. An env of a native process has none.
    navigator: Option<Navigator>,
    pub(crate) unauthenticated: Option<Notify>,
    /// What a browser host gives the env to join the end-of-session signals
    /// of its origin.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    signal_host: Option<Arc<dyn SignalHost>>,
    /// The signals the env joined once [`CallEnv::at`] named its origin; they
    /// tell the host of an end in place of `unauthenticated`.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    pub(crate) signals: Option<Arc<SessionSignals>>,
    /// The env's calls are sent with the browser's credentials, so a success
    /// of one proves the session live.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    credentialed: bool,
    /// The env presents no credential: `credentials` is the empty identity.
    /// Only the test lane's host asks.
    #[cfg(all(feature = "testkit", not(target_arch = "wasm32")))]
    pub(crate) anonymous: bool,
    #[cfg(all(feature = "testkit", not(target_arch = "wasm32")))]
    pub(crate) relayed: crate::relay::Relayed,
    /// The credential refreshes in flight, shared by every call of the env
    /// and its clones.
    pub(crate) flights: RefreshFlights,
    /// The shared reads in flight, shared by every call of the env and its
    /// clones.
    reads: share::ReadFlights,
}

/// Names where the env's calls go and under which surface; the credential
/// source, the stores and the caches are left out so no credential is shown.
impl std::fmt::Debug for CallEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallEnv")
            .field("service_origin", &self.service_origin)
            .field("surface", &self.surface)
            .field("tracer", &self.tracer)
            .finish_non_exhaustive()
    }
}

impl CallEnv {
    /// An env whose calls are made as `credentials` says, re-read before
    /// every send.
    #[must_use]
    pub fn new(credentials: impl CredentialSource) -> Self {
        let credentials = peers::Pinned::new(credentials);
        Self {
            peers: credentials.declared(),
            credentials: Arc::new(credentials),
            tracer: Tracer::default(),
            cache: None,
            client: ClientStamp::default(),
            locale: None,
            session: None,
            origin: None,
            service_origin: None,
            surface: None,
            #[cfg(exchange)]
            jar: None,
            background: false,
            retry: api_bones::connect::RetryState::default(),
            #[cfg(exchange)]
            presentation: None,
            #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
            restated: None,
            #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
            server_trust: None,
            #[cfg(all(exchange, any(test, all(feature = "wasm", target_arch = "wasm32"))))]
            jar_cell: None,
            #[cfg(not(exchange))]
            refused_host: None,
            stores: HostStores::default(),
            navigator: None,
            unauthenticated: None,
            #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
            signal_host: None,
            #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
            signals: None,
            #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
            credentialed: false,
            #[cfg(all(feature = "testkit", not(target_arch = "wasm32")))]
            anonymous: false,
            #[cfg(all(feature = "testkit", not(target_arch = "wasm32")))]
            relayed: crate::relay::Relayed::default(),
            flights: RefreshFlights::default(),
            reads: share::ReadFlights::default(),
        }
    }

    /// The env a host describes: `credentials` is read before every send, or
    /// the caller presents none when it is `None`; `sink` receives the spans;
    /// every call shares `cache`, in the caller's own slot; `notify` is told of
    /// every unauthenticated refusal the host's own credential could not cure.
    #[doc(hidden)]
    #[must_use]
    pub fn hosted<C: CredentialSource>(
        credentials: Option<C>,
        sink: Arc<dyn crate::span::SpanSink>,
        cache: RevisionCache,
        notify: Notify,
    ) -> Self {
        let env = match credentials {
            Some(credentials) => Self::new(credentials),
            None => Self::anonymous(),
        };
        env.with_tracer(Tracer::new(sink))
            .with_revision_cache(cache)
            .on_unauthenticated(notify)
    }

    /// An env whose calls present no credential.
    #[must_use]
    pub fn anonymous() -> Self {
        Self {
            #[cfg(all(feature = "testkit", not(target_arch = "wasm32")))]
            anonymous: true,
            ..Self::new(Anonymous)
        }
    }

    /// What a test lane's host answers from: the credential source (`None`
    /// for an anonymous env), the tracer's sink, the unauthenticated notifier
    /// the cookie jar, the client identity and the locale source.
    #[cfg(all(feature = "testkit", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn host_parts(&self) -> crate::lane::HostParts {
        crate::lane::HostParts {
            credentials: (!self.anonymous).then(|| Arc::clone(&self.credentials)),
            sink: self.tracer.sink(),
            unauthenticated: self.unauthenticated.clone(),
            relayed: self.relayed.clone(),
            cookie_jar: self.jar.clone(),
            client_identity: self.presentation.clone(),
            locale: self.locale.clone(),
        }
    }

    /// Reports the env's spans to `tracer`.
    #[must_use]
    pub fn with_tracer(mut self, tracer: Tracer) -> Self {
        self.tracer = tracer;
        self
    }

    /// Asks for answers in the locale `source` names, sent as
    /// `accept-language` in its canonical form. `source` is read once per
    /// call, before the first send, and every retry and page of that call
    /// keeps the answer; a list reads it when its first page is requested.
    /// `None`, or text that is not a language tag, sends no header.
    #[must_use]
    pub fn with_locale(
        mut self,
        source: impl Fn() -> Option<String> + MaybeSend + MaybeSync + 'static,
    ) -> Self {
        self.locale = Some(Arc::new(move |()| source()));
        self
    }

    /// Lets a list replay pages from `cache` once the server confirms their
    /// revision. The cache holds one slot per caller identity, so envs of
    /// different callers may share it; a call that finds its identity changed
    /// or is refused as unauthenticated drops its own caller's slot. A list
    /// caches only on an env bound to a server with [`CallEnv::at`]. A bound
    /// env that holds a cookie jar, a client identity or a server trust uses
    /// its own empty cache in place of `cache`: two sessions, two
    /// certificates or two servers may answer to one credential identity.
    /// When the
    /// session behind the credential ends, the env drops the slots it filled:
    /// a credential read that fails (rejects, or answers no credential) drops
    /// every one, and a read of another caller drops the earlier caller's.
    #[must_use]
    pub fn with_revision_cache(self, cache: RevisionCache) -> Self {
        if self.origin.is_some() && self.is_own_client() {
            self.holding(RevisionCache::default())
        } else {
            self.holding(cache)
        }
    }

    /// Whether the env calls as a session or a certificate of its own, or
    /// under a trust of its own.
    fn is_own_client(&self) -> bool {
        #[cfg(exchange)]
        if self.jar.is_some() {
            return true;
        }
        self.states_trust()
    }

    /// Whether the env states what its server is verified against, in place
    /// of the roots of its host: a `serverTrust` a TypeScript session states
    /// under Node, or a client identity with its anchor.
    #[must_use]
    pub fn states_trust(&self) -> bool {
        #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
        if self.server_trust.is_some() {
            return true;
        }
        #[cfg(exchange)]
        {
            self.presentation.is_some()
        }
        #[cfg(not(exchange))]
        {
            false
        }
    }

    /// The server trust every send is held to, when the env states one.
    ///
    /// # Errors
    /// Why a stated trust is unusable; `invalid_argument` for one stated
    /// beside a client identity or a cookie jar.
    #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
    pub(crate) fn lone_server_trust(&self) -> Result<Option<Arc<ServerTrust>>, ConnectError> {
        let Some(trust) = &self.server_trust else {
            return Ok(None);
        };
        if self.presentation.is_some() || self.jar.is_some() || self.jar_cell.is_some() {
            return Err(ConnectError::invalid_argument(
                "a server trust calls with no certificate and no cookie: it is stated without a client identity and without a cookie jar",
            ));
        }
        trust.clone().map(Some)
    }

    /// The env filling and replaying `cache`, as a session of its own over it.
    fn holding(mut self, cache: RevisionCache) -> Self {
        let inner = self
            .session
            .take()
            .map_or_else(|| Arc::clone(&self.credentials), Session::into_inner);
        let session = Session::over(inner, cache.clone());
        // Signals already joined release what the new session fills too.
        #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
        if let Some(signals) = &self.signals {
            let held = session.clone();
            signals.holds(Arc::new(move || held.drop_filled(None)));
        }
        self.credentials = Arc::new(session.clone());
        self.session = Some(session);
        self.cache = Some(cache);
        self
    }

    /// The env with an empty cache in place of the one it holds, if any.
    fn with_empty_cache(self) -> Self {
        if self.cache.is_some() {
            self.holding(RevisionCache::default())
        } else {
            self
        }
    }

    /// The env once its cookie jar or client identity was set, which changes
    /// who its calls are made as: the retry budget is full, no origin is
    /// paused, and one already bound to a server replays nothing it held
    /// before.
    #[cfg(exchange)]
    fn client_changed(mut self) -> Self {
        self.retry = self.retry.renewed();
        if self.origin.is_some() {
            self.with_empty_cache()
        } else {
            self
        }
    }

    /// The client identity a send presents, once the server the env is bound
    /// to admits it and the cookie jar: either may have been set after
    /// [`CallEnv::at`].
    ///
    /// # Errors
    /// Why the client identity is unusable, or as [`CookieJar::admit`] and
    /// [`ClientPresentation::admit`] refuse the server.
    #[cfg(exchange)]
    pub(crate) fn admitted(&self) -> Result<Option<ClientPresentation>, ConnectError> {
        peers::anchored(self.peers.as_deref(), self.presentation.is_some())?;
        let presentation = self.presentation.clone().transpose()?;
        if let Some(origin) = &self.origin {
            let uri: http::Uri = origin
                .parse()
                .map_err(|_| ConnectError::invalid_argument("base_url is not a URI"))?;
            if let Some(jar) = &self.jar {
                jar.admit(&uri)?;
            }
            if let Some(presentation) = &presentation {
                presentation.admit(&uri)?;
            }
        }
        Ok(presentation)
    }

    /// What a browser build refuses before anything is sent: a host that
    /// stated a `clientIdentity` or a `cookieJar`, and declared peers, which
    /// it cannot verify.
    ///
    /// # Errors
    /// `failed_precondition`, or why the declared peer set is unusable.
    #[cfg(not(exchange))]
    pub(crate) fn admitted(&self) -> Result<(), ConnectError> {
        if let Some(refusal) = &self.refused_host {
            return Err(refusal.clone());
        }
        peers::anchored(self.peers.as_deref(), false)
    }

    /// The same env presenting the same client identity to a server the closed
    /// CA set `trust_pem` vouches for, in place of the anchor it held; no
    /// other root is trusted. `policy` admits the server in place of a name of
    /// the URL host, as [`ClientPresentation::policed`] states; a
    /// [`PeerPin`](api_bones_transport::PeerPin) is the policy of an exact set
    /// of SPIFFE IDs. What was expected before is dropped; a set the
    /// credential declares is required as well. The cookie jar, tracer, stores
    /// and revision cache are kept.
    ///
    /// # Errors
    /// `failed_precondition` `NO_CLIENT_IDENTITY` for an env without a client
    /// identity; why the identity the host stated is unusable;
    /// `invalid_argument` on a browser host, which owns its trust, and for a
    /// `trust_pem` that is not a usable anchor.
    #[cfg(exchange)]
    pub fn trusting(&self, trust_pem: &str, policy: Arc<dyn PeerPolicy>) -> Result<Self, Error> {
        let held = self
            .presentation
            .as_ref()
            .ok_or_else(Error::no_client_identity)?
            .as_ref()
            .map_err(Clone::clone)?;
        // A host that cannot present an identity cannot choose a trust either.
        held.admit(&http::Uri::from_static("https://anchored.invalid"))?;
        let anchor = ServerAnchor::from_pem(trust_pem.as_bytes())
            .map_err(|_| Error::invalid_argument("trust_pem is not a closed set of live CAs"))?;
        let identity = held
            .identity()
            .clone()
            .expecting_peers(&[])
            .map_err(api_bones_transport::ClientIdentityError::into_error)?;
        let mut env = self.clone();
        let presentation = Ok(ClientPresentation::new(&anchor, &identity).policed(policy));
        env.presentation = Some(Ok(peers::pin(self.peers.as_deref(), presentation)?));
        // Another trust is another caller: no read in flight is shared with it.
        env.reads = share::ReadFlights::default();
        Ok(env)
    }

    /// The client configuration of the server at `base_url`, and this env
    /// bound to that server: the revision cache is scoped to the server, so
    /// two deployments sharing identities and revisions never replay each
    /// other's pages.
    ///
    /// On a native target a host of the fleet over a scheme other than `https`
    /// is refused here (`INSECURE_IN_FLEET`). Over `https` the transport of a
    /// send decides: [`HttpTransport`]
    /// refuses it `WORKLOAD_IDENTITY_UNAVAILABLE` unless the env presents a
    /// client identity or the transport has a client certificate, and a send
    /// through any other transport is refused it by [`Attempt::transport`].
    ///
    /// The config names the caller in `x-client-sdk` among its default
    /// headers. A product that names itself instead inserts its value over
    /// that one, or sends it as a header of the call.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI, or is not one the env's
    /// cookie jar admits ([`CookieJar::admit`]); on a native target,
    /// `INSECURE_IN_FLEET` for a host of the fleet. An env of a host that
    /// states a client identity is refused as [`ClientPresentation::admit`]
    /// refuses, or with why the identity is unusable; the identity replaces the
    /// workload identity.
    pub fn at(&self, base_url: &str) -> Result<(ClientConfig, Self), Error> {
        let uri: http::Uri = base_url
            .parse()
            .map_err(|_| Error::invalid_argument("base_url is not a URI"))?;
        #[cfg(exchange)]
        {
            if let Some(jar) = &self.jar {
                jar.admit(&uri)?;
            }
            peers::anchored(self.peers.as_deref(), self.presentation.is_some())?;
            if let Some(presentation) = &self.presentation {
                presentation.as_ref().map_err(Clone::clone)?.admit(&uri)?;
            }
        }
        #[cfg(not(exchange))]
        self.admitted()?;
        #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
        if let Some(trust) = self.lone_server_trust()? {
            trust.admit(&uri)?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(host) = uri
            .host()
            .filter(|_| self.presentation.is_none() && uri.scheme_str() != Some("https"))
        {
            api_bones_transport::identity::refuse_without_identity(
                uri.scheme_str().unwrap_or_default(),
                host,
            )?;
        }
        let mut env = self.clone();
        env.origin = Some(Arc::from(uri.to_string()));
        env.service_origin = store::service_origin(&uri).map(Arc::from);
        #[cfg(all(exchange, any(test, all(feature = "wasm", target_arch = "wasm32"))))]
        {
            if let Some(cell) = &env.jar_cell {
                env.jar = Some(jar::hosted_jar(&uri, Arc::clone(cell))?);
            }
        }
        // A session or a certificate of its own caches apart.
        if env.is_own_client() {
            env = env.with_empty_cache();
        }
        #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
        {
            env.join_signals(&uri);
        }
        Ok((env.client.on(ClientConfig::new(uri)), env))
    }

    /// The same env whose calls are made as the browser session whose bytes
    /// `cell` holds, once [`CallEnv::at`] names its page origin.
    #[cfg(all(exchange, any(test, all(feature = "wasm", target_arch = "wasm32"))))]
    pub(crate) fn with_jar_cell(mut self, cell: Arc<dyn jar::JarCell>) -> Self {
        self.jar_cell = Some(cell);
        self.reads = share::ReadFlights::default();
        self
    }

    /// The same env whose every send presents `presentation`, to a server its
    /// anchor vouches for, once [`CallEnv::at`] admits that server. An env
    /// already bound to a server takes an empty revision cache of its own, and
    /// as for [`with_credentials`](Self::with_credentials) the retry budget is
    /// full and no origin is paused. A
    /// browser presents its own certificates, so [`CallEnv::at`] and every
    /// send refuse such an env there.
    #[must_use]
    #[cfg(exchange)]
    pub fn presenting(mut self, presentation: ClientPresentation) -> Self {
        self.presentation = Some(peers::pin(self.peers.as_deref(), Ok(presentation)));
        #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
        {
            self.restated = None;
        }
        self.reads = share::ReadFlights::default();
        self.client_changed()
    }

    /// A transport presenting the env's client identity to the one server
    /// whose leaf presents the SPIFFE ID `server_id` and chains to `anchor`.
    /// The anchor and peers the identity was stated with are not used. Natively
    /// the identity is the one the env holds now, and rotation is a new
    /// transport. Under Node the host's `clientIdentity` is read again for
    /// every request, so each new connection presents the current one.
    ///
    /// # Errors
    /// `WORKLOAD_IDENTITY_UNAVAILABLE` for an env without a client identity and
    /// on a browser host; why a stated identity is unusable;
    /// `invalid_argument` for a `server_id` that is no SPIFFE ID or is not one
    /// of the peers the credential declares.
    #[cfg(exchange)]
    pub fn presenting_transport(
        &self,
        anchor: &ServerAnchor,
        server_id: &str,
    ) -> Result<HttpTransport, ConnectError> {
        peers::admits(self.peers.as_deref(), server_id)?;
        let held = self.presentation.clone();
        #[cfg(all(feature = "wasm", target_arch = "wasm32"))]
        let restated = self.restated.clone();
        let server_id = server_id.to_owned();
        let read = move || -> Result<ClientIdentity, ConnectError> {
            #[cfg(all(feature = "wasm", target_arch = "wasm32"))]
            let stated = match &restated {
                Some(restated) => restated(()),
                None => held.clone(),
            };
            #[cfg(not(all(feature = "wasm", target_arch = "wasm32")))]
            let stated = held.clone();
            let presentation = stated.ok_or_else(|| {
                Refusal::WorkloadIdentityUnavailable
                    .into_error("the env holds no client identity to present")
            })??;
            presentation
                .identity()
                .clone()
                .expecting_peers(&[server_id.as_str()])
                .map_err(api_bones_transport::ClientIdentityError::into_error)
        };
        let identity = read()?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            Ok(HttpTransport::presenting(anchor, &identity))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = identity;
            HttpTransport::presenting_each(anchor, read)
        }
    }

    /// The same env whose calls are made as `source` says. The client identity
    /// with its anchor and peer policy, the declared peers, the cookie jar,
    /// tracer, stores and retry observer are kept. A revision cache is replaced
    /// by an empty one, the retry budget is full and no origin is paused, and no
    /// refresh in flight is shared with the env this was cloned from. A `source` declaring a peer set other than the env's answers no
    /// credential (`PEER_SET_CHANGED`); one declaring none is held to the
    /// env's.
    #[must_use]
    pub fn with_credentials(mut self, source: impl CredentialSource) -> Self {
        self.credentials = Arc::new(peers::Pinned::under(source, self.peers.clone()));
        // A session still held would wrap the replaced source again.
        self.session = None;
        self.flights = RefreshFlights::default();
        self.reads = share::ReadFlights::default();
        self.retry = self.retry.renewed();
        #[cfg(all(feature = "testkit", not(target_arch = "wasm32")))]
        {
            self.anonymous = false;
        }
        // Unlike `client_changed`, an env not yet bound also lets go of its
        // cache: it is no longer read through a session.
        self.with_empty_cache()
    }

    /// [`presenting`](Self::presenting) what a host language states of its own
    /// client identity, which may be why it is unusable: such an env sends
    /// nothing.
    #[cfg(all(exchange, any(test, all(feature = "wasm", target_arch = "wasm32"))))]
    pub(crate) fn stating_presentation(
        mut self,
        presentation: Result<ClientPresentation, ConnectError>,
    ) -> Self {
        self.presentation = Some(peers::pin(self.peers.as_deref(), presentation));
        self.reads = share::ReadFlights::default();
        self.client_changed()
    }

    /// The same env that learns of, and tells, the end of its session through
    /// `host` once [`CallEnv::at`] binds it to an origin.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    pub(crate) fn with_signals(mut self, host: Arc<dyn SignalHost>) -> Self {
        self.signal_host = Some(host);
        self
    }

    /// Joins the signals of the origin the env is now bound to, handing over
    /// what the env drops when the session ends: the pages it holds for it.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    fn join_signals(&mut self, base: &http::Uri) {
        self.credentialed = !self.states_trust() && api_bones_transport::takes_session_path(base);
        self.signals = match (&self.signal_host, &self.service_origin) {
            (Some(host), Some(origin)) => {
                let session = self.session.clone();
                let release: Notify = Arc::new(move || {
                    if let Some(session) = &session {
                        session.drop_filled(None);
                    }
                });
                Some(host.join(base, origin, release))
            }
            _ => None,
        };
    }

    /// The scheme, host and port of the server the env is bound to, spelled as
    /// a page spells its origin (lowercase, no default port); `None` before
    /// [`CallEnv::at`].
    #[must_use]
    pub fn service_origin(&self) -> Option<String> {
        self.service_origin.as_deref().map(str::to_owned)
    }

    /// The same env whose calls are made as the browser session `jar` holds,
    /// when the host has one: every send of every call carries it. A browser
    /// keeps its own cookies, so on a browser host such a call is refused with
    /// `failed_precondition`. An env already bound to a server takes an empty
    /// revision cache of its own, whether a jar is set or removed; the retry
    /// budget is full and no origin is paused either way. Every
    /// send of a jar that does not admit that server ([`CookieJar::admit`]) is
    /// refused with `invalid_argument`. An explicit jar choice, `Some` or
    /// `None`, replaces the host's jar cell too, so [`CallEnv::at`] never
    /// re-attaches the host's session over it.
    #[must_use]
    #[cfg(exchange)]
    pub fn with_cookie_jar(mut self, jar: Option<CookieJar>) -> Self {
        #[cfg(all(exchange, any(test, all(feature = "wasm", target_arch = "wasm32"))))]
        {
            self.jar_cell = None;
        }
        self.jar = jar;
        self.reads = share::ReadFlights::default();
        self.client_changed()
    }

    /// Tells `observer` of each retried attempt of every call of this env and
    /// of the envs cloned from it afterwards. An observer that panics is
    /// ignored.
    #[must_use]
    pub fn with_retry_observer(
        mut self,
        observer: impl Fn(&RetryEvent) + Send + Sync + 'static,
    ) -> Self {
        self.retry = self.retry.observed_by(observer);
        self
    }

    /// Registers a JavaScript function as the retry observer. It is called with
    /// one object: `method`, `attempt`, `code`, `message` and `delayMs`. What
    /// it throws is ignored.
    #[cfg(all(feature = "wasm", target_arch = "wasm32"))]
    #[must_use]
    pub fn with_js_retry_observer(self, callback: js_sys::Function) -> Self {
        self.with_retry_observer(observer::observer(callback))
    }

    /// The same env for a client of the Layer 2 surface `surface` (the
    /// `<surface>` of a store key).
    #[must_use]
    pub fn with_surface(mut self, surface: &str) -> Self {
        self.surface = Some(Arc::from(surface));
        self
    }

    /// The same env whose `scope` store is `store`, the host's raw key/value
    /// store.
    #[must_use]
    pub fn with_store(mut self, scope: StoreScope, store: Arc<dyn HostStore>) -> Self {
        self.stores = self.stores.with(scope, store);
        self
    }

    /// The host's key/value store of `scope`, partitioned by the service origin
    /// of this client and its Layer 2 surface. An export that needs one asks
    /// for it before it sends anything.
    ///
    /// # Errors
    /// `HOST_CAPABILITY_UNAVAILABLE` when the host supplies no store of that
    /// scope, or the env is not yet bound to a server with [`CallEnv::at`] or
    /// to a surface with [`CallEnv::with_surface`].
    pub fn store(&self, scope: StoreScope) -> Result<Store, Error> {
        match (&self.service_origin, &self.surface, self.stores.of(scope)) {
            (Some(origin), Some(surface), Some(backend)) => {
                Ok(Store::new(backend, origin, surface))
            }
            _ => Err(store::unavailable()),
        }
    }

    /// The same env whose host moves its page with `navigate`, which answers
    /// `false` when it did not take the address.
    #[must_use]
    pub fn with_navigator(
        mut self,
        navigate: impl Fn(&str) -> bool + MaybeSend + MaybeSync + 'static,
    ) -> Self {
        self.navigator = Some(Arc::new(move |href: String| navigate(&href)));
        self
    }

    /// Takes the host's page to `href`: an `http`, `https` or relative
    /// address. The host is handed `href` as it is.
    ///
    /// # Errors
    /// `invalid_argument` when a browser would read `href` as any other
    /// scheme, such as `javascript:` or `data:`, or cannot read it; the host
    /// is not asked. `HOST_CAPABILITY_UNAVAILABLE` when the host has no page
    /// to move, or it did not take the address.
    pub fn navigate(&self, href: &str) -> Result<(), Error> {
        if !is_web_address(href) {
            return Err(Error::invalid_argument(
                "navigate takes an http, https or relative address",
            ));
        }
        match &self.navigator {
            Some(navigate) if navigate(href.to_owned()) => Ok(()),
            _ => Err(Error::host_capability_unavailable("navigator")),
        }
    }

    /// Calls `notify` whenever a server refuses a call as unauthenticated.
    #[must_use]
    pub fn on_unauthenticated(mut self, notify: Notify) -> Self {
        self.unauthenticated = Some(notify);
        self
    }

    /// Starts a call of `service`'s `method` (for example
    /// `"acme.v1.Widgets"` and `"GetWidget"`).
    ///
    /// The caller's trace context is read now, from [`CallCtx::current`], and
    /// the call's deadline is fixed now: the budget starts counting here for
    /// a unary call and a stream. A list starts one budget per page, and a
    /// batch starts its budget at the first read of its handle.
    #[must_use]
    pub fn call(&self, service: &'static str, method: &'static str) -> Call {
        Call {
            env: self.clone(),
            route: Route { service, method },
            ctx: CallCtx::current(),
            deadline: Some(api_bones_rt::Instant::now() + CALL_BUDGET),
            whole: false,
            abort: abort::offered(),
        }
    }
}

/// One open of a server stream.
#[derive(Clone)]
struct Opening {
    env: CallEnv,
    route: Route,
    ctx: CallCtx,
    deadline: Option<api_bones_rt::Instant>,
    whole: bool,
    idempotency: Idempotency,
    record: bool,
    abort: Option<AbortFlag>,
    walk: Arc<WalkGuard>,
}

impl Opening {
    /// The stream `open` answers, replayed once on a refused credential, and
    /// the record of the send that produced it.
    async fn open<Item, S, F, Fut>(
        self,
        open: F,
    ) -> Result<
        (
            api_bones_rt::BoxStream<'static, Result<Item, Error>>,
            Arc<LatestAttempt>,
        ),
        ConnectError,
    >
    where
        Item: MaybeSend + 'static,
        S: FutureStream<Item = Result<Item, ConnectError>> + MaybeSend + 'static,
        F: FnMut(Attempt) -> Fut + MaybeSend + 'static,
        Fut: Future<Output = Result<S, ConnectError>> + MaybeSend + 'static,
    {
        let mut reopen = Reopen {
            env: self.env,
            route: self.route,
            ctx: self.ctx,
            deadline: self.deadline,
            whole: self.whole,
            retries: retries_for(self.idempotency),
            idempotency: self.idempotency,
            record: self.record,
            abort: self.abort,
            walk: self.walk,
            open,
            carried: Mutex::default(),
            spent: AtomicBool::new(false),
            latest: Arc::default(),
        };
        let items = reopen.open(None).await?;
        let latest = Arc::clone(&reopen.latest);
        Ok((reopen.frames(items), latest))
    }
}

/// The context the sends of `walk` open under: the walk span's trace fields and
/// the `baggage` the caller's context held when the call started.
fn child_ctx(walk: &ActiveSpan, caller: &CallCtx) -> CallCtx {
    CallCtx {
        baggage: caller.baggage.clone(),
        ..walk.ctx()
    }
}

/// One call, started by [`CallEnv::call`] and finished by exactly one of
/// `unary`, `stream`, `batch` or `list`.
pub struct Call {
    env: CallEnv,
    route: Route,
    ctx: CallCtx,
    /// `None` is unlimited: a raw call with no timeout.
    deadline: Option<api_bones_rt::Instant>,
    /// The deadline bounds the whole call, a stream included, and is stated to
    /// the server: a raw call's timeout.
    whole: bool,
    abort: Option<AbortFlag>,
}

impl Call {
    /// The caller's `timeout` in place of the call budget.
    fn bounded_by(mut self, timeout: Option<Duration>) -> Self {
        self.deadline = timeout.and_then(|left| api_bones_rt::Instant::now().checked_add(left));
        self.whole = true;
        self
    }

    /// Abandons the call when `abort` fires. It replaces the abort the export
    /// making the call offered.
    #[must_use]
    pub fn with_abort(mut self, abort: AbortFlag) -> Self {
        self.abort = Some(abort);
        self
    }

    /// Marks the call as one nobody waits for, such as a watch kept for the
    /// life of the process: every send carries
    /// [`Background`](api_bones_transport::Background), so under Node its
    /// connection does not keep the process alive. No effect on any other
    /// host. The call's budget and retry timers are unchanged.
    #[must_use]
    pub fn in_background(mut self) -> Self {
        self.env.background = true;
        self
    }

    /// One request, one response, inside the whole-call budget.
    ///
    /// # Errors
    /// The server's failure, or a refusal of the core: `CALL_BUDGET_ELAPSED`,
    /// `IDENTITY_CHANGED` or `CANCELED`.
    pub async fn unary<T, F, Fut>(self, idempotency: Idempotency, send: F) -> Result<T, Error>
    where
        F: FnMut(Attempt) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        self.unary_as(idempotency, None, send).await
    }

    /// As [`Call::unary`], for a read that concurrent identical calls share:
    /// a call whose `idempotency` is `NoSideEffects`, whose method the
    /// generated `descriptor` declares a unary read, and whose caller can be
    /// named, joins the calls of the same method, `request`, caller headers
    /// and identity that are in flight, and every one of them is answered by a
    /// single request. Any other call is made as [`Call::unary`] makes it.
    ///
    /// `send` makes the one RPC with the [`Attempt`] it is given, as for
    /// [`Call::unary`]; it runs for the first caller only, and its answer is
    /// cloned to each caller. The shared request runs under the first caller's
    /// budget and trace context, and its first send carries the credential
    /// the caller read in its own task and checked against the identity the
    /// call started as, before any send; a caller that fails that check is
    /// refused as [`Call::unary`] refuses it and shares with no one. The
    /// identity is checked again for each caller before its answer is
    /// delivered. A caller that is cancelled
    /// while it waits is told `CANCELED` without the facts of the send it
    /// abandoned, which belong to the request the others still wait for.
    ///
    /// # Errors
    /// As [`Call::unary`].
    pub async fn unary_shared<Req, T, F, Fut>(
        self,
        idempotency: Idempotency,
        descriptor: &'static [u8],
        request: &Req,
        send: F,
    ) -> Result<T, Error>
    where
        Req: buffa::Message,
        T: Clone + MaybeSend + 'static,
        F: FnMut(Attempt) -> Fut + MaybeSend + 'static,
        Fut: Future<Output = Result<T, ConnectError>> + MaybeSend + 'static,
    {
        if idempotency != Idempotency::NoSideEffects
            || !share::declared_read(descriptor, self.route.service, self.route.method)
        {
            return self.unary(idempotency, send).await;
        }
        let source: &dyn CredentialSource = &*self.env.credentials;
        // The first read of the credential, in the caller's task, is the
        // identity the call starts as. The read that names the caller and is
        // carried by the flight's first send is the one that follows it and
        // is checked against that identity, as the check before each send of
        // [`Call::unary`]; a caller that fails it, or whose first read
        // failed, shares with no one and is refused by `unary_as`.
        let (walk, caller) = run::guarded(self.deadline, self.abort.as_ref(), async {
            let (walk, started) = identity::start_as(source).await;
            let checked = match started {
                Some(_) => match walk.get(source, false).await {
                    Ok(guard) => guard.verify(source).await.ok(),
                    Err(_) => None,
                },
                None => None,
            };
            Ok((walk, share::Caller::of(&self.env, checked)))
        })
        .await
        .map_err(Error::from)?;
        let Some(caller) = caller else {
            // A caller that cannot be named, or whose server is unknown,
            // shares with no one.
            return self.unary_as(idempotency, Some(&walk), send).await;
        };
        let request = buffa::Message::encode_to_vec(request);
        // Boxed: the shared read's future is large, and every awaiter of the
        // call would otherwise carry it inline.
        Box::pin(self.read_shared(idempotency, request, caller, walk, send)).await
    }

    /// The call as [`Call::unary`] makes it, as the identity `walk` holds, or
    /// as the one it captures itself when `walk` is `None`.
    async fn unary_as<T, F, Fut>(
        self,
        idempotency: Idempotency,
        walk: Option<&WalkGuard>,
        send: F,
    ) -> Result<T, Error>
    where
        F: FnMut(Attempt) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let latest = LatestAttempt::default();
        Plan {
            env: &self.env,
            route: self.route,
            parent: &self.ctx,
            deadline: self.deadline,
            retries: retries_for(idempotency),
            idempotency,
            batch: false,
            expects: Expects::Response,
            whole: self.whole,
            record: true,
            abort: self.abort.as_ref(),
            walk,
            latest: &latest,
        }
        .run(send)
        .await
        .map_err(Error::from)
    }

    /// A server stream. The budget bounds the call only until the response
    /// head arrives; the items that follow are bound by nothing but the
    /// stream's own lifetime and an abort. The open states no timeout to the
    /// server, which would apply it to the whole stream. The identity, unlike
    /// the budget, is checked on every item.
    ///
    /// # Errors
    /// As [`Call::unary`], for the open; the stream's own failures arrive
    /// through the handle. A refusal before the stream's first item is the
    /// open's and is renewed and replayed once; after an item it tells the
    /// host and drops the caller's revision cache slot, and is not replayed.
    pub async fn stream<Item, S, F, Fut>(
        self,
        idempotency: Idempotency,
        open: F,
    ) -> Result<Stream<Item>, Error>
    where
        Item: MaybeSend + 'static,
        S: FutureStream<Item = Result<Item, ConnectError>> + MaybeSend + 'static,
        F: FnMut(Attempt) -> Fut + MaybeSend + 'static,
        Fut: Future<Output = Result<S, ConnectError>> + MaybeSend + 'static,
    {
        let walk = self.walk_span()?;
        // The open captures the identity; every item is checked against it.
        let guard = Arc::new(WalkGuard::default());
        let opening = self.opening(&walk, &guard, idempotency);
        match opening.open(open).await {
            Ok((items, latest)) => {
                let items = identity::checked(items, self.env.clone(), guard);
                Ok(self.streamed(items, walk, latest))
            }
            Err(error) => {
                let error = Error::from(error);
                walk.fail(&error);
                Err(error)
            }
        }
    }

    /// What an open of a server stream of this call is made from.
    fn opening(
        &self,
        walk: &ActiveSpan,
        guard: &Arc<WalkGuard>,
        idempotency: Idempotency,
    ) -> Opening {
        Opening {
            env: self.env.clone(),
            route: self.route,
            ctx: child_ctx(walk, &self.ctx),
            deadline: self.deadline,
            whole: self.whole,
            idempotency,
            record: walk.recorded_traceparent().is_some(),
            abort: self.abort.clone(),
            walk: Arc::clone(guard),
        }
    }

    /// The handle over a server stream's `items`, ended at the deadline when
    /// that bounds the whole call.
    fn streamed<Item: MaybeSend + 'static>(
        &self,
        items: api_bones_rt::BoxStream<'static, Result<Item, Error>>,
        walk: ActiveSpan,
        latest: Arc<LatestAttempt>,
    ) -> Stream<Item> {
        let items = match self.deadline.filter(|_| self.whole) {
            Some(deadline) => ending_at(deadline, items),
            None => items,
        };
        self.handle(items, walk, latest)
    }

    /// A batch: the whole call, retries included, runs inside one budget and
    /// is delivered as one chunk of per-item results in request order.
    ///
    /// The budget starts at the first `next()` on the handle, when the work
    /// starts, so a handle left unread spends none of it. A changed identity refuses the chunk with
    /// `BATCH_IDENTITY_CHANGED`.
    #[must_use]
    pub fn batch<T, F, Fut>(self, idempotency: Idempotency, run: F) -> Batch<T>
    where
        T: MaybeSend + 'static,
        F: FnMut(Attempt) -> Fut + MaybeSend + 'static,
        Fut: Future<Output = Result<Vec<Result<T, ConnectError>>, ConnectError>>
            + MaybeSend
            + 'static,
    {
        let walk = match self.walk_span() {
            Ok(walk) => walk,
            Err(refusal) => return Handle::refused(refusal),
        };
        let ctx = child_ctx(&walk, &self.ctx);
        let record = walk.recorded_traceparent().is_some();
        let Self {
            env, route, abort, ..
        } = self;
        let retries = retries_for(idempotency);
        let latest = Arc::new(LatestAttempt::default());
        let sends = Arc::clone(&latest);
        let chunk = async move {
            let deadline = Some(api_bones_rt::Instant::now() + CALL_BUDGET);
            Plan {
                env: &env,
                route,
                parent: &ctx,
                deadline,
                retries,
                idempotency,
                batch: true,
                expects: Expects::Response,
                whole: false,
                record,
                abort: abort.as_ref(),
                walk: None,
                latest: &sends,
            }
            .run(run)
            .await
            .map(|results| {
                results
                    .into_iter()
                    .map(|result| result.map_err(Error::from))
                    .collect::<Vec<_>>()
            })
            .map_err(Error::from)
        };
        Handle::new(Box::pin(stream::once(chunk)), walk).recording(latest)
    }

    /// A list: one page per `next()`. Each page
    /// fetch owns a whole budget of its own, so a long walk is never cut off
    /// as a whole, and each is a `client` span under the walk's `internal` one.
    ///
    /// The whole walk runs as one identity, the one its first page started
    /// as: a later page that finds another identity is refused with
    /// `IDENTITY_CHANGED`, which ends the walk. A page fetched ahead is checked
    /// against that identity again when it is about to be delivered, so it is
    /// never delivered to a caller who switched after it was fetched.
    ///
    /// The pages fetched ahead are the caller's choice when [`CallCtx::prefetch`]
    /// names one, else `options.prefetch`.
    ///
    /// An env that carries a revision cache makes the walk revalidate: the
    /// first page asks the server to confirm the cached revision, and a
    /// confirmation replays the cached pages (`from_cache`). The cache is
    /// scoped to the server, the locale, the route, the request without its
    /// page, and the identity.
    #[must_use]
    pub fn list<Req, Resp>(
        self,
        idempotency: Idempotency,
        request: Req,
        send: PageSend<Req, Resp>,
        options: PageOptions,
    ) -> ListCall<Resp::Item>
    where
        Req: PagedRequest + CanonicalPagedRequest,
        Resp: PagedResponse,
        Resp::Item: MaybeSend + MaybeSync + 'static,
    {
        // One identity for the whole walk, captured when its first page is
        // requested.
        let identity = Arc::new(WalkGuard::default());
        self.list_from(idempotency, request, send, options, identity, |call| call)
    }

    /// [`Call::list`] walking as `identity`, its page call adjusted by `prepare`.
    fn list_from<Req, Resp, S>(
        self,
        idempotency: Idempotency,
        request: Req,
        send: PageSend<Req, Resp>,
        options: PageOptions,
        identity: Arc<WalkGuard>,
        prepare: S,
    ) -> ListCall<Resp::Item>
    where
        Req: PagedRequest + CanonicalPagedRequest,
        Resp: PagedResponse,
        Resp::Item: MaybeSend + MaybeSync + 'static,
        S: FnOnce(PageCall<Req, Resp>) -> PageCall<Req, Resp> + MaybeSend + 'static,
    {
        let walk = match self.walk_span() {
            Ok(walk) => walk,
            Err(refusal) => return Handle::refused(refusal),
        };
        let record = walk.recorded_traceparent().is_some();
        let ctx = child_ctx(&walk, &self.ctx);
        let options = with_chosen_prefetch(options, self.ctx.prefetch);
        let Self {
            env, route, abort, ..
        } = self;
        let checks = (env.clone(), Arc::clone(&identity), abort.clone());
        let cache_identity = identity::cache_identity_of(Arc::clone(&identity));
        let cache = env.cache.clone();
        // One record for the walk: its pages are fetched one after another.
        let latest = Arc::new(LatestAttempt::default());
        let sends = Arc::clone(&latest);
        let credentials = Arc::clone(&env.credentials);
        let fetch = Arc::new(
            move |request: Req,
                  list: Option<ListMetadata>|
                  -> BoxFuture<'static, Result<ListResponse<Resp>, ConnectError>> {
                let env = env.clone();
                let ctx = ctx.clone();
                let abort = abort.clone();
                let identity = Arc::clone(&identity);
                let send = Arc::clone(&send);
                let sends = Arc::clone(&sends);
                Box::pin(async move {
                    // Each page starts its own budget.
                    Plan {
                        env: &env,
                        route,
                        parent: &ctx,
                        deadline: Some(api_bones_rt::Instant::now() + CALL_BUDGET),
                        retries: retries_for(idempotency),
                        idempotency,
                        batch: false,
                        expects: Expects::Response,
                        whole: false,
                        record,
                        abort: abort.as_ref(),
                        walk: Some(identity.as_ref()),
                        latest: &sends,
                    }
                    // The attempt closure owns the request: borrowing it across
                    // the await would need `Req: Sync`, which a request only
                    // promises to be `Send`.
                    .run(move |attempt| {
                        let attempt = match &list {
                            Some(list) => attempt.with_list(list),
                            None => attempt,
                        };
                        send((request.clone(), attempt))
                    })
                    .await
                })
            },
        );
        // The prefetch a caller sets on the handle is read when the first page
        // is requested.
        // Held to 0 or 1: the cell's top values mean "unset" and "first page".
        let ahead = Arc::new(AtomicU8::new(options.prefetch.min(1)));
        let (env, identity, abort) = checks;
        let (own_env, own_identity) = (env.clone(), Arc::clone(&identity));
        let start = handle::StartCell::default();
        let pages = handle::opened_late(
            Arc::clone(&ahead),
            Arc::clone(&start),
            move |reading, from| {
                // The walk's language is read here, as its first page is
                // requested, so what it caches is keyed by what it asks for.
                let language = own_identity.language(own_env.locale.as_ref());
                let key = cache_key(&own_env, route, language, &request);
                let call = match (cache, key) {
                    (Some(cache), Some(key)) => {
                        let revalidating: MetadataFetch<Req, Resp> =
                            Arc::new(move |request, list| fetch(request, Some(list)));
                        PageCall::generated(
                            route.method,
                            idempotency,
                            revalidating,
                            request,
                            cache,
                            cache_identity,
                            &key,
                        )
                        .refusals(Arc::new(move |error: &ConnectError| {
                            run::refused_credential(&*credentials, error)
                                || refusal::is_identity_changed(error)
                        }))
                    }
                    _ => PageCall::new(
                        route.method,
                        idempotency,
                        Arc::new(move |request| {
                            let page = fetch(request, None);
                            Box::pin(async move { page.await.map(|answer| answer.body) })
                        }),
                        request,
                    ),
                }
                .options(options)
                // Each page's `Plan` is the walk's one retry owner.
                .__retried_by_fetch();
                let pages = handle::read_pages(prepare(call), reading, from);
                Box::pin(stream::once(started(own_env, own_identity, abort, pages)).flatten())
            },
        );
        // A page fetched ahead was fetched as whoever the caller was then.
        Handle::new(identity::checked(pages, env, identity), walk)
            .reading_ahead(ahead, start)
            .recording(latest)
    }

    /// The `internal` span of everything the call does.
    ///
    /// # Errors
    /// The host has no secure random source to mint the span's ids from.
    fn walk_span(&self) -> Result<ActiveSpan, Error> {
        self.env
            .tracer
            .start(
                &self.route.name(),
                SpanKind::Internal,
                &self.ctx,
                self.route.attributes(),
            )
            .map_err(|_| Error::from(crate::error::no_random_source()))
    }

    /// A handle over `items`, cancelable by the call's abort.
    fn handle<Item: MaybeSend + 'static>(
        &self,
        items: api_bones_rt::BoxStream<'static, Result<Item, Error>>,
        walk: ActiveSpan,
        latest: Arc<LatestAttempt>,
    ) -> Stream<Item> {
        let items = match &self.abort {
            Some(abort) => abort::abortable(items, abort.clone(), Arc::clone(&latest)),
            None => items,
        };
        Handle::new(items, walk).recording(latest)
    }
}

/// `options` with the prefetch the caller chose, when it chose one, held to one
/// page.
fn with_chosen_prefetch(options: PageOptions, chosen: Option<u8>) -> PageOptions {
    PageOptions {
        prefetch: chosen.map_or(options.prefetch, |pages| pages.min(1)),
        ..options
    }
}

/// What a revision cache entry of a list is keyed on: the length-prefixed
/// origin, the length-prefixed locale (empty when none is asked for), the
/// route, then the request with its page cleared. The zero byte ends the route
/// name, so no request encoding can extend it into another route. An env bound
/// to no origin has no key: its lists are not cached.
fn cache_key<Req: PagedRequest + CanonicalPagedRequest>(
    env: &CallEnv,
    route: Route,
    language: Option<&str>,
    request: &Req,
) -> Option<Vec<u8>> {
    env.cache.as_ref()?;
    let origin = env.origin.as_deref()?;
    let mut bare = request.clone();
    bare.set_page("", None);
    let mut key = Vec::new();
    for part in [origin, language.unwrap_or_default()] {
        key.extend_from_slice(&(part.len() as u64).to_le_bytes());
        key.extend_from_slice(part.as_bytes());
    }
    key.extend_from_slice(route.name().as_bytes());
    key.push(0);
    key.extend_from_slice(&bare.encode());
    Some(key)
}

/// `pages` once the walk's identity is captured, inside one call budget and
/// abandonable by the abort; a credential that cannot be read is the walk's
/// one failure.
async fn started<Item: MaybeSend + MaybeSync + 'static>(
    env: CallEnv,
    identity: Arc<WalkGuard>,
    abort: Option<AbortFlag>,
    pages: api_bones_rt::BoxStream<'static, Result<Page<Item>, Error>>,
) -> api_bones_rt::BoxStream<'static, Result<Page<Item>, Error>> {
    let source: &dyn CredentialSource = &*env.credentials;
    let capture = run::guarded(
        Some(api_bones_rt::Instant::now() + CALL_BUDGET),
        abort.as_ref(),
        identity.get(source, false),
    );
    match capture.await {
        Ok(_) => pages,
        Err(error) => {
            env.refused(&error, Some(identity.as_ref()), true);
            Box::pin(stream::once(std::future::ready(Err(Error::from(error)))))
        }
    }
}

/// `items` cut off at `deadline`, checked before and while each frame is
/// awaited: an expiry ends the stream with `CALL_BUDGET_ELAPSED`.
fn ending_at<Item: MaybeSend + 'static>(
    deadline: api_bones_rt::Instant,
    items: api_bones_rt::BoxStream<'static, Result<Item, Error>>,
) -> api_bones_rt::BoxStream<'static, Result<Item, Error>> {
    Box::pin(stream::unfold(Some(items), move |state| async move {
        let mut items = state?;
        let elapsed = || Some((Err(Error::from(refusal::budget_elapsed())), None));
        if api_bones_rt::Instant::now() >= deadline {
            return elapsed();
        }
        let next = run::guarded(Some(deadline), None, async { Ok(items.next().await) }).await;
        match next {
            // A transport that gave up at the deadline reports the same expiry.
            Ok(Some(Err(_))) if api_bones_rt::Instant::now() >= deadline => elapsed(),
            Ok(next) => next.map(|item| (item, Some(items))),
            Err(error) => Some((Err(Error::from(error)), None)),
        }
    }))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn refused(url: &str) -> Error {
        CallEnv::anonymous().at(url).expect_err(url)
    }

    #[test]
    fn the_debug_of_an_env_names_its_server_and_surface_and_no_credential() {
        let env = CallEnv::anonymous().with_surface("sdk-call");
        let text = format!("{env:?}");
        assert!(text.starts_with("CallEnv {"), "{text}");
        assert!(text.contains("surface: Some(\"sdk-call\")"), "{text}");
        assert!(!text.contains("credentials"), "{text}");
        let (_, bound) = CallEnv::anonymous()
            .at("https://u:secret@example.com")
            .expect("bound");
        let text = format!("{bound:?}");
        assert!(!text.contains("secret"), "{text}");
        assert!(text.contains("service_origin"), "{text}");
    }

    #[test]
    fn a_host_of_the_fleet_is_refused_over_http_and_left_to_the_transport_over_https() {
        let insecure = refused("http://billing.prod.svc");
        assert_eq!(insecure.code, "INSECURE_IN_FLEET");
        assert_eq!(insecure.emitter, "bones");
        assert_eq!(insecure.platform, "PRECONDITION_FAILED");
        CallEnv::anonymous()
            .at("https://billing.prod.svc.cluster.local:8443")
            .expect("bound");
    }

    #[test]
    fn any_other_host_is_bound_and_a_non_uri_is_refused() {
        for url in [
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "https://api.example.com",
            "https://billing.prod.svc.evil.com",
        ] {
            assert!(CallEnv::anonymous().at(url).is_ok(), "{url}");
        }
        assert_eq!(refused("not a uri").platform, "VALIDATION_FAILED");
    }
}

/// Whether `href` leads to an `http` or `https` address, read by the URL
/// standard a browser follows: surrounding controls and spaces, tabs and
/// newlines inside the scheme, letter case and backslashes all count as the
/// browser counts them. A relative address takes the scheme of its page.
fn is_web_address(href: &str) -> bool {
    url::Url::parse("https://page.invalid/")
        .and_then(|page| page.join(href))
        .is_ok_and(|address| matches!(address.scheme(), "http" | "https"))
}

#[cfg(test)]
mod navigation_tests {
    use std::sync::{Arc, Mutex};

    use super::CallEnv;
    use crate::error::HOST_CAPABILITY_UNAVAILABLE;

    #[test]
    fn a_host_navigator_receives_the_address() {
        let (env, seen) = recording();
        env.navigate("/login").expect("taken");
        assert_eq!(*seen.lock().expect("seen"), ["/login"]);
    }

    #[test]
    fn navigation_without_a_navigator_or_refused_by_it_is_unavailable() {
        for env in [
            CallEnv::anonymous(),
            CallEnv::anonymous().with_navigator(|_| false),
        ] {
            let refused = env.navigate("/login").expect_err("refused");
            assert_eq!(refused.code, HOST_CAPABILITY_UNAVAILABLE);
        }
    }

    fn recording() -> (CallEnv, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        let env = CallEnv::anonymous().with_navigator(move |href| {
            record.lock().expect("record").push(href.to_owned());
            true
        });
        (env, seen)
    }

    #[test]
    fn an_address_of_another_scheme_never_reaches_the_host() {
        let (env, seen) = recording();
        for href in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            " javascript:alert(1)",
            "\u{0}\u{1}\u{1f} javascript:alert(1) \u{1f}",
            "\t\r\njavascript:alert(1)",
            "java\tscr\nipt:alert(1)",
            "javascript\r\n:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "DA\tTA:text/html,alert(1)",
            "vbscript:alert(1)",
            "file:///etc/alert",
            "blob:https://app.example.com/alert",
            "https://[alert",
        ] {
            let refused = env.navigate(href).expect_err(href);
            assert_eq!(refused.platform, "VALIDATION_FAILED", "{href:?}");
            assert!(!refused.message.contains("alert"), "{refused:?}");
        }
        assert!(seen.lock().expect("seen").is_empty());
    }

    #[test]
    fn a_web_or_relative_address_reaches_the_host_unchanged() {
        let (env, seen) = recording();
        let addresses = [
            "/login",
            "login?next=%2Fhome",
            "?step=2",
            "#top",
            "./javascript:not-a-scheme",
            "https://id.example.com/authorize",
            "HtTp://localhost:8080/",
            "//id.example.com/authorize",
            "\\\\id.example.com\\authorize",
            "/\\id.example.com",
        ];
        for href in addresses {
            env.navigate(href).expect(href);
        }
        assert_eq!(*seen.lock().expect("seen"), addresses);
    }
}

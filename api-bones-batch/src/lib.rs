// SPDX-License-Identifier: MIT
//! The SDK batch runtime.
//!
//! [`Batched`] wraps a generated Connect client. Per RPC pair, `batch_method!`
//! adds:
//!
//! - an explicit batch call with any number of ids: deduplicated, split into
//!   chunks of at most [`MAX_ITEMS`] ids and [`MAX_REQUEST_BYTES`] bytes, one
//!   outcome per input id in input order;
//! - an explicit batch of message items, split the same way, never
//!   deduplicated, one outcome per input item in input order;
//! - a single Get whose same-tick siblings are merged into one batch request;
//! - a grouped batch list whose groups continue through the page iterator.
//!
//! [`Paged`] pages a generated client over a transport that carries its own
//! credential, with no batch method and no credential source of the runtime's.
//!
//! Every chunk and every merged window sends a credential re-checked against
//! the identity it was keyed under, at most [`MAX_WIRE_IN_FLIGHT`] requests are
//! in flight per client instance, and at most [`MAX_QUEUED_CHUNKS`] chunks wait
//! per identity. These are platform constants with no knob.
//!
//! A server that refuses the credential a call carried as `unauthenticated` is
//! answered once: the client source renews that credential, calls refused on
//! the same credential share one renewal, and the call is sent again with the
//! renewed one when it still speaks for the same caller. A source that cannot
//! renew fails the call as `unavailable`; a renewal for another caller fails
//! it as an identity change; a source with nothing newer leaves the server's
//! own refusal.

mod admit;
mod chunk;
mod coalesce;
mod descriptor;
mod grouped;
mod item_error;
mod items;
mod key;
mod lane;
mod macros;
mod paged;
mod paged_client;
mod refresh;
mod results;
mod span;
mod wire;

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

pub use admit::{Admission, MAX_QUEUED_CHUNKS, MAX_WIRE_IN_FLIGHT, Permit};
pub use chunk::{MAX_ITEMS, MAX_REQUEST_BYTES};
// What the raw batch of the SDK core splits with.
#[doc(hidden)]
pub use chunk::delimited_bytes;
pub use coalesce::{Coalescer, GetPlan, SingleFn};
pub use grouped::{
    BatchGroups, FirstPage, Group, GroupError, GroupedSpec, ListRequestFor, SingleList, run_grouped,
};
#[doc(hidden)]
pub use item_error::response_mismatch;
pub use item_error::{
    BATCH_IDENTITY_CHANGED, BATCH_ITEM_TOO_LARGE, BATCH_RESPONSE_MISMATCH, BATCH_TOO_LARGE,
    ItemErrorParts, is_never_retried, item_error_to_connect, refused_credential, unanswered,
};
pub use items::{ItemsSpec, run_items};
pub use key::{
    Anonymous, CREDENTIAL_HEADERS, CallHeaders, CoalesceKey, Credential, CredentialAsk,
    CredentialFuture, CredentialGuard, CredentialSource, HeaderPair, Identity, QueueKey,
    TIMEOUT_HEADER, digest, header_hash,
};
// What the two adapters of the one engine send through.
#[doc(hidden)]
pub use lane::{CredentialCaller, CredentialLane, Joined, Lane, Rpc, SendFn};
pub use paged::{BONES_LIST_CACHE, BONES_NOT_MODIFIED, ListFn, not_modified};
pub use paged_client::Paged;
pub use refresh::{RefreshFlights, RefreshGuard, Refreshed};
pub use results::{BatchResults, ItemResult};
pub use span::{BatchRecord, Observer, Outcome};
#[doc(hidden)]
pub use wire::Explicit;
pub use wire::{BatchFn, Boxed, Wire, WireResults};

/// The producer's generated client over a credential-neutral HTTP transport.
pub trait CredentialNeutralClient {
    /// The generated client's transport configuration.
    fn batch_client_config(&self) -> &connectrpc::client::ClientConfig;
    /// The generated file descriptor set, including imported method options.
    fn batch_client_descriptor(&self) -> &[u8];
    /// The fully qualified proto service of this generated client.
    fn batch_client_service(&self) -> &str;
}

/// Binds a generated client's HTTP transport and generated descriptor for batch dispatch.
/// `descriptor` is the generated file descriptor set, including imports.
#[macro_export]
macro_rules! batch_client {
    (client: $client:ident<$transport:ty>, service: $service:literal, descriptor: $descriptor:expr $(,)?) => {
        const _: fn(
            $client<$transport>,
        ) -> $client<$crate::__private::api_bones_transport::HttpTransport> = |client| client;
        impl $crate::CredentialNeutralClient
            for $client<$crate::__private::api_bones_transport::HttpTransport>
        {
            fn batch_client_config(&self) -> &$crate::__private::connectrpc::client::ClientConfig {
                self.config()
            }
            fn batch_client_descriptor(&self) -> &[u8] {
                $descriptor
            }
            fn batch_client_service(&self) -> &str {
                $service
            }
        }
    };
}

/// What `batch_method!` expands against. Not a stable surface.
#[doc(hidden)]
pub mod __private {
    pub use crate::macros::{item_element_bytes, tag_len, template_bytes};
    pub use crate::paged::item_len;
    pub use api_bones::connect::{ErrorInfo, Idempotency, ValidationFailureDetail};
    pub use api_bones_page::{
        CanonicalPagedRequest, ListCall, ListResponse, PageInfo, PagedRequest, PagedResponse,
        Total, TotalKind,
    };
    pub use api_bones_rt;
    pub use api_bones_transport;
    pub use buffa;
    pub use connectrpc;
    pub use connectrpc::ConnectError;
    pub use connectrpc::client::CallOptions;

    /// A future yielding `T` that may cross threads where the target has threads.
    pub trait MaybeSendFuture<T>:
        core::future::Future<Output = T> + api_bones_rt::MaybeSend
    {
    }

    impl<T, F> MaybeSendFuture<T> for F where
        F: core::future::Future<Output = T> + api_bones_rt::MaybeSend
    {
    }
}

/// One registered coalescer, held as an `Arc<T>` behind `dyn Any`.
#[cfg(not(target_arch = "wasm32"))]
type AnyCoalescer = Box<dyn Any + Send + Sync>;
/// One registered coalescer, held as an `Arc<T>` behind `dyn Any`.
#[cfg(target_arch = "wasm32")]
type AnyCoalescer = Box<dyn Any>;

type Coalescers = Mutex<HashMap<&'static str, AnyCoalescer>>;

/// A generated Connect client with batch and paging runtime: one wire, one
/// revision cache and one set of coalescers per instance.
///
/// Clones share them, so the in-flight bound and the coalescing windows hold
/// across clones.
pub struct Batched<C> {
    inner: Arc<C>,
    wire: Arc<Wire>,
    coalescers: Arc<Coalescers>,
    methods: Arc<descriptor::Methods>,
    revisions: api_bones_page::RevisionCache,
}

impl<C> Clone for Batched<C> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            wire: Arc::clone(&self.wire),
            coalescers: Arc::clone(&self.coalescers),
            methods: Arc::clone(&self.methods),
            revisions: self.revisions.clone(),
        }
    }
}

impl<C> Batched<C> {
    /// Bind a credential-neutral generated client to its credential source.
    ///
    /// # Errors
    /// Refuses ambient credentials, invalid descriptors, and batch RPCs that
    /// do not declare `NO_SIDE_EFFECTS`. Refuses with `PEER_SET_UNANCHORED`
    /// (`failed_precondition`) a source whose
    /// [`peers`](CredentialSource::peers) is `Some`, empty set included: a
    /// batched client cannot verify them.
    pub fn new(inner: C, source: impl CredentialSource) -> Result<Self, connectrpc::ConnectError>
    where
        C: CredentialNeutralClient,
    {
        if source.peers().is_some() {
            return Err(item_error::peer_set_unanchored());
        }
        let headers = inner.batch_client_config().default_headers();
        if headers.contains_key("authorization")
            || headers.contains_key("brefwiz-relayed-credential")
        {
            return Err(connectrpc::ConnectError::invalid_argument(
                "batch client credentials must come from its credential source",
            ));
        }
        let methods = descriptor::batch_methods(
            inner.batch_client_descriptor(),
            inner.batch_client_service(),
        )?;
        Ok(Self {
            inner: Arc::new(inner),
            wire: Arc::new(Wire::new(Arc::new(source), None)),
            coalescers: Arc::new(Mutex::new(HashMap::new())),
            methods,
            revisions: api_bones_page::RevisionCache::default(),
        })
    }

    /// Construct a public-read client with no credential.
    ///
    /// # Errors
    /// Refuses ambient credentials, invalid descriptors, and batch RPCs that
    /// do not declare `NO_SIDE_EFFECTS`.
    pub fn anonymous(inner: C) -> Result<Self, connectrpc::ConnectError>
    where
        C: CredentialNeutralClient,
    {
        Self::new(inner, Anonymous)
    }

    /// Tell `observer` about every wire batch request when it ends.
    #[must_use]
    pub fn observed(self, observer: Observer) -> Self {
        let credentials = Arc::clone(&self.wire.lane.credentials);
        self.rewired(Wire::new(credentials, Some(observer)))
    }

    /// The unwrapped client, for single calls the runtime does not touch.
    #[must_use]
    pub fn raw(&self) -> &C {
        &self.inner
    }

    fn rewired(self, wire: Wire) -> Self {
        Self {
            inner: self.inner,
            wire: Arc::new(wire),
            coalescers: Arc::new(Mutex::new(HashMap::new())),
            methods: self.methods,
            revisions: api_bones_page::RevisionCache::default(),
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __inner(&self) -> Arc<C> {
        Arc::clone(&self.inner)
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __wire(&self) -> Arc<Wire> {
        Arc::clone(&self.wire)
    }

    /// Check generated glue against the descriptor validated at construction.
    ///
    /// # Errors
    /// Refuses a method pair absent from the client's declared batch relations.
    #[doc(hidden)]
    pub fn __validate_method(
        &self,
        single: &str,
        batch: &str,
    ) -> Result<(), connectrpc::ConnectError> {
        if self
            .methods
            .get(batch.trim_start_matches('/'))
            .is_some_and(|declared| declared == single.trim_start_matches('/'))
        {
            Ok(())
        } else {
            Err(connectrpc::ConnectError::invalid_argument(
                "batch method does not match its declared batch relation",
            ))
        }
    }

    /// The coalescer registered under `method`, made by `make` on first use.
    #[doc(hidden)]
    pub fn __coalescer<T: Any + api_bones_rt::MaybeSend + api_bones_rt::MaybeSync>(
        &self,
        method: &'static str,
        make: impl FnOnce(Arc<Wire>) -> T,
    ) -> Arc<T> {
        let mut map = self
            .coalescers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = map
            .get(method)
            .and_then(|existing| existing.downcast_ref::<Arc<T>>())
        {
            return Arc::clone(found);
        }
        let coalescer = Arc::new(make(Arc::clone(&self.wire)));
        map.insert(method, Box::new(Arc::clone(&coalescer)));
        coalescer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime<C>(inner: C) -> Batched<C> {
        Batched {
            inner: Arc::new(inner),
            wire: Arc::new(Wire::new(Arc::new(Anonymous), None)),
            coalescers: Arc::new(Mutex::new(HashMap::new())),
            methods: Arc::new(descriptor::Methods::new()),
            revisions: api_bones_page::RevisionCache::default(),
        }
    }

    #[test]
    fn a_coalescer_is_made_once_per_method_and_shared_by_clones() {
        let batched = runtime(());
        let first = batched.__coalescer("p.S/Get", |_| 7_u32);
        let clone = batched.clone();
        let again = clone.__coalescer("p.S/Get", |_| 9_u32);
        assert_eq!(*first, 7);
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(*batched.__coalescer("p.S/Other", |_| 3_u32), 3);
    }

    #[test]
    fn new_wiring_starts_fresh_coalescers() {
        let batched = runtime(());
        let before = batched.__coalescer("p.S/Get", |_| 1_u32);
        let rewired = batched.observed(Arc::new(|_| {}));
        let after = rewired.__coalescer("p.S/Get", |_| 2_u32);
        assert_eq!((*before, *after), (1, 2));
    }

    #[tokio::test]
    async fn a_maybe_send_future_resolves_to_its_output() {
        fn answer() -> impl __private::MaybeSendFuture<u8> {
            async { 7 }
        }
        assert_eq!(answer().await, 7);
    }

    struct Pinned(std::collections::BTreeSet<String>);

    impl CredentialSource for Pinned {
        fn current(&self, _: CredentialAsk) -> CredentialFuture<'_> {
            panic!("a refused source is never read")
        }

        fn peers(&self) -> Option<std::collections::BTreeSet<String>> {
            Some(self.0.clone())
        }
    }

    /// A client that must not be looked at.
    struct Untouched;

    impl CredentialNeutralClient for Untouched {
        fn batch_client_config(&self) -> &connectrpc::client::ClientConfig {
            panic!("the inner client is never called")
        }
        fn batch_client_descriptor(&self) -> &[u8] {
            panic!("the inner client is never called")
        }
        fn batch_client_service(&self) -> &str {
            panic!("the inner client is never called")
        }
    }

    /// A client whose empty descriptor lacks its service.
    struct Undescribed(connectrpc::client::ClientConfig);

    impl CredentialNeutralClient for Undescribed {
        fn batch_client_config(&self) -> &connectrpc::client::ClientConfig {
            &self.0
        }
        fn batch_client_descriptor(&self) -> &[u8] {
            &[]
        }
        fn batch_client_service(&self) -> &'static str {
            "p.S"
        }
    }

    #[test]
    fn a_source_that_declares_peers_is_refused_before_the_client_is_touched() {
        let one = ["spiffe://example.org/svc/widgets".to_owned()];
        for peers in [one.into_iter().collect(), std::collections::BTreeSet::new()] {
            let refusal = Batched::new(Untouched, Pinned(peers))
                .err()
                .expect("refused");
            assert_eq!(refusal.code, connectrpc::ErrorCode::FailedPrecondition);
            let info = api_bones::connect::error_info(&refusal).expect("coded");
            assert_eq!(
                info.code,
                api_bones_transport::identity::PEER_SET_UNANCHORED
            );
        }
    }

    #[test]
    fn a_source_that_declares_no_peers_reaches_descriptor_validation() {
        let client = || {
            Undescribed(connectrpc::client::ClientConfig::new(
                "http://127.0.0.1:1".parse().expect("a loopback uri"),
            ))
        };
        let closure =
            |_: CredentialAsk| async { Ok::<_, connectrpc::ConnectError>(Credential::default()) };
        for refusal in [
            Batched::new(client(), closure).err(),
            Batched::new(client(), Anonymous).err(),
        ] {
            let refusal = refusal.expect("an empty descriptor");
            assert_eq!(refusal.code, connectrpc::ErrorCode::InvalidArgument);
        }
    }

    #[test]
    fn the_raw_client_stays_reachable() {
        assert_eq!(*runtime(5_u8).raw(), 5);
    }

    #[tokio::test]
    async fn observed_keeps_the_credential_source() {
        let seen = Arc::new(Mutex::new(0_usize));
        let sink = Arc::clone(&seen);
        let observer: Observer = Arc::new(move |_| *sink.lock().expect("sink") += 1);
        let batched = runtime(()).observed(observer);
        assert!(batched.__wire().observer.is_some());
        assert!(
            batched
                .__wire()
                .lane
                .credentials
                .current(crate::CredentialAsk::default())
                .await
                .is_ok()
        );
    }
}

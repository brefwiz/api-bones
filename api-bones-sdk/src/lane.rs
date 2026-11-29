// SPDX-License-Identifier: MIT
//! The test lane seam: runs the calls of a Layer 2 client through another
//! language's binding.
//!
//! A test installs a [`Lane`] with [`install`]; a client opened through
//! [`Client::open`] then sends each call to the lane as an export name and the
//! protobuf bytes of its arguments, and reads the answer as a [`LaneValue`].
//! With no lane installed a client is the real client, unchanged.
//!
//! The seam is compiled only with the `testkit` feature, which no release
//! build enables. A call the lane cannot run is [`LaneValue::Unsupported`],
//! which panics (`lane {name} lacks idiom {x}`): the step fails, it is never
//! skipped and never answered by the real client.
//!
//! Calls that are synchronous for the caller (a list start, `cancel()`,
//! `span()`) block on the lane and need a multi-thread tokio runtime.

use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use api_bones_batch::CredentialSource;
use api_bones_page::Page;
use async_trait::async_trait;
use tokio::sync::OnceCell;

pub use crate::ctx::CallCtx;

use crate::call::{CallEnv, Notify};
use crate::error::Error;
use crate::span::SpanSink;

/// The pieces of a [`CallEnv`] a lane's host answers from.
#[derive(Default)]
pub struct HostParts {
    /// The credential source; `None` is the anonymous caller.
    pub credentials: Option<Arc<dyn CredentialSource>>,
    /// Where the env's spans go.
    pub sink: Option<Arc<dyn SpanSink>>,
    /// Told of an unauthenticated refusal the credential could not cure.
    pub unauthenticated: Option<Notify>,
}

/// What a lane answers to a call or to an operation on a handle.
#[derive(Debug, PartialEq)]
pub enum LaneValue {
    /// The protobuf bytes of a result.
    Ok(Vec<u8>),
    /// The call failed.
    Error(Error),
    /// The call opened a handle, known to the lane by this id.
    Handle(u64),
    /// The next result of a handle; `None` once it has run out.
    Item(Option<Vec<u8>>),
    /// The `traceparent` of a handle's span, when it records.
    Span(Option<String>),
    /// An operation that answers with nothing.
    Unit,
    /// The lane cannot run this export or idiom; names it.
    Unsupported(String),
}

/// What a caller does to an opened handle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HandleOp {
    /// Reads the next result; answered with [`LaneValue::Item`] or an error.
    Next,
    /// Abandons the walk; answered with [`LaneValue::Unit`].
    Cancel,
    /// Reads the span of the walk; answered with [`LaneValue::Span`].
    Span,
    /// Releases the handle; answered with [`LaneValue::Unit`].
    Drop,
    /// Sets the pages a list reads ahead; answered with [`LaneValue::Unit`].
    Prefetch(u8),
    /// Reads the first page of a list alone and ends its walk; answered with
    /// [`LaneValue::Item`] holding the page, or an error.
    FirstPage,
}

/// Another language's binding of the Layer 2 clients.
#[async_trait]
pub trait Lane: Send + Sync {
    /// The lane's name, such as `ffi` or `kotlin`.
    fn name(&self) -> &'static str;

    /// Constructs the client named `client` and returns its id.
    ///
    /// # Errors
    /// The refusal of the client's constructor.
    async fn open(
        &self,
        client: &'static str,
        base_url: &str,
        env: CallEnv,
        options: Vec<u8>,
    ) -> Result<u64, Error>;

    /// Constructs the SDK `sdk` with every client it holds, as one SDK, and
    /// returns the id of each client by the name it is opened under.
    /// `base_url` is absent when the caller passed none.
    ///
    /// # Errors
    /// The refusal of the SDK's constructor.
    async fn open_sdk(
        &self,
        sdk: &'static str,
        base_url: Option<&str>,
        env: CallEnv,
    ) -> Result<Vec<(String, u64)>, Error>;

    /// Runs the export `export` of the client `client` (0 for the exports no
    /// client owns) with the protobuf bytes `args`, under the caller's `ctx`.
    async fn call(
        &self,
        client: u64,
        export: &'static str,
        args: Vec<u8>,
        ctx: CallCtx,
    ) -> LaneValue;

    /// Runs `op` on the handle `handle` a call opened.
    async fn handle(&self, handle: u64, op: HandleOp) -> LaneValue;

    /// Collects what the lane released, so a test can observe it.
    async fn gc(&self) -> LaneValue;
}

static LANE: RwLock<Option<Arc<dyn Lane>>> = RwLock::new(None);

/// Makes `lane` the lane every [`Client::open`] after this runs through.
pub fn install(lane: Arc<dyn Lane>) {
    *LANE.write().unwrap_or_else(PoisonError::into_inner) = Some(lane);
}

/// The installed lane; none means the clients are the real ones.
#[must_use]
pub fn current() -> Option<Arc<dyn Lane>> {
    LANE.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Collects what the installed lane released; [`LaneValue::Unit`] with none.
pub async fn gc() -> LaneValue {
    gc_on(current()).await
}

async fn gc_on(lane: Option<Arc<dyn Lane>>) -> LaneValue {
    match lane {
        Some(lane) => lane.gc().await,
        None => LaneValue::Unit,
    }
}

/// Reads one result from the bytes the lane delivered.
pub type Decode<T> = fn(&[u8]) -> Result<T, Error>;

/// A list: one [`Page`] per `next()`.
pub type ListCall<T> = Handle<Page<T>>;

/// A batch: the next delivered chunk per `next()`, in request order.
pub type Batch<T> = Handle<Vec<Result<T, Error>>>;

/// A stream: one item per `next()`.
pub type Stream<T> = Handle<T>;

/// Stops the step: the lane cannot do what the step asked, or answered
/// something this call never gets.
///
/// # Panics
/// Always: `lane {lane} lacks idiom {x}` for [`LaneValue::Unsupported`], else
/// naming what `got` was answered to.
pub fn refuse(lane: &str, wanted: &str, got: &LaneValue) -> ! {
    if let LaneValue::Unsupported(idiom) = got {
        panic!("lane {lane} lacks idiom {idiom}");
    }
    panic!("lane {lane} answered {got:?} to {wanted}");
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `future` to its end from a synchronous caller.
fn wait<F: Future>(future: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(future))
}

/// A handle the lane holds. Dropping it releases the lane's handle.
pub struct Opened<T> {
    lane: Arc<dyn Lane>,
    id: u64,
    decode: Decode<T>,
    /// The prefetch set before the first read, sent ahead of the next op.
    prefetch: Mutex<Option<u8>>,
}

impl<T> Opened<T> {
    fn new(lane: Arc<dyn Lane>, id: u64, decode: Decode<T>) -> Self {
        Self {
            lane,
            id,
            decode,
            prefetch: Mutex::new(None),
        }
    }

    async fn flush(&self) {
        let pending = locked(&self.prefetch).take();
        if let Some(pages) = pending {
            match self.lane.handle(self.id, HandleOp::Prefetch(pages)).await {
                LaneValue::Unit => {}
                other => refuse(self.lane.name(), "prefetch", &other),
            }
        }
    }

    async fn next(&self) -> Result<Option<T>, Error> {
        self.flush().await;
        match self.lane.handle(self.id, HandleOp::Next).await {
            LaneValue::Item(Some(bytes)) => (self.decode)(&bytes).map(Some),
            LaneValue::Item(None) => Ok(None),
            LaneValue::Error(error) => Err(error),
            other => refuse(self.lane.name(), "next", &other),
        }
    }

    async fn first_page(&self) -> Result<T, Error> {
        self.flush().await;
        match self.lane.handle(self.id, HandleOp::FirstPage).await {
            LaneValue::Item(Some(bytes)) => (self.decode)(&bytes),
            LaneValue::Item(None) => Err(Error::internal("the list ended before its first page")),
            LaneValue::Error(error) => Err(error),
            other => refuse(self.lane.name(), "first_page", &other),
        }
    }

    fn cancel(&self) {
        wait(async {
            self.flush().await;
            match self.lane.handle(self.id, HandleOp::Cancel).await {
                LaneValue::Unit => {}
                other => refuse(self.lane.name(), "cancel", &other),
            }
        });
    }

    fn span(&self) -> Option<String> {
        wait(async {
            self.flush().await;
            match self.lane.handle(self.id, HandleOp::Span).await {
                LaneValue::Span(span) => span,
                other => refuse(self.lane.name(), "span", &other),
            }
        })
    }
}

impl<T> Drop for Opened<T> {
    fn drop(&mut self) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let lane = Arc::clone(&self.lane);
            let id = self.id;
            runtime.spawn(async move {
                lane.handle(id, HandleOp::Drop).await;
            });
        }
    }
}

/// A source of results with `next()`, `cancel()` and `span()`: the real
/// handle, or the lane's.
pub enum Handle<T> {
    /// The handle the real client returned, or one that refused.
    Direct(crate::Handle<T>),
    /// A handle the lane holds.
    Lane(Opened<T>),
}

impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct(handle) => f.debug_tuple("Direct").field(handle).finish(),
            Self::Lane(opened) => f
                .debug_struct("Lane")
                .field("lane", &opened.lane.name())
                .field("id", &opened.id)
                .finish_non_exhaustive(),
        }
    }
}

impl<T: Send + 'static> Handle<T> {
    /// The next result; `None` once the source has run out or was canceled.
    ///
    /// # Errors
    /// As [`crate::Handle::next`].
    pub async fn next(&self) -> Result<Option<T>, Error> {
        match self {
            Self::Direct(handle) => handle.next().await,
            Self::Lane(opened) => opened.next().await,
        }
    }

    /// Abandons the walk.
    pub fn cancel(&self) {
        match self {
            Self::Direct(handle) => handle.cancel(),
            Self::Lane(opened) => opened.cancel(),
        }
    }

    /// The `traceparent` of the walk's span; `None` when it is not recording.
    #[must_use]
    pub fn span(&self) -> Option<String> {
        match self {
            Self::Direct(handle) => handle.span(),
            Self::Lane(opened) => opened.span(),
        }
    }
}

impl<Item: Send + Sync + 'static> Handle<Page<Item>> {
    /// This list reading `pages` ahead of its consumer, as
    /// [`crate::Handle::with_prefetch`]. A lane's handle sends it before its
    /// next operation.
    #[must_use]
    pub fn with_prefetch(self, pages: u8) -> Self {
        self.set_prefetch(pages);
        self
    }

    /// [`Handle::with_prefetch`] on a list that is kept, as
    /// [`crate::Handle::set_prefetch`]. A lane's handle sends the last value
    /// asked for before its next operation.
    pub fn set_prefetch(&self, pages: u8) {
        match self {
            Self::Direct(handle) => handle.set_prefetch(pages),
            Self::Lane(opened) => *locked(&opened.prefetch) = Some(pages),
        }
    }

    /// The first page alone, as [`crate::Handle::first_page`]: one request,
    /// nothing fetched ahead, and the walk ends. A lane's handle asks its lane
    /// for that page; a first page after any read, or after a cancel, is
    /// refused as the real handle refuses it.
    ///
    /// # Errors
    /// As [`crate::Handle::first_page`].
    pub async fn first_page(&self) -> Result<Page<Item>, Error> {
        match self {
            Self::Direct(handle) => handle.first_page().await,
            Self::Lane(opened) => opened.first_page().await,
        }
    }
}

/// A client the lane holds, opened on its first call.
#[derive(Clone)]
pub struct Remote {
    lane: Arc<dyn Lane>,
    client: &'static str,
    base_url: String,
    // Shared so that a lane client is not far larger than the real one.
    env: Arc<CallEnv>,
    options: Vec<u8>,
    id: Arc<OnceCell<u64>>,
}

impl Remote {
    /// A client `client` of `lane` for `base_url`, opened by its first call.
    #[must_use]
    pub fn new(lane: Arc<dyn Lane>, client: &'static str, base_url: &str, env: CallEnv) -> Self {
        Self {
            lane,
            client,
            base_url: base_url.to_owned(),
            env: Arc::new(env),
            options: Vec::new(),
            id: Arc::new(OnceCell::new()),
        }
    }

    /// A client `client` of `lane` that the lane already opened as `id`, with
    /// the SDK its siblings belong to.
    #[must_use]
    pub fn opened(lane: Arc<dyn Lane>, client: &'static str, id: u64, env: CallEnv) -> Self {
        Self {
            id: Arc::new(OnceCell::from(id)),
            ..Self::new(lane, client, "", env)
        }
    }

    /// The exports no client owns, run as client 0 with nothing opened.
    #[must_use]
    pub fn statics(lane: Arc<dyn Lane>, client: &'static str) -> Self {
        Self {
            id: Arc::new(OnceCell::from(0)),
            ..Self::new(lane, client, "", CallEnv::anonymous())
        }
    }

    /// This client constructed with the protobuf bytes `options`; it opens
    /// anew on its next call.
    #[must_use]
    pub fn with_options(self, options: Vec<u8>) -> Self {
        Self {
            options,
            id: Arc::new(OnceCell::new()),
            ..self
        }
    }

    async fn id(&self) -> Result<u64, Error> {
        self.id
            .get_or_try_init(|| {
                self.lane.open(
                    self.client,
                    &self.base_url,
                    CallEnv::clone(&self.env),
                    self.options.clone(),
                )
            })
            .await
            .copied()
    }

    async fn call_with(&self, ctx: CallCtx, export: &'static str, args: Vec<u8>) -> LaneValue {
        match self.id().await {
            Ok(id) => self.lane.call(id, export, args, ctx).await,
            Err(error) => LaneValue::Error(error),
        }
    }

    /// Runs `export` under the [`CallCtx`] current when this is called. The
    /// client opens first when this is its first call.
    pub async fn call(&self, export: &'static str, args: Vec<u8>) -> LaneValue {
        let ctx = CallCtx::current();
        self.call_with(ctx, export, args).await
    }

    /// [`Remote::call`] for a caller that cannot await.
    #[must_use]
    pub fn call_blocking(&self, export: &'static str, args: Vec<u8>) -> LaneValue {
        let ctx = CallCtx::current();
        wait(self.call_with(ctx, export, args))
    }

    /// The result bytes of `value`, the answer to a call that returns a value.
    ///
    /// # Errors
    /// The error the lane answered.
    pub fn bytes(&self, value: LaneValue) -> Result<Vec<u8>, Error> {
        match value {
            LaneValue::Ok(bytes) => Ok(bytes),
            LaneValue::Unit => Ok(Vec::new()),
            LaneValue::Error(error) => Err(error),
            other => refuse(self.lane.name(), "a result", &other),
        }
    }

    /// Runs `export` and reads its result bytes.
    ///
    /// # Errors
    /// The error the lane answered.
    pub async fn call_value(&self, export: &'static str, args: Vec<u8>) -> Result<Vec<u8>, Error> {
        let value = self.call(export, args).await;
        self.bytes(value)
    }

    async fn open_with<T: Send + 'static>(
        &self,
        ctx: CallCtx,
        export: &'static str,
        args: Vec<u8>,
        decode: Decode<T>,
    ) -> Handle<T> {
        match self.call_with(ctx, export, args).await {
            LaneValue::Handle(id) => Handle::Lane(Opened::new(Arc::clone(&self.lane), id, decode)),
            LaneValue::Error(error) => Handle::Direct(crate::Handle::refused(error)),
            other => refuse(self.lane.name(), export, &other),
        }
    }

    /// Runs the export `export` that starts a list, a batch or a stream. A
    /// refusal is a handle whose first `next()` fails with it.
    pub async fn open<T: Send + 'static>(
        &self,
        export: &'static str,
        args: Vec<u8>,
        decode: Decode<T>,
    ) -> Handle<T> {
        let ctx = CallCtx::current();
        self.open_with(ctx, export, args, decode).await
    }

    /// [`Remote::open`] for a caller that cannot await: a list starts without
    /// awaiting.
    pub fn open_blocking<T: Send + 'static>(
        &self,
        export: &'static str,
        args: Vec<u8>,
        decode: Decode<T>,
    ) -> Handle<T> {
        let ctx = CallCtx::current();
        wait(self.open_with(ctx, export, args, decode))
    }
}

/// A Layer 2 client: the real one, or the lane's.
#[derive(Clone)]
pub enum Client<C> {
    /// No lane is installed.
    Direct(C),
    /// The lane runs the calls.
    Lane(Remote),
}

impl<C> Client<C> {
    /// The client `name` for `base_url`: `direct` builds the real one when no
    /// lane is installed, otherwise the lane's opens on its first call.
    ///
    /// # Errors
    /// The refusal of `direct`.
    pub fn open<E>(
        name: &'static str,
        base_url: &str,
        env: CallEnv,
        direct: impl FnOnce(&str, CallEnv) -> Result<C, E>,
    ) -> Result<Self, E> {
        Self::open_on(current(), name, base_url, env, direct)
    }

    fn open_on<E>(
        lane: Option<Arc<dyn Lane>>,
        name: &'static str,
        base_url: &str,
        env: CallEnv,
        direct: impl FnOnce(&str, CallEnv) -> Result<C, E>,
    ) -> Result<Self, E> {
        match lane {
            Some(lane) => Ok(Self::Lane(Remote::new(lane, name, base_url, env))),
            None => direct(base_url, env).map(Self::Direct),
        }
    }

    /// This client constructed with the protobuf bytes `options`: `direct`
    /// applies them to the real client.
    ///
    /// # Errors
    /// The refusal of `direct`.
    pub fn with_options<E>(
        self,
        options: Vec<u8>,
        direct: impl FnOnce(C, Vec<u8>) -> Result<C, E>,
    ) -> Result<Self, E> {
        match self {
            Self::Direct(client) => direct(client, options).map(Self::Direct),
            Self::Lane(remote) => Ok(Self::Lane(remote.with_options(options))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::*;

    #[derive(Default)]
    struct Mock {
        log: Mutex<Vec<String>>,
        calls: Mutex<VecDeque<LaneValue>>,
        handles: Mutex<VecDeque<LaneValue>>,
        open_error: Mutex<Option<Error>>,
        ctxs: Mutex<Vec<CallCtx>>,
        opened: AtomicU64,
    }

    #[async_trait]
    impl Lane for Mock {
        fn name(&self) -> &'static str {
            "mock"
        }

        async fn open(
            &self,
            client: &'static str,
            base_url: &str,
            _env: CallEnv,
            options: Vec<u8>,
        ) -> Result<u64, Error> {
            locked(&self.log).push(format!("open {client} {base_url} {options:?}"));
            if let Some(error) = locked(&self.open_error).take() {
                return Err(error);
            }
            Ok(self.opened.fetch_add(1, Ordering::SeqCst) + 7)
        }

        async fn open_sdk(
            &self,
            sdk: &'static str,
            base_url: Option<&str>,
            _env: CallEnv,
        ) -> Result<Vec<(String, u64)>, Error> {
            locked(&self.log).push(format!("open_sdk {sdk} {base_url:?}"));
            Ok(vec![("WidgetsClient".to_owned(), 21)])
        }

        async fn call(
            &self,
            client: u64,
            export: &'static str,
            args: Vec<u8>,
            ctx: CallCtx,
        ) -> LaneValue {
            locked(&self.log).push(format!("call {client} {export} {args:?}"));
            locked(&self.ctxs).push(ctx);
            locked(&self.calls).pop_front().unwrap_or(LaneValue::Unit)
        }

        async fn handle(&self, handle: u64, op: HandleOp) -> LaneValue {
            locked(&self.log).push(format!("handle {handle} {op:?}"));
            locked(&self.handles).pop_front().unwrap_or(LaneValue::Unit)
        }

        async fn gc(&self) -> LaneValue {
            locked(&self.log).push("gc".to_owned());
            LaneValue::Ok(vec![9])
        }
    }

    impl Mock {
        fn scripted(calls: Vec<LaneValue>, handles: Vec<LaneValue>) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(calls.into()),
                handles: Mutex::new(handles.into()),
                ..Self::default()
            })
        }

        fn log(&self) -> Vec<String> {
            locked(&self.log).clone()
        }
    }

    fn env() -> CallEnv {
        CallEnv::anonymous()
    }

    fn lane_of(mock: &Arc<Mock>) -> Arc<dyn Lane> {
        Arc::<Mock>::clone(mock)
    }

    fn remote(mock: &Arc<Mock>) -> Remote {
        Remote::new(lane_of(mock), "WidgetsClient", "http://x", env())
    }

    fn byte(bytes: &[u8]) -> Result<u8, Error> {
        bytes
            .first()
            .copied()
            .ok_or_else(|| Error::invalid_argument("no byte"))
    }

    fn built(url: &str, env: CallEnv) -> Result<u8, Error> {
        drop(env);
        u8::try_from(url.len()).map_err(|_| Error::internal("a long url"))
    }

    fn not_built(_url: &str, env: CallEnv) -> Result<u8, Error> {
        drop(env);
        Err(Error::internal("no client"))
    }

    fn summed(client: u8, options: Vec<u8>) -> Result<u8, Error> {
        options
            .into_iter()
            .try_fold(client, u8::checked_add)
            .ok_or_else(|| Error::internal("an overflowing sum"))
    }

    fn not_summed(_client: u8, options: Vec<u8>) -> Result<u8, Error> {
        Err(Error::internal(format!(
            "bad options {:?}",
            options.into_boxed_slice()
        )))
    }

    fn empty_page(bytes: &[u8]) -> Result<Page<u32>, Error> {
        crate::__private::decode_page(bytes, |_| Ok(1_u32))
    }

    async fn logged(mock: &Mock, entry: &str) {
        let mut seen = false;
        for _ in 0..200 {
            if mock.log().iter().any(|line| line == entry) {
                seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(seen, "{entry} never logged: {:?}", mock.log());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_client_opens_once_on_its_first_call_and_every_clone_shares_it() {
        let mock = Mock::scripted(vec![LaneValue::Ok(vec![1]), LaneValue::Ok(vec![2])], vec![]);
        let widgets = remote(&mock);
        assert!(mock.log().is_empty(), "nothing opens before a call");
        assert_eq!(
            widgets.call("api__get", vec![4]).await,
            LaneValue::Ok(vec![1])
        );
        assert_eq!(
            widgets.clone().call_value("api__put", vec![5]).await,
            Ok(vec![2])
        );
        assert_eq!(
            mock.log(),
            [
                "open WidgetsClient http://x []",
                "call 7 api__get [4]",
                "call 7 api__put [5]",
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_client_the_lane_opened_with_its_sdk_calls_under_that_id_without_opening() {
        let mock = Mock::scripted(vec![LaneValue::Ok(vec![1])], vec![]);
        let opened = mock
            .open_sdk("Sdk", None, env())
            .await
            .expect("the sdk opens");
        assert_eq!(opened, [("WidgetsClient".to_owned(), 21)]);
        let widgets = Remote::opened(lane_of(&mock), "WidgetsClient", opened[0].1, env());
        assert_eq!(
            widgets.call("api__get", vec![4]).await,
            LaneValue::Ok(vec![1])
        );
        assert_eq!(mock.log(), ["open_sdk Sdk None", "call 21 api__get [4]"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_open_is_the_answer_and_is_retried_by_the_next_call() {
        let mock = Mock::scripted(vec![LaneValue::Ok(vec![1])], vec![]);
        *locked(&mock.open_error) = Some(Error::internal("no client"));
        let widgets = remote(&mock);
        assert_eq!(
            widgets.call("api__get", vec![]).await,
            LaneValue::Error(Error::internal("no client"))
        );
        assert_eq!(
            widgets.call("api__get", vec![]).await,
            LaneValue::Ok(vec![1])
        );
        assert_eq!(
            mock.log().iter().filter(|l| l.starts_with("open")).count(),
            2
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn statics_run_as_client_zero_without_opening_and_options_open_anew() {
        let mock = Mock::scripted(vec![], vec![]);
        let statics = Remote::statics(Arc::<Mock>::clone(&mock), "WidgetsClient");
        assert_eq!(statics.call("api__max", vec![]).await, LaneValue::Unit);
        assert_eq!(mock.log(), ["call 0 api__max []"]);

        let configured = statics.with_options(vec![1, 2]);
        configured.call("api__get", vec![]).await;
        assert_eq!(
            mock.log()[1..],
            ["open WidgetsClient  [1, 2]", "call 7 api__get []"]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_carries_the_context_current_when_it_starts() {
        let mock = Mock::scripted(vec![], vec![]);
        let widgets = remote(&mock);
        let ctx = CallCtx {
            traceparent: Some("00-a-b-01".to_owned()),
            tracestate: Some("k=v".to_owned()),
            prefetch: Some(0),
        };
        CallCtx::scope(ctx.clone(), widgets.call("api__get", vec![])).await;
        let blocking = CallCtx::with(ctx.clone(), || widgets.call_blocking("api__get", vec![]));
        assert_eq!(blocking, LaneValue::Unit);
        widgets.call("api__get", vec![]).await;
        assert_eq!(*locked(&mock.ctxs), [ctx.clone(), ctx, CallCtx::default()]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_value_is_its_bytes_a_unit_is_empty_and_an_error_is_the_error() {
        let mock = Mock::scripted(
            vec![
                LaneValue::Ok(vec![3]),
                LaneValue::Unit,
                LaneValue::Error(Error::internal("boom")),
            ],
            vec![],
        );
        let widgets = remote(&mock);
        assert_eq!(widgets.call_value("a", vec![]).await, Ok(vec![3]));
        assert_eq!(widgets.call_value("a", vec![]).await, Ok(vec![]));
        assert_eq!(
            widgets.call_value("a", vec![]).await,
            Err(Error::internal("boom"))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock lacks idiom api__missing")]
    async fn a_value_the_lane_cannot_produce_stops_the_step() {
        let mock = Mock::scripted(
            vec![LaneValue::Unsupported("api__missing".to_owned())],
            vec![],
        );
        let _ = remote(&mock).call_value("api__missing", vec![]).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock answered Handle(3) to a result")]
    async fn a_handle_where_a_value_is_expected_stops_the_step() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![]);
        let _ = remote(&mock).call_value("api__get", vec![]).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_handle_reads_decodes_cancels_and_names_its_span() {
        let mock = Mock::scripted(
            vec![LaneValue::Handle(3)],
            vec![
                LaneValue::Item(Some(vec![5])),
                LaneValue::Item(Some(vec![])),
                LaneValue::Error(Error::internal("page two failed")),
                LaneValue::Item(None),
                LaneValue::Span(Some("00-a-b-01".to_owned())),
                LaneValue::Unit,
            ],
        );
        let handle: Stream<u8> = remote(&mock).open("api__list", vec![1], byte).await;
        assert_eq!(handle.next().await, Ok(Some(5)));
        assert_eq!(
            handle
                .next()
                .await
                .expect_err("an undecodable item")
                .message,
            "no byte"
        );
        assert_eq!(handle.next().await, Err(Error::internal("page two failed")));
        assert_eq!(handle.next().await, Ok(None));
        assert_eq!(handle.span().as_deref(), Some("00-a-b-01"));
        handle.cancel();
        assert!(format!("{handle:?}").contains("mock"));
        assert_eq!(
            mock.log()[2..],
            [
                "handle 3 Next",
                "handle 3 Next",
                "handle 3 Next",
                "handle 3 Next",
                "handle 3 Span",
                "handle 3 Cancel",
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock lacks idiom next")]
    async fn a_next_the_lane_cannot_run_stops_the_step() {
        let mock = Mock::scripted(
            vec![LaneValue::Handle(3)],
            vec![LaneValue::Unsupported("next".to_owned())],
        );
        let handle: Stream<u8> = remote(&mock).open("api__list", vec![], byte).await;
        let _ = handle.next().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock answered Handle(1) to cancel")]
    async fn a_cancel_that_is_not_unit_stops_the_step() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![LaneValue::Handle(1)]);
        let handle: Stream<u8> = remote(&mock).open("api__list", vec![], byte).await;
        handle.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock answered Unit to span")]
    async fn a_span_that_is_no_span_stops_the_step() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![]);
        let handle: Stream<u8> = remote(&mock).open("api__list", vec![], byte).await;
        let _ = handle.span();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_open_is_a_handle_that_fails_its_first_read() {
        let mock = Mock::scripted(
            vec![
                LaneValue::Error(Error::internal("refused")),
                LaneValue::Error(Error::internal("refused again")),
            ],
            vec![],
        );
        let widgets = remote(&mock);
        let handle: Stream<u8> = widgets.open("api__list", vec![], byte).await;
        assert!(matches!(handle, Handle::Direct(_)));
        assert_eq!(handle.span(), None);
        assert_eq!(handle.next().await, Err(Error::internal("refused")));
        assert_eq!(handle.next().await, Ok(None));
        handle.cancel();
        assert!(format!("{handle:?}").starts_with("Direct"));

        let blocking: Stream<u8> = widgets.open_blocking("api__list", vec![], byte);
        assert_eq!(blocking.next().await, Err(Error::internal("refused again")));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock lacks idiom api__list")]
    async fn a_list_the_lane_cannot_open_stops_the_step() {
        let mock = Mock::scripted(vec![LaneValue::Unsupported("api__list".to_owned())], vec![]);
        let _: Stream<u8> = remote(&mock).open("api__list", vec![], byte).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_list_started_without_awaiting_runs_under_the_context_current() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![]);
        let ctx = CallCtx {
            prefetch: Some(0),
            ..CallCtx::default()
        };
        let list: ListCall<u32> = CallCtx::with(ctx.clone(), || {
            remote(&mock).open_blocking("api__list", vec![2], empty_page)
        });
        assert!(matches!(list, Handle::Lane(_)));
        assert_eq!(*locked(&mock.ctxs), [ctx]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_prefetch_is_sent_once_ahead_of_the_next_operation_with_the_last_value() {
        let mock = Mock::scripted(
            vec![
                LaneValue::Handle(3),
                LaneValue::Handle(4),
                LaneValue::Handle(5),
            ],
            vec![
                LaneValue::Unit,
                LaneValue::Item(Some(vec![])),
                LaneValue::Item(None),
                LaneValue::Unit,
                LaneValue::Unit,
                LaneValue::Unit,
                LaneValue::Span(None),
            ],
        );
        let widgets = remote(&mock);
        let list: ListCall<u32> = widgets
            .open("api__list", vec![], empty_page)
            .await
            .with_prefetch(3)
            .with_prefetch(0);
        let page = list.next().await.expect("a page").expect("some");
        assert_eq!(page.items.len(), 0);
        assert_eq!(
            list.next().await.map(|page| page.map(|page| page.items)),
            Ok(None)
        );

        let other: ListCall<u32> = widgets
            .open("api__list", vec![], empty_page)
            .await
            .with_prefetch(1);
        other.cancel();
        let third: ListCall<u32> = widgets
            .open("api__list", vec![], empty_page)
            .await
            .with_prefetch(2);
        assert_eq!(third.span(), None);
        assert_eq!(
            mock.log()[2..],
            [
                "handle 3 Prefetch(0)",
                "handle 3 Next",
                "handle 3 Next",
                "call 7 api__list []",
                "handle 4 Prefetch(1)",
                "handle 4 Cancel",
                "call 7 api__list []",
                "handle 5 Prefetch(2)",
                "handle 5 Span",
            ][..]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_prefetch_set_on_a_kept_list_is_sent_ahead_of_its_next_read() {
        let mock = Mock::scripted(
            vec![LaneValue::Handle(3)],
            vec![LaneValue::Unit, LaneValue::Item(None)],
        );
        let list: ListCall<u32> = remote(&mock).open("api__list", vec![], empty_page).await;
        list.set_prefetch(2);
        list.set_prefetch(0);
        assert_eq!(
            list.next().await.map(|page| page.map(|page| page.items)),
            Ok(None)
        );
        assert_eq!(
            mock.log()[2..],
            ["handle 3 Prefetch(0)", "handle 3 Next"][..]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_first_page_of_a_lane_list_is_its_lanes_page_or_refusal() {
        let mock = Mock::scripted(
            vec![
                LaneValue::Handle(3),
                LaneValue::Handle(4),
                LaneValue::Handle(5),
            ],
            vec![
                LaneValue::Unit,
                LaneValue::Item(Some(vec![])),
                LaneValue::Error(Error::read_started()),
                LaneValue::Item(None),
            ],
        );
        let widgets = remote(&mock);
        let first: ListCall<u32> = widgets.open("api__list", vec![], empty_page).await;
        first.set_prefetch(2);
        assert!(first.first_page().await.is_ok());
        let started: ListCall<u32> = widgets.open("api__list", vec![], empty_page).await;
        assert_eq!(
            started.first_page().await.map(|page| page.items),
            Err(Error::read_started())
        );
        let ended: ListCall<u32> = widgets.open("api__list", vec![], empty_page).await;
        assert_eq!(
            ended.first_page().await.map(|page| page.items),
            Err(Error::internal("the list ended before its first page"))
        );
        assert_eq!(
            mock.log()[2..],
            [
                "handle 3 Prefetch(2)",
                "handle 3 FirstPage",
                "call 7 api__list []",
                "handle 4 FirstPage",
                "call 7 api__list []",
                "handle 5 FirstPage",
            ][..]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock answered Unit to first_page")]
    async fn a_first_page_the_lane_answers_with_no_item_stops_the_step() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![LaneValue::Unit]);
        let list: ListCall<u32> = remote(&mock).open("api__list", vec![], empty_page).await;
        let _ = list.first_page().await;
    }

    /// A direct list whose only result is a refusal.
    fn refused_list() -> ListCall<u32> {
        Handle::Direct(crate::Handle::refused(Error::internal("refused")))
    }

    /// The list stayed direct, and its next read is the refusal.
    async fn assert_still_direct(list: &ListCall<u32>) {
        assert!(matches!(list, Handle::Direct(_)));
        assert_eq!(
            list.next().await.map(|page| page.map(|page| page.items)),
            Err(Error::internal("refused"))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_first_page_of_a_direct_list_is_the_real_handles() {
        let refused = refused_list();
        assert_eq!(
            refused.first_page().await.map(|page| page.items),
            Err(Error::internal("refused"))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_prefetch_set_on_a_kept_direct_list_leaves_it_direct() {
        let refused = refused_list();
        refused.set_prefetch(1);
        assert_still_direct(&refused).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock answered Handle(1) to prefetch")]
    async fn a_prefetch_the_lane_does_not_answer_with_unit_stops_the_step() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![LaneValue::Handle(1)]);
        let list: ListCall<u32> = remote(&mock)
            .open("api__list", vec![], empty_page)
            .await
            .with_prefetch(1);
        let _ = list.next().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_direct_list_takes_the_prefetch_itself() {
        let refused = refused_list();
        let refused = refused.with_prefetch(1);
        assert_still_direct(&refused).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dropping_a_handle_releases_it_in_the_lane() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![]);
        let handle: Stream<u8> = remote(&mock).open("api__list", vec![], byte).await;
        drop(handle);
        logged(&mock, "handle 3 Drop").await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_handle_dropped_outside_a_runtime_releases_nothing() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![]);
        let handle: Stream<u8> = remote(&mock).open("api__list", vec![], byte).await;
        std::thread::spawn(move || drop(handle))
            .join()
            .expect("dropped");
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!mock.log().iter().any(|line| line.ends_with("Drop")));
    }

    #[test]
    fn a_client_is_the_real_one_without_a_lane_and_the_lanes_with_one() {
        let direct =
            Client::<u8>::open_on(None, "WidgetsClient", "http://x", env(), built).expect("direct");
        assert!(matches!(direct.clone(), Client::Direct(8)));
        let refused = Client::<u8>::open_on(None, "WidgetsClient", "http://x", env(), not_built);
        assert_eq!(refused.err(), Some(Error::internal("no client")));

        let lane: Arc<dyn Lane> = Mock::scripted(vec![], vec![]);
        let held = Client::<u8>::open_on(Some(lane), "WidgetsClient", "http://x", env(), built)
            .expect("lane");
        assert!(matches!(held.clone(), Client::Lane(_)));
        assert_eq!(HandleOp::Prefetch(2), HandleOp::Prefetch(2));
        assert_ne!(HandleOp::FirstPage, HandleOp::Next);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn options_go_to_the_real_client_or_to_the_lanes_next_open() {
        let direct = Client::Direct(1_u8)
            .with_options(vec![4], summed)
            .expect("direct");
        assert!(matches!(direct, Client::Direct(5)));
        let refused = Client::Direct(1_u8).with_options(vec![7], not_summed);
        assert_eq!(refused.err(), Some(Error::internal("bad options [7]")));

        let mock = Mock::scripted(vec![], vec![]);
        let client = Client::<u8>::Lane(remote(&mock))
            .with_options(vec![6], summed)
            .expect("lane");
        let Client::Lane(held) = client else {
            panic!("a lane client stays the lane's");
        };
        held.call("api__get", vec![]).await;
        assert_eq!(mock.log()[0], "open WidgetsClient http://x [6]");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_installed_lane_is_current_and_collects() {
        assert!(current().is_none());
        assert_eq!(gc().await, LaneValue::Unit);
        let mock = Mock::scripted(vec![], vec![]);
        install(Arc::<Mock>::clone(&mock));
        assert_eq!(current().expect("installed").name(), "mock");
        assert_eq!(gc().await, LaneValue::Ok(vec![9]));
        assert_eq!(mock.log(), ["gc"]);
        let opened = Client::<u8>::open("WidgetsClient", "http://x", env(), not_built)
            .expect("the lane's client");
        assert!(matches!(opened, Client::Lane(_)));
    }

    #[test]
    fn host_parts_of_an_anonymous_env_hold_no_credentials() {
        let parts = CallEnv::anonymous().host_parts();
        assert!(parts.credentials.is_none());
        assert!(parts.sink.is_none());
        assert!(parts.unauthenticated.is_none());
        assert!(HostParts::default().credentials.is_none());
    }

    #[test]
    fn host_parts_of_a_full_env_hold_all_three() {
        use std::sync::atomic::AtomicUsize;

        struct Quiet;
        impl SpanSink for Quiet {
            fn start(&self, _: &crate::span::SpanStart) -> crate::span::SpanStarted {
                crate::span::SpanStarted::default()
            }
            fn end(&self, _: &crate::span::SpanEnd) {}
        }

        let told = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&told);
        let env = CallEnv::new(api_bones_batch::Anonymous)
            .with_tracer(crate::span::Tracer::new(Arc::new(Quiet)))
            .on_unauthenticated(Arc::new(move || {
                seen.fetch_add(1, Ordering::SeqCst);
            }));
        let parts = env.host_parts();
        assert!(parts.credentials.is_some());
        assert!(parts.sink.is_some());
        (parts.unauthenticated.expect("notify"))();
        assert_eq!(told.load(Ordering::SeqCst), 1);
    }
}

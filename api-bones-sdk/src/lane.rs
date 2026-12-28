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
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::task::{Context, Poll, Wake, Waker};

use api_bones_batch::CredentialSource;
use api_bones_page::Page;
use api_bones_transport::{ClientPresentation, CookieJar};
use async_trait::async_trait;
use connectrpc::ConnectError;
use futures_util::StreamExt as _;
use futures_util::future::{Either, select};
use futures_util::stream::FuturesUnordered;
use tokio::sync::{OnceCell, mpsc, oneshot};
use tracing::Instrument as _;

pub use crate::ctx::CallCtx;
pub use api_bones_transport::{ClientIdentityPem, Zeroizing};

use crate::boundary::{jar_state_bytes, jar_state_read};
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
    /// The events of a WebAssembly core, held for the caller to emit.
    pub relayed: crate::relay::Relayed,
    /// The env's cookie jar, shared with it; `None` when it holds none.
    pub cookie_jar: Option<CookieJar>,
    /// What the env presents, or why it cannot; `None` when it presents no
    /// certificate of its own.
    pub client_identity: Option<Result<ClientPresentation, ConnectError>>,
    /// The locale the env's calls ask their answers in; `None` when it names
    /// no source.
    pub locale: Option<api_bones_rt::SharedFn<(), Option<String>>>,
}

/// The PEM text a host states as its `clientIdentity` for what `parts` presents.
/// `None` when the env presents no certificate of its own.
#[must_use]
pub fn client_identity(parts: &HostParts) -> Option<Result<ClientIdentityPem, Error>> {
    parts.client_identity.as_ref().map(|presentation| {
        presentation
            .clone()
            .and_then(|presentation| presentation.stated_pem())
            .map_err(Error::from)
    })
}

/// The `bones.sdk.v1.CookieJarState` bytes of what `jar` holds: what a host
/// answers its core's `load()` with. The values are credentials.
#[must_use]
pub fn jar_state(jar: &CookieJar) -> Vec<u8> {
    let mut state = Vec::new();
    jar.update_contents(&mut |held| state = jar_state_bytes(jar.origin(), held));
    state
}

/// Holds in `jar` the cookies and CSRF token of the
/// `bones.sdk.v1.CookieJarState` in `state`, as a host's `store(bytes)` does.
/// `false`, with the jar untouched, when `state` is not one.
#[must_use]
pub fn hold_jar_state(jar: &CookieJar, state: &[u8]) -> bool {
    let Some((_, next)) = jar_state_read(state) else {
        return false;
    };
    jar.update_contents(&mut |held| held.clone_from(&next));
    true
}

/// What a method of a host interface answered, as a lane carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostReply {
    /// The boolean of a `bool` or `Result<bool, HostUnavailable>` method.
    Held(bool),
    /// The host could not answer.
    Unavailable,
    /// The bytes of a `HostBytes<'_>` method, or the encoded message of a
    /// `HostMessage<'_, M>` one.
    Bytes(Vec<u8>),
}

/// The reply of a [`HostDispatch`], which borrows the host it asks.
pub type HostReplying<'a> = Pin<Box<dyn Future<Output = Result<HostReply, Error>> + 'a>>;

/// A host interface behind the lane: the dispatcher `#[client(host)]` writes
/// over an implementation of its trait.
pub trait HostDispatch {
    /// Runs the method `method` (its Rust name) with the protobuf bytes of its
    /// arguments message. A method the interface lacks, or arguments that are
    /// not its message, are an error.
    fn dispatch<'a>(&'a self, method: &'a str, args: &'a [u8]) -> HostReplying<'a>;
}

/// One host interface parameter of a call.
pub enum Host<'a> {
    /// `&dyn T`: it answers until the call ends.
    Borrowed(&'a (dyn HostDispatch + 'a)),
    /// `Arc<dyn T>`: it answers for as long as the lane keeps it.
    Retained(Arc<dyn HostDispatch + Send + Sync>),
}

/// An ask of a borrowed host, on its way to the caller that holds the host.
struct Asked {
    method: String,
    args: Vec<u8>,
    reply: oneshot::Sender<Result<HostReply, Error>>,
}

enum Slot {
    Borrowed(mpsc::UnboundedSender<Asked>),
    Retained(Arc<dyn HostDispatch + Send + Sync>),
}

/// The lane's end of one host interface parameter of a call.
pub struct HostSlot(Slot);

/// The refusal of an ask whose host no call and no lane holds any more.
#[must_use]
pub fn host_ended() -> Error {
    Error::internal("the call that took this host interface has ended")
}

impl HostSlot {
    /// A host the lane may keep after its call.
    #[must_use]
    pub fn retained(host: Arc<dyn HostDispatch + Send + Sync>) -> Self {
        Self(Slot::Retained(host))
    }

    /// Whether the host answers after its call ended.
    #[must_use]
    pub fn is_retained(&self) -> bool {
        matches!(self.0, Slot::Retained(_))
    }

    /// Asks the host. A retained host runs where this is awaited; a borrowed
    /// one runs in the call that took it.
    ///
    /// # Errors
    /// The refusal of the dispatcher, and [`host_ended`] when a borrowed
    /// host's call ends before the answer.
    pub async fn ask(&self, method: &str, args: Vec<u8>) -> Result<HostReply, Error> {
        let asks = match &self.0 {
            Slot::Retained(host) => return host.dispatch(method, &args).await,
            Slot::Borrowed(asks) => asks,
        };
        let (reply, answer) = oneshot::channel();
        asks.send(Asked {
            method: method.to_owned(),
            args,
            reply,
        })
        .map_err(|_| host_ended())?;
        // The closed channel ends the wait of an ask that was queued as the
        // call ended, which nothing will ever answer.
        match select(answer, pin!(asks.closed())).await {
            Either::Left((answer, _)) => answer.unwrap_or_else(|_| Err(host_ended())),
            Either::Right(_) => Err(host_ended()),
        }
    }
}

/// A borrowed host with the asks that wait for it.
type Scoped<'a> = (&'a (dyn HostDispatch + 'a), mpsc::UnboundedReceiver<Asked>);

/// The slots a lane gets for `hosts`, and the borrowed ones the caller serves.
fn slots(hosts: Vec<Host<'_>>) -> (Vec<HostSlot>, Vec<Scoped<'_>>) {
    let mut scoped = Vec::new();
    let slots = hosts
        .into_iter()
        .map(|host| match host {
            Host::Retained(host) => HostSlot::retained(host),
            Host::Borrowed(host) => {
                let (asks, asked) = mpsc::unbounded_channel();
                scoped.push((host, asked));
                HostSlot(Slot::Borrowed(asks))
            }
        })
        .collect();
    (slots, scoped)
}

async fn answer_one(host: &(dyn HostDispatch + '_), asked: Asked) {
    let reply = host.dispatch(&asked.method, &asked.args).await;
    let _ = asked.reply.send(reply);
}

/// Runs `call` while answering the asks of the borrowed hosts; the asks still
/// open when it ends are refused.
async fn served<F: Future>(call: F, mut scoped: Vec<Scoped<'_>>) -> F::Output {
    let mut answering = FuturesUnordered::new();
    let mut call = pin!(call);
    poll_fn(|context| {
        for (host, asked) in &mut scoped {
            let host = *host;
            while let Poll::Ready(Some(ask)) = asked.poll_recv(context) {
                answering.push(answer_one(host, ask));
            }
        }
        while let Poll::Ready(Some(())) = answering.poll_next_unpin(context) {}
        call.as_mut().poll(context)
    })
    .await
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
    /// What a request run through a request guard was answered with.
    Guarded {
        /// The HTTP status of the response.
        status: u16,
        /// The response body.
        body: String,
        /// The guard factory the requirement selected.
        factory: String,
        /// Whether the guard let the request through to the handler.
        passed: bool,
    },
}

/// One HTTP request to run through a request guard of the lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardRequest {
    /// The encoded requirement message the `guard_factory` options annotate.
    pub requirement: Vec<u8>,
    /// The id of the verifier object an earlier call kept.
    pub verifier: u64,
    /// The HTTP method.
    pub method: String,
    /// The path the guard is mounted on and the request targets; a query is
    /// allowed.
    pub path: String,
    /// The `Authorization` header verbatim; `None` sends none.
    pub authorization: Option<String>,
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
    /// Releases an object at once; answered with [`LaneValue::Unit`]. Releasing
    /// it again is a no-op.
    Release,
}

/// What a caller asks of a lane's error catalogs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogOp {
    /// Formats the refusal `call_error` (the protobuf bytes of its `CallError`)
    /// in `locale`, and in `time_zone` when one is named; answered with
    /// [`LaneValue::Ok`] holding the protobuf bytes of a `FormatResult`.
    /// `load_first` loads `locale` before the formatting.
    Render {
        /// The protobuf bytes of the refusal's `CallError`.
        call_error: Vec<u8>,
        /// The locale, as the viewer states it.
        locale: String,
        /// The IANA zone arguments are rendered in; UTC when absent.
        time_zone: Option<String>,
        /// Whether the locale is loaded before the formatting.
        load_first: bool,
    },
    /// Makes `locale` renderable; answered with [`LaneValue::Unit`].
    Load {
        /// The locale, as the viewer states it.
        locale: String,
    },
    /// Reads the catalog chunk imports recorded so far; answered with
    /// [`LaneValue::Ok`] holding the protobuf bytes of the lane's
    /// `ChunkImports`.
    Chunks,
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

    /// [`Lane::call`] for an export that takes objects: `objects` are the ids
    /// of the objects an earlier call returned, in parameter order. A call that
    /// returns an object is answered with [`LaneValue::Handle`] holding the
    /// object's id. A lane that carries no objects refuses them as
    /// [`LaneValue::Unsupported`].
    async fn call_objects(
        &self,
        client: u64,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        ctx: CallCtx,
    ) -> LaneValue {
        if objects.is_empty() {
            self.call(client, export, args, ctx).await
        } else {
            LaneValue::Unsupported("object.take".to_owned())
        }
    }

    /// [`Lane::call_objects`] for an export that takes host interfaces:
    /// `hosts` are their slots, in parameter order. A lane that carries no host
    /// interfaces refuses them as [`LaneValue::Unsupported`].
    async fn call_hosts(
        &self,
        client: u64,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        hosts: Vec<HostSlot>,
        ctx: CallCtx,
    ) -> LaneValue {
        if hosts.is_empty() {
            self.call_objects(client, export, args, objects, ctx).await
        } else {
            LaneValue::Unsupported("host.interface".to_owned())
        }
    }

    /// Runs `op` on the handle or object `handle` a call opened.
    async fn handle(&self, handle: u64, op: HandleOp) -> LaneValue;

    /// Starts the list `handle` at `cursor`; answered with
    /// [`LaneValue::Unit`]. It stands apart from [`HandleOp`], which stays
    /// `Copy`. A lane that cannot refuses it as [`LaneValue::Unsupported`].
    async fn resume_at(&self, _handle: u64, _cursor: String) -> LaneValue {
        LaneValue::Unsupported("list.resume_at".to_owned())
    }

    /// Releases the client or object `id` once its caller dropped the last
    /// reference to it, and keeps it no longer. It does not wait for the lane,
    /// and a lane sends it ahead of every later command. A lane that keeps
    /// nothing by id has nothing to do.
    fn forget(&self, _id: u64) {}

    /// Collects what the lane released, so a test can observe it.
    async fn gc(&self) -> LaneValue;

    /// Collects after dropping every object the lane holds without releasing
    /// it, so the collection frees them. A lane that carries no objects
    /// answers [`LaneValue::Unsupported`].
    async fn gc_objects(&self) -> LaneValue {
        LaneValue::Unsupported("object.collect".to_owned())
    }

    /// Clears the state the lane keeps between calls, such as the revisions its
    /// calls cached, so a scenario starts from none. It is no call under test:
    /// a lane that cannot clear what it keeps stops the step.
    async fn reset(&self);

    /// Runs `op` on the error catalogs of the lane's runtime. `None` is a
    /// binding that formats in the Rust core it links: the caller formats
    /// there.
    async fn catalog(&self, _op: CatalogOp) -> Option<LaneValue> {
        None
    }

    /// Runs `request` through a request guard of the lane's runtime, answered
    /// with [`LaneValue::Guarded`]. A lane without guards answers
    /// [`LaneValue::Unsupported`].
    async fn guard(&self, _request: GuardRequest) -> LaneValue {
        LaneValue::Unsupported("guard".to_owned())
    }

    /// Runs the `__testkit_` export `export` of the lane's test module on the
    /// object `object` with `args`, answered with [`LaneValue::Ok`]. A lane
    /// that runs no such exports answers [`LaneValue::Unsupported`].
    async fn testkit(&self, _object: u64, _export: &'static str, _args: Vec<u8>) -> LaneValue {
        LaneValue::Unsupported("testkit".to_owned())
    }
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

/// Collects what the installed lane released after it dropped every object it
/// holds without releasing it; [`LaneValue::Unit`] with no lane.
pub async fn gc_objects() -> LaneValue {
    gc_objects_on(current()).await
}

async fn gc_objects_on(lane: Option<Arc<dyn Lane>>) -> LaneValue {
    match lane {
        Some(lane) => lane.gc_objects().await,
        None => LaneValue::Unit,
    }
}

/// Clears the state the installed lane keeps between calls, so a scenario
/// starts from none; a process with no lane has nothing to clear.
pub async fn reset() {
    reset_on(current()).await;
}

async fn reset_on(lane: Option<Arc<dyn Lane>>) {
    if let Some(lane) = lane {
        lane.reset().await;
    }
}

/// The answer of the installed lane to `op`; `None` when no lane is installed
/// or the lane formats in the Rust core it links.
pub async fn catalog(op: CatalogOp) -> Option<LaneValue> {
    catalog_on(current(), op).await
}

async fn catalog_on(lane: Option<Arc<dyn Lane>>, op: CatalogOp) -> Option<LaneValue> {
    match lane {
        Some(lane) => lane.catalog(op).await,
        None => None,
    }
}

/// The answer of the installed lane to a guarded request; `None` when no lane
/// is installed, and the caller drives its own HTTP stack.
pub async fn guard(request: GuardRequest) -> Option<LaneValue> {
    guard_on(current(), request).await
}

async fn guard_on(lane: Option<Arc<dyn Lane>>, request: GuardRequest) -> Option<LaneValue> {
    match lane {
        Some(lane) => Some(lane.guard(request).await),
        None => None,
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
    let runtime = tokio::runtime::Handle::current();
    if runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread {
        return wait_beside(future);
    }
    tokio::task::block_in_place(|| runtime.block_on(future))
}

/// [`wait`] on a current-thread runtime, which cannot be driven while its one
/// thread waits: the future is polled here under a runtime of this module,
/// whose worker drives its timers and tasks. What it awaits must not need the
/// caller's runtime.
fn wait_beside<F: Future>(future: F) -> F::Output {
    static BESIDE: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    let beside = BESIDE.get_or_init(|| {
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        let built = builder.worker_threads(1).enable_all().build();
        built.expect("the runtime a synchronous lane call waits on starts")
    });
    let _entered = beside.enter();
    let mut future = pin!(tokio::task::unconstrained(future));
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    // A wait that never answers leaves the first line without the second.
    let caller = std::thread::current().id();
    eprintln!("[lane-wait] beside current-thread runtime caller={caller:?} waiting");
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            eprintln!("[lane-wait] beside current-thread runtime caller={caller:?} answered");
            return value;
        }
        std::thread::park();
    }
}

/// Wakes the thread [`wait_beside`] parked.
struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// A handle the lane holds. Dropping it releases the lane's handle.
pub struct Opened<T> {
    lane: Arc<dyn Lane>,
    id: u64,
    decode: Decode<T>,
    /// The prefetch set before the first read, sent ahead of the next op.
    prefetch: Mutex<Option<u8>>,
    /// The cursor set before the first read, sent ahead of the next op.
    resume_at: Mutex<Option<String>>,
    /// The events of the env that opened the handle.
    relayed: crate::relay::Relayed,
    /// Keeps the client or object the handle was opened on.
    _owner: Arc<Held>,
}

impl<T> Opened<T> {
    fn new(
        lane: Arc<dyn Lane>,
        id: u64,
        decode: Decode<T>,
        relayed: crate::relay::Relayed,
        owner: Arc<Held>,
    ) -> Self {
        Self {
            _owner: owner,
            lane,
            id,
            decode,
            prefetch: Mutex::new(None),
            resume_at: Mutex::new(None),
            relayed,
        }
    }

    /// Runs `op` on the lane's handle, then emits the events it relayed.
    async fn ask(&self, op: HandleOp) -> LaneValue {
        let value = self.lane.handle(self.id, op).await;
        self.relayed.emit();
        value
    }

    async fn flush(&self) {
        let pending = locked(&self.prefetch).take();
        if let Some(pages) = pending {
            match self.ask(HandleOp::Prefetch(pages)).await {
                LaneValue::Unit => {}
                other => refuse(self.lane.name(), "prefetch", &other),
            }
        }
        let cursor = locked(&self.resume_at).take();
        if let Some(cursor) = cursor {
            let value = self.lane.resume_at(self.id, cursor).await;
            self.relayed.emit();
            match value {
                LaneValue::Unit => {}
                other => refuse(self.lane.name(), "resume_at", &other),
            }
        }
    }

    async fn next(&self) -> Result<Option<T>, Error> {
        self.flush().await;
        match self.ask(HandleOp::Next).await {
            LaneValue::Item(Some(bytes)) => (self.decode)(&bytes).map(Some),
            LaneValue::Item(None) => Ok(None),
            LaneValue::Error(error) => Err(error),
            other => refuse(self.lane.name(), "next", &other),
        }
    }

    async fn first_page(&self) -> Result<T, Error> {
        self.flush().await;
        match self.ask(HandleOp::FirstPage).await {
            LaneValue::Item(Some(bytes)) => (self.decode)(&bytes),
            LaneValue::Item(None) => Err(Error::internal("the list ended before its first page")),
            LaneValue::Error(error) => Err(error),
            other => refuse(self.lane.name(), "first_page", &other),
        }
    }

    fn cancel(&self) {
        wait(async {
            self.flush().await;
            match self.ask(HandleOp::Cancel).await {
                LaneValue::Unit => {}
                other => refuse(self.lane.name(), "cancel", &other),
            }
        });
    }

    fn span(&self) -> Option<String> {
        wait(async {
            self.flush().await;
            match self.ask(HandleOp::Span).await {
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
            let relayed = self.relayed.clone();
            let span = tracing::Span::current();
            runtime.spawn(
                async move {
                    lane.handle(id, HandleOp::Drop).await;
                    relayed.emit();
                }
                .instrument(span),
            );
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

    /// This list starting at `cursor`, as [`crate::Handle::resume_at`].
    #[must_use]
    pub fn resume_at(self, cursor: String) -> Self {
        self.set_resume_at(cursor);
        self
    }

    /// [`Handle::resume_at`] on a list that is kept. A lane's handle sends the
    /// last cursor asked for before its next operation.
    pub fn set_resume_at(&self, cursor: String) {
        match self {
            Self::Direct(handle) => handle.set_resume_at(cursor),
            Self::Lane(opened) => *locked(&opened.resume_at) = Some(cursor),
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

/// The id the lane keeps a client or an object under, shared by every clone of
/// its [`Remote`] and by the handles opened on it. Dropping the last of them
/// has the lane forget the id.
struct Held {
    lane: Arc<dyn Lane>,
    id: OnceCell<u64>,
}

impl Drop for Held {
    fn drop(&mut self) {
        // Nothing to forget when never opened; id 0 is the exports no client owns.
        if let Some(id) = self.id.get().copied().filter(|id| *id != 0) {
            self.lane.forget(id);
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
    held: Arc<Held>,
}

impl Remote {
    /// A client `client` of `lane` for `base_url`, opened by its first call.
    #[must_use]
    pub fn new(lane: Arc<dyn Lane>, client: &'static str, base_url: &str, env: CallEnv) -> Self {
        Self::holding(lane, client, base_url, env, OnceCell::new())
    }

    fn holding(
        lane: Arc<dyn Lane>,
        client: &'static str,
        base_url: &str,
        env: CallEnv,
        id: OnceCell<u64>,
    ) -> Self {
        Self {
            held: Arc::new(Held {
                lane: Arc::clone(&lane),
                id,
            }),
            lane,
            client,
            base_url: base_url.to_owned(),
            env: Arc::new(env),
            options: Vec::new(),
        }
    }

    /// A client `client` of `lane` that the lane already opened as `id`, with
    /// the SDK its siblings belong to.
    #[must_use]
    pub fn opened(lane: Arc<dyn Lane>, client: &'static str, id: u64, env: CallEnv) -> Self {
        Self::holding(lane, client, "", env, OnceCell::from(id))
    }

    /// The exports no client owns, run as client 0 with nothing opened.
    #[must_use]
    pub fn statics(lane: Arc<dyn Lane>, client: &'static str) -> Self {
        Self::holding(lane, client, "", CallEnv::anonymous(), OnceCell::from(0))
    }

    /// This client constructed with the protobuf bytes `options`; it opens
    /// anew on its next call.
    #[must_use]
    pub fn with_options(self, options: Vec<u8>) -> Self {
        Self {
            options,
            held: Arc::new(Held {
                lane: Arc::clone(&self.lane),
                id: OnceCell::new(),
            }),
            ..self
        }
    }

    /// The id of the client in the lane, opening it first when needed; the
    /// events of an open are emitted whether it succeeds or not.
    async fn id(&self) -> Result<u64, Error> {
        let id = self
            .held
            .id
            .get_or_try_init(|| {
                self.lane.open(
                    self.client,
                    &self.base_url,
                    CallEnv::clone(&self.env),
                    self.options.clone(),
                )
            })
            .await
            .copied();
        self.env.relayed.emit();
        id
    }

    async fn call_with(&self, ctx: CallCtx, export: &'static str, args: Vec<u8>) -> LaneValue {
        match self.id().await {
            Ok(id) => {
                let value = self.lane.call(id, export, args, ctx).await;
                self.env.relayed.emit();
                value
            }
            Err(error) => LaneValue::Error(error),
        }
    }

    async fn call_objects_with(
        &self,
        ctx: CallCtx,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
    ) -> LaneValue {
        match self.id().await {
            Ok(id) => {
                let value = self.lane.call_objects(id, export, args, objects, ctx).await;
                self.env.relayed.emit();
                value
            }
            Err(error) => LaneValue::Error(error),
        }
    }

    async fn call_hosts_with(
        &self,
        ctx: CallCtx,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        hosts: Vec<Host<'_>>,
    ) -> LaneValue {
        match self.id().await {
            Ok(id) => {
                let (slots, scoped) = slots(hosts);
                let call = self.lane.call_hosts(id, export, args, objects, slots, ctx);
                let value = served(call, scoped).await;
                self.env.relayed.emit();
                value
            }
            Err(error) => LaneValue::Error(error),
        }
    }

    /// [`Remote::call_objects`] for an export that also takes the host
    /// interfaces `hosts`, in parameter order. The borrowed ones are asked
    /// here, while the call runs.
    pub async fn call_hosts(
        &self,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        hosts: Vec<Host<'_>>,
    ) -> LaneValue {
        let ctx = CallCtx::current();
        self.call_hosts_with(ctx, export, args, objects, hosts)
            .await
    }

    /// [`Remote::call_hosts`] for a caller that cannot await.
    #[must_use]
    pub fn call_hosts_blocking(
        &self,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        hosts: Vec<Host<'_>>,
    ) -> LaneValue {
        let ctx = CallCtx::current();
        wait(self.call_hosts_with(ctx, export, args, objects, hosts))
    }

    /// An object of this lane that a call returned as `id`, as the client
    /// `client` of that object's type.
    #[must_use]
    pub fn object(&self, client: &'static str, id: u64) -> Self {
        Self {
            held: Arc::new(Held {
                lane: Arc::clone(&self.lane),
                id: OnceCell::from(id),
            }),
            client,
            ..self.clone()
        }
    }

    /// The id the lane keeps this object under.
    ///
    /// # Panics
    /// When this is a client that was never opened.
    #[must_use]
    pub fn object_id(&self) -> u64 {
        *self.held.id.get().unwrap_or_else(|| {
            panic!(
                "lane {} holds no object of {}",
                self.lane.name(),
                self.client
            )
        })
    }

    /// The object `value` names, from the answer to a call that returns one,
    /// as a client of its type.
    ///
    /// # Errors
    /// The error the lane answered.
    pub fn kept<C>(&self, client: &'static str, value: LaneValue) -> Result<Client<C>, Error> {
        match value {
            LaneValue::Handle(id) => Ok(Client::Lane(self.object(client, id))),
            LaneValue::Error(error) => Err(error),
            other => refuse(self.lane.name(), "an object", &other),
        }
    }

    /// Releases this object at once; releasing it again is a no-op.
    pub fn release(&self) {
        let id = self.object_id();
        let value = wait(self.lane.handle(id, HandleOp::Release));
        self.env.relayed.emit();
        match value {
            LaneValue::Unit => {}
            other => refuse(self.lane.name(), "release", &other),
        }
    }

    fn testkit(&self, export: &'static str, args: Vec<u8>) -> Result<Vec<u8>, Error> {
        let value = wait(self.lane.testkit(self.object_id(), export, args));
        self.env.relayed.emit();
        self.bytes(value)
    }

    /// [`Remote::call`] for an export that takes the objects `objects`, in
    /// parameter order.
    pub async fn call_objects(
        &self,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
    ) -> LaneValue {
        let ctx = CallCtx::current();
        self.call_objects_with(ctx, export, args, objects).await
    }

    /// [`Remote::call_objects`] for a caller that cannot await.
    #[must_use]
    pub fn call_objects_blocking(
        &self,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
    ) -> LaneValue {
        let ctx = CallCtx::current();
        wait(self.call_objects_with(ctx, export, args, objects))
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
        let value = self.call_with(ctx, export, args).await;
        self.handle_of(export, value, decode)
    }

    async fn open_objects_with<T: Send + 'static>(
        &self,
        ctx: CallCtx,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        decode: Decode<T>,
    ) -> Handle<T> {
        let value = self.call_objects_with(ctx, export, args, objects).await;
        self.handle_of(export, value, decode)
    }

    /// The handle the lane answered a call that starts a list, a batch or a
    /// stream with; a refusal is a handle whose first `next()` fails with it.
    fn handle_of<T: Send + 'static>(
        &self,
        export: &'static str,
        value: LaneValue,
        decode: Decode<T>,
    ) -> Handle<T> {
        match value {
            LaneValue::Handle(id) => Handle::Lane(Opened::new(
                Arc::clone(&self.lane),
                id,
                decode,
                self.env.relayed.clone(),
                Arc::clone(&self.held),
            )),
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

    /// [`Remote::open`] for an export that takes the objects `objects`, in
    /// parameter order, a stream.
    pub async fn open_objects<T: Send + 'static>(
        &self,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        decode: Decode<T>,
    ) -> Handle<T> {
        let ctx = CallCtx::current();
        self.open_objects_with(ctx, export, args, objects, decode)
            .await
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

    /// The object of type `client` that a call on `parent` returned as `id`.
    #[must_use]
    pub fn opened(parent: &Remote, client: &'static str, id: u64) -> Self {
        Self::Lane(parent.object(client, id))
    }

    /// The real object, when no lane is installed.
    ///
    /// # Panics
    /// When the object is the lane's: it was made while a lane was installed.
    #[must_use]
    pub fn real(&self) -> &C {
        match self {
            Self::Direct(object) => object,
            Self::Lane(_) => panic!("an object of the lane is no real object"),
        }
    }

    /// The id the lane keeps this object under.
    ///
    /// # Panics
    /// When the object is real: it was made while no lane was installed.
    #[must_use]
    pub fn object_id(&self) -> u64 {
        match self {
            Self::Direct(_) => panic!("a real object is held by no lane"),
            Self::Lane(remote) => remote.object_id(),
        }
    }

    /// Runs the `__testkit_` export `export` of the lane's test module on this
    /// object with `args`, and returns the bytes it answers. It is no call
    /// under test. It blocks, so it needs the multi-thread runtime.
    ///
    /// # Errors
    /// The error the lane answered.
    ///
    /// # Panics
    /// When `export` does not start with `__testkit_`, when the object is real
    /// or was never opened, and when the lane refuses the object or the export.
    pub fn testkit(&self, export: &'static str, args: Vec<u8>) -> Result<Vec<u8>, Error> {
        assert!(
            export.starts_with("__testkit_"),
            "{export} is no `__testkit_` export"
        );
        match self {
            Self::Direct(_) => panic!("a real object is held by no lane"),
            Self::Lane(remote) => remote.testkit(export, args),
        }
    }

    /// Releases the object at once; a real object has nothing to release, and
    /// releasing a lane's again is a no-op.
    pub fn release(&self) {
        if let Self::Lane(remote) = self {
            remote.release();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_host_states_why_a_presentation_is_unusable() {
        assert!(client_identity(&HostParts::default()).is_none());
        let parts = HostParts {
            client_identity: Some(Err(ConnectError::invalid_argument("unusable"))),
            ..HostParts::default()
        };
        assert!(matches!(client_identity(&parts), Some(Err(_))));
    }

    #[test]
    fn a_host_reads_and_writes_the_jar_its_env_shares() {
        let jar = CookieJar::new("https://app.example.com").expect("origin");
        let env = CallEnv::anonymous().with_cookie_jar(Some(jar.clone()));
        let held = env.host_parts().cookie_jar.expect("the env's jar");
        let state = jar_state_bytes(
            "https://app.example.com",
            &api_bones_transport::JarContents {
                cookies: [("sid".to_owned(), "v".to_owned())].into(),
                token: Some("t".to_owned()),
            },
        );
        assert!(hold_jar_state(&held, &state));
        assert_eq!(jar.cookies().len(), 1);
        assert_eq!(jar_state(&jar), state);
        assert!(!hold_jar_state(&held, &[0xff]));
        assert_eq!(jar_state(&jar), state);
        assert!(CallEnv::anonymous().host_parts().cookie_jar.is_none());
    }
    use tracing_subscriber::layer::{Context, SubscriberExt as _};
    use tracing_subscriber::registry::LookupSpan;

    /// The target of every event, with the name of the span it was emitted in.
    #[derive(Clone, Default)]
    struct Under(Arc<Mutex<Vec<Seen>>>);

    /// The target of one event and the name of its span.
    type Seen = (String, Option<&'static str>);

    impl<S> tracing_subscriber::Layer<S> for Under
    where
        S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    {
        fn on_event(&self, event: &tracing::Event<'_>, context: Context<'_, S>) {
            let span = context.event_span(event).map(|span| span.name());
            locked(&self.0).push((event.metadata().target().to_owned(), span));
        }
    }

    #[derive(Default)]
    struct Mock {
        log: Mutex<Vec<String>>,
        calls: Mutex<VecDeque<LaneValue>>,
        handles: Mutex<VecDeque<LaneValue>>,
        open_error: Mutex<Option<Error>>,
        ctxs: Mutex<Vec<CallCtx>>,
        opened: AtomicU64,
        /// Where the opened env holds relayed events.
        relayed: Mutex<crate::relay::Relayed>,
        /// The host slots of the calls that took host interfaces.
        slots: Mutex<Vec<Arc<HostSlot>>>,
        /// The ids the lane was told to forget.
        forgotten: Mutex<Vec<u64>>,
    }

    /// Asks `slot` as a lane does: off the task that runs the call.
    async fn asked(slot: &Arc<HostSlot>, method: &'static str) -> Result<HostReply, Error> {
        let slot = Arc::clone(slot);
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || runtime.block_on(slot.ask(method, vec![4])))
            .await
            .expect("joins")
    }

    /// A host that is neither `Send` nor `Sync`, and logs what it was asked.
    #[derive(Default)]
    struct Interface(std::cell::RefCell<Vec<(String, Vec<u8>)>>);

    impl HostDispatch for Interface {
        fn dispatch<'a>(&'a self, method: &'a str, args: &'a [u8]) -> HostReplying<'a> {
            Box::pin(async move {
                self.0.borrow_mut().push((method.to_owned(), args.to_vec()));
                Ok(HostReply::Held(method == "allows"))
            })
        }
    }

    struct Fixed;

    impl HostDispatch for Fixed {
        fn dispatch<'a>(&'a self, _method: &'a str, _args: &'a [u8]) -> HostReplying<'a> {
            Box::pin(async { Ok(HostReply::Bytes(vec![3])) })
        }
    }

    #[tokio::test]
    async fn a_borrowed_host_answers_during_its_call_and_is_refused_after_it() {
        let mock = Mock::scripted(vec![LaneValue::Ok(vec![1])], vec![]);
        let host = Interface::default();
        let value = remote(&mock)
            .call_hosts("a__take", vec![2], Vec::new(), vec![Host::Borrowed(&host)])
            .await;
        assert_eq!(value, LaneValue::Ok(vec![1]));
        assert_eq!(*host.0.borrow(), [("allows".to_owned(), vec![4])]);
        assert!(mock.log().contains(&"host Ok(Held(true))".to_owned()));
        let slot = Arc::clone(&locked(&mock.slots)[0]);
        assert!(!slot.is_retained());
        assert_eq!(asked(&slot, "allows").await, Err(host_ended()));
        assert_eq!(host.0.borrow().len(), 1);
    }

    #[tokio::test]
    async fn a_retained_host_still_answers_after_its_call() {
        let mock = Mock::scripted(vec![], vec![]);
        let value = remote(&mock)
            .call_hosts(
                "a__keep",
                Vec::new(),
                Vec::new(),
                vec![Host::Retained(Arc::new(Fixed))],
            )
            .await;
        assert_eq!(value, LaneValue::Unit);
        let slot = Arc::clone(&locked(&mock.slots)[0]);
        assert!(slot.is_retained());
        assert_eq!(asked(&slot, "bytes").await, Ok(HostReply::Bytes(vec![3])));
    }

    #[tokio::test]
    async fn an_ask_queued_when_its_call_ends_is_refused_and_does_not_hang() {
        let host = Interface::default();
        let (mut slots, scoped) = slots(vec![Host::Borrowed(&host)]);
        let slot = slots.remove(0);
        let mut ask = pin!(slot.ask("allows", Vec::new()));
        let waits = poll_fn(|context| Poll::Ready(ask.as_mut().poll(context).is_pending()));
        assert!(waits.await);
        drop(scoped);
        assert_eq!(ask.await, Err(host_ended()));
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
            env: CallEnv,
            options: Vec<u8>,
        ) -> Result<u64, Error> {
            locked(&self.log).push(format!("open {client} {base_url} {options:?}"));
            *locked(&self.relayed) = env.relayed;
            self.relay("open");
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
            self.relay("call");
            locked(&self.ctxs).push(ctx);
            locked(&self.calls).pop_front().unwrap_or(LaneValue::Unit)
        }

        async fn call_objects(
            &self,
            client: u64,
            export: &'static str,
            args: Vec<u8>,
            objects: Vec<u64>,
            ctx: CallCtx,
        ) -> LaneValue {
            locked(&self.log).push(format!(
                "call_objects {client} {export} {args:?} {objects:?}"
            ));
            self.relay("call_objects");
            locked(&self.ctxs).push(ctx);
            locked(&self.calls).pop_front().unwrap_or(LaneValue::Unit)
        }

        async fn call_hosts(
            &self,
            client: u64,
            export: &'static str,
            args: Vec<u8>,
            _objects: Vec<u64>,
            hosts: Vec<HostSlot>,
            _ctx: CallCtx,
        ) -> LaneValue {
            locked(&self.log).push(format!("call_hosts {client} {export} {args:?}"));
            for slot in hosts {
                let slot = Arc::new(slot);
                if !slot.is_retained() {
                    let reply = asked(&slot, "allows").await;
                    locked(&self.log).push(format!("host {reply:?}"));
                }
                locked(&self.slots).push(slot);
            }
            locked(&self.calls).pop_front().unwrap_or(LaneValue::Unit)
        }

        async fn handle(&self, handle: u64, op: HandleOp) -> LaneValue {
            self.on_handle("handle", format!("handle {handle} {op:?}"))
        }

        async fn resume_at(&self, handle: u64, cursor: String) -> LaneValue {
            self.on_handle("resume_at", format!("resume_at {handle} {cursor}"))
        }

        async fn testkit(&self, object: u64, export: &'static str, args: Vec<u8>) -> LaneValue {
            locked(&self.log).push(format!("testkit {object} {export} {args:?}"));
            self.relay("testkit");
            locked(&self.calls).pop_front().unwrap_or(LaneValue::Unit)
        }

        fn forget(&self, id: u64) {
            locked(&self.forgotten).push(id);
        }

        async fn gc(&self) -> LaneValue {
            locked(&self.log).push("gc".to_owned());
            LaneValue::Ok(vec![9])
        }

        async fn gc_objects(&self) -> LaneValue {
            locked(&self.log).push("gc_objects".to_owned());
            LaneValue::Ok(vec![8])
        }

        async fn reset(&self) {
            locked(&self.log).push("reset".to_owned());
        }

        async fn catalog(&self, op: CatalogOp) -> Option<LaneValue> {
            locked(&self.log).push(format!("catalog {op:?}"));
            Some(match op {
                CatalogOp::Load { .. } => LaneValue::Unit,
                CatalogOp::Render { .. } | CatalogOp::Chunks => LaneValue::Ok(vec![6]),
            })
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

        /// Relays one event named `from`, as a core would during an operation.
        /// Logs `sent` and answers the next scripted handle value.
        fn on_handle(&self, from: &str, sent: String) -> LaneValue {
            locked(&self.log).push(sent);
            self.relay(from);
            locked(&self.handles).pop_front().unwrap_or(LaneValue::Unit)
        }

        fn relay(&self, from: &str) {
            locked(&self.relayed).push(format!(r#"[["DEBUG","core",[["from","s","{from}"]]]]"#));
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

    /// Asserts that the events relayed by `from`, in order, were emitted on
    /// this thread since the last look.
    fn emitted(from: &[&str]) {
        let events: Vec<serde_json::Value> = crate::relay::take()
            .map(|events| serde_json::from_str(&events).expect("captured events"))
            .unwrap_or_default();
        let seen: Vec<&str> = events
            .iter()
            .filter_map(|event| event[2][0][2].as_str())
            .collect();
        assert_eq!(seen, from);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_operation_emits_what_the_core_relayed_during_it() {
        let _capture = tracing::subscriber::set_default(crate::relay::Capture);
        crate::relay::take();
        let mock = Mock::scripted(
            vec![LaneValue::Unit, LaneValue::Unit, LaneValue::Handle(3)],
            vec![
                LaneValue::Item(None),
                LaneValue::Span(None),
                LaneValue::Unit,
            ],
        );
        let client = remote(&mock);
        client.call("a", Vec::new()).await;
        emitted(&["open", "call"]);
        client.call_objects("b", Vec::new(), Vec::new()).await;
        emitted(&["call_objects"]);
        let list: Handle<u8> = client.open("c", Vec::new(), byte).await;
        emitted(&["call"]);
        assert_eq!(list.next().await, Ok(None));
        emitted(&["handle"]);
        assert_eq!(list.span(), None);
        emitted(&["handle"]);
        list.cancel();
        emitted(&["handle"]);
        client.release();
        emitted(&["handle"]);
    }

    #[tokio::test]
    async fn a_dropped_handle_emits_what_the_core_relayed_in_the_span_it_was_dropped_in() {
        let seen = Under::default();
        let _subscriber =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(seen.clone()));
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], Vec::new());
        let list: Handle<u8> = remote(&mock).open("c", Vec::new(), byte).await;
        locked(&seen.0).clear();
        tracing::info_span!("leaving").in_scope(|| drop(list));
        logged(&mock, "handle 3 Drop").await;
        assert_eq!(*locked(&seen.0), [("core".to_owned(), Some("leaving"))]);
    }

    #[tokio::test]
    async fn a_refused_open_still_emits_what_the_core_relayed() {
        let _capture = tracing::subscriber::set_default(crate::relay::Capture);
        crate::relay::take();
        let mock = Mock::scripted(Vec::new(), Vec::new());
        *locked(&mock.open_error) = Some(Error::internal("refused"));
        remote(&mock).call("a", Vec::new()).await;
        emitted(&["open"]);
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

    #[tokio::test]
    async fn the_last_drop_of_a_client_forgets_it_once_and_a_clone_keeps_it() {
        let mock = Mock::scripted(vec![], vec![]);
        let widgets = remote(&mock);
        widgets.call("api__get", vec![]).await;
        let kept = widgets.clone();
        drop(widgets);
        assert!(locked(&mock.forgotten).is_empty(), "a clone keeps it");
        drop(kept);
        assert_eq!(*locked(&mock.forgotten), [7]);
    }

    #[tokio::test]
    async fn a_caller_that_cannot_await_is_answered_on_a_current_thread_runtime() {
        let mock = Mock::scripted(vec![LaneValue::Ok(vec![1])], vec![]);
        let value = remote(&mock).call_blocking("a__get", Vec::new());
        assert_eq!(value, LaneValue::Ok(vec![1]));
        let slept = wait(async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            3
        });
        assert_eq!(slept, 3);
    }

    #[tokio::test]
    async fn a_handle_keeps_the_client_it_was_opened_on() {
        let mock = Mock::scripted(vec![LaneValue::Handle(3)], vec![]);
        let widgets = remote(&mock);
        let list: Handle<u8> = widgets.open("c", Vec::new(), byte).await;
        drop(widgets);
        assert!(locked(&mock.forgotten).is_empty(), "the handle keeps it");
        drop(list);
        assert_eq!(*locked(&mock.forgotten), [7]);
    }

    #[test]
    fn an_object_is_forgotten_on_its_own_and_nothing_unopened_or_static_is() {
        let mock = Mock::scripted(vec![], vec![]);
        drop(remote(&mock));
        drop(Remote::statics(lane_of(&mock), "WidgetsClient"));
        assert!(locked(&mock.forgotten).is_empty());
        let parent = Remote::opened(lane_of(&mock), "WidgetsClient", 21, env());
        drop(parent.object("Widget", 31));
        assert_eq!(*locked(&mock.forgotten), [31]);
        drop(parent.with_options(vec![1]));
        assert_eq!(*locked(&mock.forgotten), [31, 21]);
        drop(Remote::opened(Arc::new(Bare), "WidgetsClient", 5, env()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_carries_the_context_current_when_it_starts() {
        let mock = Mock::scripted(vec![], vec![]);
        let widgets = remote(&mock);
        let ctx = CallCtx {
            traceparent: Some("00-a-b-01".to_owned()),
            tracestate: Some("k=v".to_owned()),
            baggage: Some("user=a".to_owned()),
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

    fn lane_object(mock: &Arc<Mock>) -> Client<u8> {
        Client::opened(&remote(mock), "Widget", 12)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_testkit_export_runs_on_the_object_and_returns_its_bytes() {
        let mock = Mock::scripted(vec![LaneValue::Ok(vec![4])], vec![]);
        assert_eq!(
            lane_object(&mock).testkit("__testkit_peek", vec![1]),
            Ok(vec![4])
        );
        assert_eq!(mock.log(), ["testkit 12 __testkit_peek [1]"]);
    }

    #[test]
    #[should_panic(expected = "peek is no `__testkit_` export")]
    fn an_export_without_the_testkit_prefix_is_refused() {
        let mock = Mock::scripted(vec![], vec![]);
        let _ = lane_object(&mock).testkit("peek", vec![]);
    }

    #[test]
    #[should_panic(expected = "a real object is held by no lane")]
    fn a_testkit_export_on_a_real_object_is_refused() {
        let _ = Client::Direct(0u8).testkit("__testkit_peek", vec![]);
    }

    #[tokio::test(flavor = "multi_thread")]
    #[should_panic(expected = "lane mock lacks idiom testkit object 12")]
    async fn an_object_the_lane_does_not_keep_stops_the_step() {
        let mock = Mock::scripted(
            vec![LaneValue::Unsupported("testkit object 12".to_owned())],
            vec![],
        );
        let _ = lane_object(&mock).testkit("__testkit_peek", vec![]);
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
    async fn a_stream_that_takes_objects_is_the_handle_the_lane_opened_or_its_refusal() {
        let mock = Mock::scripted(
            vec![
                LaneValue::Handle(3),
                LaneValue::Error(Error::internal("refused")),
            ],
            vec![LaneValue::Item(Some(vec![5]))],
        );
        let widgets = remote(&mock);
        let ticks: Stream<u8> = widgets
            .open_objects("api__watch", vec![1], vec![31, 32], byte)
            .await;
        assert_eq!(ticks.next().await, Ok(Some(5)));
        let refused: Stream<u8> = widgets
            .open_objects("api__watch", vec![], vec![31], byte)
            .await;
        assert_eq!(refused.next().await, Err(Error::internal("refused")));
        assert_eq!(
            mock.log()[1..],
            [
                "call_objects 7 api__watch [1] [31, 32]",
                "handle 3 Next",
                "call_objects 7 api__watch [] [31]",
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
    async fn a_resume_cursor_is_sent_once_ahead_of_the_next_operation_with_the_last_value() {
        let mock = Mock::scripted(
            vec![LaneValue::Handle(3)],
            vec![LaneValue::Unit, LaneValue::Item(None)],
        );
        let list: ListCall<u32> = remote(&mock)
            .open("api__list", vec![], empty_page)
            .await
            .resume_at("c1".to_owned())
            .resume_at("c2".to_owned());
        assert_eq!(
            list.next().await.map(|page| page.map(|page| page.items)),
            Ok(None)
        );
        assert_eq!(mock.log()[2..], ["resume_at 3 c2", "handle 3 Next"][..]);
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
        reset().await;
        let mock = Mock::scripted(vec![], vec![]);
        install(Arc::<Mock>::clone(&mock));
        assert_eq!(current().expect("installed").name(), "mock");
        assert_eq!(gc().await, LaneValue::Ok(vec![9]));
        assert_eq!(mock.log(), ["gc"]);
        reset().await;
        assert_eq!(mock.log(), ["gc", "reset"]);
        let opened = Client::<u8>::open("WidgetsClient", "http://x", env(), not_built)
            .expect("the lane's client");
        assert!(matches!(opened, Client::Lane(_)));
    }

    /// A lane that implements only what the trait requires.
    struct Bare;

    #[async_trait]
    impl Lane for Bare {
        fn name(&self) -> &'static str {
            "bare"
        }

        async fn open(
            &self,
            _: &'static str,
            _: &str,
            _: CallEnv,
            _: Vec<u8>,
        ) -> Result<u64, Error> {
            Ok(1)
        }

        async fn open_sdk(
            &self,
            _: &'static str,
            _: Option<&str>,
            _: CallEnv,
        ) -> Result<Vec<(String, u64)>, Error> {
            Ok(Vec::new())
        }

        async fn call(&self, client: u64, _: &'static str, _: Vec<u8>, _: CallCtx) -> LaneValue {
            LaneValue::Handle(client)
        }

        async fn handle(&self, _: u64, _: HandleOp) -> LaneValue {
            LaneValue::Unit
        }

        async fn gc(&self) -> LaneValue {
            LaneValue::Unit
        }

        async fn reset(&self) {}
    }

    #[tokio::test]
    async fn a_lane_that_carries_no_objects_refuses_them_and_runs_the_rest() {
        let bare = Bare;
        let none = bare
            .call_objects(3, "api__get", vec![], vec![], CallCtx::default())
            .await;
        assert_eq!(none, LaneValue::Handle(3), "no objects is a plain call");
        let some = bare
            .call_objects(3, "api__get", vec![], vec![4], CallCtx::default())
            .await;
        assert_eq!(some, LaneValue::Unsupported("object.take".to_owned()));
        let hosted =
            |hosts| bare.call_hosts(3, "api__get", vec![], vec![], hosts, CallCtx::default());
        assert_eq!(hosted(Vec::new()).await, LaneValue::Handle(3));
        assert_eq!(
            hosted(vec![HostSlot::retained(Arc::new(Fixed))]).await,
            LaneValue::Unsupported("host.interface".to_owned())
        );
        assert_eq!(
            bare.gc_objects().await,
            LaneValue::Unsupported("object.collect".to_owned())
        );
        assert_eq!(
            bare.resume_at(3, "c1".to_owned()).await,
            LaneValue::Unsupported("list.resume_at".to_owned())
        );
    }

    #[tokio::test]
    async fn a_lane_without_guards_refuses_a_request_and_a_process_without_a_lane_has_none() {
        let request = GuardRequest {
            requirement: vec![1],
            verifier: 2,
            method: "GET".to_owned(),
            path: "/things".to_owned(),
            authorization: None,
        };
        assert_eq!(
            guard_on(Some(Arc::new(Bare)), request.clone()).await,
            Some(LaneValue::Unsupported("guard".to_owned()))
        );
        assert_eq!(guard_on(None, request).await, None);
    }

    #[tokio::test]
    async fn collecting_objects_asks_the_lane_and_a_process_without_one_has_none() {
        assert_eq!(gc_objects_on(None).await, LaneValue::Unit);
        let mock = Mock::scripted(vec![], vec![]);
        assert_eq!(
            gc_objects_on(Some(lane_of(&mock))).await,
            LaneValue::Ok(vec![8])
        );
        assert_eq!(mock.log(), ["gc_objects"]);
    }

    fn render() -> CatalogOp {
        CatalogOp::Render {
            call_error: vec![1],
            locale: "fr".to_owned(),
            time_zone: Some("UTC".to_owned()),
            load_first: true,
        }
    }

    #[tokio::test]
    async fn a_lane_that_formats_in_the_core_it_links_answers_no_catalog_op() {
        let bare = Bare;
        assert_eq!(bare.catalog(render()).await, None);
        assert_eq!(
            bare.catalog(CatalogOp::Load {
                locale: "fr".to_owned()
            })
            .await,
            None
        );
        assert_eq!(bare.catalog(CatalogOp::Chunks).await, None);
    }

    #[tokio::test]
    async fn a_lane_that_runs_no_testkit_exports_says_so() {
        assert_eq!(
            Bare.testkit(1, "__testkit_peek", vec![]).await,
            LaneValue::Unsupported("testkit".to_owned())
        );
    }

    #[tokio::test]
    async fn a_catalog_op_goes_to_the_lane_and_a_process_without_one_has_no_answer() {
        assert_eq!(catalog_on(None, render()).await, None);
        let mock = Mock::scripted(vec![], vec![]);
        let load = CatalogOp::Load {
            locale: "de".to_owned(),
        };
        assert_eq!(
            catalog_on(Some(lane_of(&mock)), load).await,
            Some(LaneValue::Unit)
        );
        assert_eq!(
            catalog_on(Some(lane_of(&mock)), render()).await,
            Some(LaneValue::Ok(vec![6]))
        );
        assert_eq!(
            catalog_on(Some(lane_of(&mock)), CatalogOp::Chunks).await,
            Some(LaneValue::Ok(vec![6]))
        );
        assert_eq!(
            mock.log(),
            [
                "catalog Load { locale: \"de\" }",
                "catalog Render { call_error: [1], locale: \"fr\", time_zone: Some(\"UTC\"), load_first: true }",
                "catalog Chunks",
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_object_is_the_id_a_call_returned_and_its_calls_carry_the_objects_it_takes() {
        let mock = Mock::scripted(
            vec![
                LaneValue::Handle(31),
                LaneValue::Ok(vec![1]),
                LaneValue::Ok(vec![2]),
            ],
            vec![],
        );
        let widgets = remote(&mock);
        let returned = widgets.call("api__open_view", vec![5]).await;
        let view: Client<u8> = widgets.kept("WidgetView", returned).expect("an object");
        assert_eq!(view.object_id(), 31);
        let Client::Lane(held) = &view else {
            panic!("the lane's object");
        };
        assert_eq!(
            held.call_objects("api__name", vec![], vec![31, 32]).await,
            LaneValue::Ok(vec![1])
        );
        assert_eq!(
            held.call_objects_blocking("api__same", vec![], vec![31]),
            LaneValue::Ok(vec![2])
        );
        assert_eq!(
            mock.log(),
            [
                "open WidgetsClient http://x []",
                "call 7 api__open_view [5]",
                "call_objects 31 api__name [] [31, 32]",
                "call_objects 31 api__same [] [31]",
            ]
        );
        let sibling = Client::<u8>::opened(&widgets, "Label", 40);
        assert_eq!(sibling.object_id(), 40);
    }

    #[test]
    fn a_call_that_returns_an_object_is_refused_or_answered_with_its_error() {
        let widgets = remote(&Mock::scripted(vec![], vec![]));
        let refused = widgets.kept::<u8>("WidgetView", LaneValue::Error(Error::internal("no")));
        assert_eq!(refused.err(), Some(Error::internal("no")));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = widgets.kept::<u8>("WidgetView", LaneValue::Unit);
        }));
        assert!(panicked.is_err(), "a unit is no object");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn releasing_an_object_sends_the_release_and_a_real_object_has_nothing_to_release() {
        let mock = Mock::scripted(vec![], vec![]);
        let object = Client::<u8>::opened(&remote(&mock), "WidgetView", 31);
        object.release();
        object.release();
        assert_eq!(mock.log(), ["handle 31 Release", "handle 31 Release"]);
        let real = Client::Direct(3_u8);
        real.release();
        assert_eq!(*real.real(), 3);
        assert_eq!(mock.log().len(), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lane_that_answers_a_release_with_anything_but_unit_stops_the_step() {
        let mock = Mock::scripted(vec![], vec![LaneValue::Ok(vec![])]);
        let object = Client::<u8>::opened(&remote(&mock), "WidgetView", 31);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| object.release()));
        assert!(panicked.is_err());
    }

    #[test]
    fn an_object_of_the_other_kind_is_a_misuse_that_panics() {
        let real = Client::Direct(3_u8);
        let misused =
            |run: &dyn Fn()| std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err();
        assert!(misused(&|| {
            let _ = real.object_id();
        }));
        let lane = Client::<u8>::Lane(remote(&Mock::scripted(vec![], vec![])));
        assert!(misused(&|| {
            let _ = lane.real();
        }));
        assert!(
            misused(&|| {
                let _ = lane.object_id();
            }),
            "a client never opened holds no object"
        );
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
    fn host_parts_share_the_locale_source_of_their_env() {
        assert!(CallEnv::anonymous().host_parts().locale.is_none());
        let parts = CallEnv::anonymous()
            .with_locale(|| Some("fr".to_owned()))
            .host_parts();
        assert_eq!((parts.locale.expect("source"))(()).as_deref(), Some("fr"));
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

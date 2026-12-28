// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust reference dispatcher of the test lane: the `ffi` lane.
//!
//! It plays the part a Kotlin or Swift dispatch plays, in process: each
//! command of the Rust steps is answered by calling the uniffi exports of the
//! test service's Layer 2 (`<Svc>ClientFfi`, `api_bones_<svc>client_<method>`,
//! [`FfiListCall`], [`FfiHandle`]) with the bytes the command carries, and the
//! result crosses back as the bytes the export produced. Running the shared
//! scenarios through it proves the harness, the wire and the exports end to
//! end before any foreign language is involved.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use api_bones_sdk_ffi::{FfiCallCtx, FfiError, FfiHandle, FfiHost, FfiListCall};
use api_bones_sdk_testkit::Core;
use api_bones_sdk_testkit::census::IDIOMS;
use api_bones_sdk_testkit::pb::{self, command::Op, report::Outcome};
use api_bones_sdk_testkit::wire::{decode_command, decode_failure, encode_report};
use api_bones_test_service_l2 as l2;
use tokio::task::AbortHandle;

/// Every export this dispatcher calls; the harness refuses a run whose
/// contract (`l2-methods.json`) names another set, so a stale dispatcher is
/// red instead of silently skipping an export.
pub const EXPORTS: &[&str] = &[
    "api_bones__EventsClient__watch",
    "api_bones__NumbersClient__MAX_PAGE_SIZE",
    "api_bones__NumbersClient__clamp",
    "api_bones__NumbersClient__echo_fields",
    "api_bones__NumbersClient__list",
    "api_bones__Label__text",
    "api_bones__WidgetView__close_watches",
    "api_bones__WidgetView__kind_is",
    "api_bones__WidgetView__label",
    "api_bones__WidgetView__name",
    "api_bones__WidgetView__reload",
    "api_bones__WidgetView__watch",
    "api_bones__WidgetsClient__batch_get_widgets",
    "api_bones__WidgetsClient__get_widget",
    "api_bones__WidgetsClient__list_widget_parts",
    "api_bones__WidgetsClient__live_views",
    "api_bones__WidgetsClient__open_view",
    "api_bones__WidgetsClient__remember_widget",
    "api_bones__WidgetsClient__same_widget",
    "api_bones__WidgetsClient__watch_view",
    "api_bones__digits__doubled",
];

/// The name an `open` of the whole SDK carries, and the clients it opens.
const SDK: &str = "ApiBonesSdk";
const SDK_CLIENTS: &[&str] = &["NumbersClient", "WidgetsClient", "EventsClient"];

/// The host a command's `open` names, as the client's `FfiHost`.
pub type HostResolver = Arc<dyn Fn(u64) -> Option<Arc<dyn FfiHost>> + Send + Sync>;

/// A client the dispatcher opened, or an object a call returned: an object is
/// kept under an id like a client and a later call names it as its client.
#[derive(Clone)]
enum Client {
    Numbers(Arc<l2::NumbersClientFfi>),
    Widgets(Arc<l2::WidgetsClientFfi>),
    Events(Arc<l2::EventsClientFfi>),
    View(Arc<l2::WidgetViewFfi>),
    Label(Arc<l2::LabelFfi>),
}

fn as_numbers(client: &Client) -> Option<Arc<l2::NumbersClientFfi>> {
    match client {
        Client::Numbers(client) => Some(Arc::clone(client)),
        _ => None,
    }
}

fn as_widgets(client: &Client) -> Option<Arc<l2::WidgetsClientFfi>> {
    match client {
        Client::Widgets(client) => Some(Arc::clone(client)),
        _ => None,
    }
}

fn as_events(client: &Client) -> Option<Arc<l2::EventsClientFfi>> {
    match client {
        Client::Events(client) => Some(Arc::clone(client)),
        _ => None,
    }
}

fn as_view(client: &Client) -> Option<Arc<l2::WidgetViewFfi>> {
    match client {
        Client::View(view) => Some(Arc::clone(view)),
        _ => None,
    }
}

fn as_label(client: &Client) -> Option<Arc<l2::LabelFfi>> {
    match client {
        Client::Label(label) => Some(Arc::clone(label)),
        _ => None,
    }
}

/// A handle a call returned.
#[derive(Clone)]
enum Handle {
    List(Arc<FfiListCall>),
    Items(Arc<FfiHandle>),
}

impl Handle {
    fn cancel(&self) {
        match self {
            Self::List(list) => list.cancel(),
            Self::Items(items) => items.cancel(),
        }
    }

    fn span(&self) -> Option<String> {
        match self {
            Self::List(list) => list.span(),
            Self::Items(items) => items.span(),
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unit() -> Outcome {
    Outcome::Unit(Box::default())
}

fn unsupported(idiom: impl Into<String>) -> Outcome {
    Outcome::Unsupported(Box::new(pb::Unsupported {
        idiom: idiom.into(),
        ..pb::Unsupported::default()
    }))
}

fn crash(message: impl Into<String>) -> Outcome {
    Outcome::Crash(Box::new(pb::Crash {
        message: message.into(),
        ..pb::Crash::default()
    }))
}

/// The outcome of an export that failed with the `CallError` bytes; bytes that
/// are no `CallError` are a failure of the lane.
fn failed(bytes: &[u8]) -> Outcome {
    match decode_failure(bytes) {
        Ok(failure) => Outcome::Error(Box::new(failure)),
        Err(malformed) => crash(malformed.0),
    }
}

/// The outcome of an export that answered with bytes.
fn answer(result: Result<Vec<u8>, FfiError>) -> Outcome {
    match result {
        Ok(bytes) => Outcome::Ok(bytes),
        Err(FfiError::Call { bytes }) => failed(&bytes),
    }
}

/// The outcome of one read of a handle; no value is an exhausted handle.
fn item(result: Result<Option<Vec<u8>>, FfiError>) -> Outcome {
    match result {
        Ok(value) => Outcome::Item(Box::new(pb::Item {
            value,
            ..pb::Item::default()
        })),
        Err(FfiError::Call { bytes }) => failed(&bytes),
    }
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

/// The context of the export a command carried.
fn call_ctx(ctx: Option<&pb::CallCtx>) -> FfiCallCtx {
    ctx.map_or_else(FfiCallCtx::default, |ctx| FfiCallCtx {
        traceparent: non_empty(&ctx.traceparent),
        tracestate: non_empty(&ctx.tracestate),
        baggage: non_empty(&ctx.baggage),
        prefetch: ctx
            .prefetch
            .map(|pages| u8::try_from(pages).unwrap_or(u8::MAX)),
    })
}

/// Answers the commands of the steps with calls of the Rust uniffi exports.
pub struct Dispatcher {
    hosts: HostResolver,
    clients: Mutex<HashMap<u64, Client>>,
    /// The ids of `clients` that are objects a call returned.
    objects: Mutex<HashSet<u64>>,
    handles: Mutex<HashMap<u64, Handle>>,
    ids: AtomicU64,
}

impl Dispatcher {
    /// A dispatcher whose clients forward to the hosts `hosts` resolves.
    #[must_use]
    pub fn new(hosts: HostResolver) -> Arc<Self> {
        Arc::new(Self {
            hosts,
            clients: Mutex::default(),
            objects: Mutex::default(),
            handles: Mutex::default(),
            ids: AtomicU64::new(1),
        })
    }

    /// A dispatcher whose clients forward to the hosts `core` registered.
    #[must_use]
    pub fn over(core: &Arc<Core>) -> Arc<Self> {
        let core = Arc::clone(core);
        Self::new(Arc::new(move |id| {
            core.host(id).map(|host| host as Arc<dyn FfiHost>)
        }))
    }

    /// The report of `command`. A `finish` is not answered: the pump ends the
    /// run on it.
    pub async fn dispatch(&self, command: pb::Command) -> pb::Report {
        let outcome = match command.op {
            Some(Op::Open(open)) => self.open(&open),
            Some(Op::Call(call)) => self.call(&call).await,
            Some(Op::Handle(op)) => self.handle_op(&op).await,
            Some(Op::Gc(gc)) => self.gc(&gc),
            Some(Op::Reset(_)) => unit(),
            Some(Op::Catalog(_)) => unsupported("catalog"),
            Some(Op::Guard(_)) => unsupported("guard"),
            Some(Op::Testkit(run)) => unsupported(format!("testkit export {}", run.export)),
            Some(Op::Abandon(_)) => crash("an abandonment is answered by the pump"),
            Some(Op::Finish(_)) => crash("a finish is answered by ending the run"),
            None => crash("the command carries no operation"),
        };
        pb::Report {
            id: command.id,
            outcome: Some(outcome),
            ..pb::Report::default()
        }
    }

    /// A collection; with `objects` the dispatcher first forgets every object
    /// it keeps, so the collection frees them.
    fn gc(&self, gc: &pb::Gc) -> Outcome {
        if gc.objects {
            let forgotten = std::mem::take(&mut *locked(&self.objects));
            locked(&self.clients).retain(|id, _| !forgotten.contains(id));
        }
        unit()
    }

    fn next_id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::SeqCst)
    }

    fn open(&self, open: &pb::Open) -> Outcome {
        if open.client == SDK {
            return self.open_sdk(open);
        }
        match self.build(
            &open.client,
            open.base_url.as_deref(),
            open.host,
            &open.options,
        ) {
            Ok(client) => Outcome::Kept(self.keep_client(client)),
            Err(outcome) => outcome,
        }
    }

    /// Opens every client of the SDK together. An open without a base address
    /// reaches the constructors as `None`; Rust decides the refusal.
    fn open_sdk(&self, open: &pb::Open) -> Outcome {
        let base_url = open.base_url.as_deref();
        let mut clients = Vec::new();
        for &name in SDK_CLIENTS {
            match self.build(name, base_url, open.host, &[]) {
                Ok(client) => clients.push(pb::OpenedClient {
                    client: name.to_owned(),
                    id: self.keep_client(client),
                    ..pb::OpenedClient::default()
                }),
                Err(outcome) => return outcome,
            }
        }
        Outcome::OpenedSdk(Box::new(pb::OpenedSdk {
            clients,
            ..pb::OpenedSdk::default()
        }))
    }

    /// The client `name` over the host `host` names, or the outcome of an open
    /// that cannot be made.
    fn build(
        &self,
        name: &str,
        base_url: Option<&str>,
        host: u64,
        options: &[u8],
    ) -> Result<Client, Outcome> {
        let Some(resolved) = (self.hosts)(host) else {
            return Err(crash(format!("no host {host} to open {name} with")));
        };
        let (base_url, options) = (base_url.map(str::to_owned), options.to_vec());
        let opened = match name {
            "NumbersClient" => {
                l2::NumbersClientFfi::new(base_url, resolved, options).map(Client::Numbers)
            }
            "WidgetsClient" => {
                l2::WidgetsClientFfi::new(base_url, resolved, options).map(Client::Widgets)
            }
            "EventsClient" => {
                l2::EventsClientFfi::new(base_url, resolved, options).map(Client::Events)
            }
            other => return Err(unsupported(format!("open {other}"))),
        };
        opened.map_err(|error| match error {
            FfiError::Call { bytes } => failed(&bytes),
        })
    }

    fn keep_client(&self, client: Client) -> u64 {
        let id = self.next_id();
        locked(&self.clients).insert(id, client);
        id
    }

    /// The client `id` when `pick` takes it as the client type an export needs.
    fn client<T>(
        &self,
        id: u64,
        name: &str,
        pick: fn(&Client) -> Option<Arc<T>>,
    ) -> Result<Arc<T>, Outcome> {
        locked(&self.clients)
            .get(&id)
            .and_then(pick)
            .ok_or_else(|| crash(format!("client {id} is not an open {name}")))
    }

    fn numbers(&self, id: u64) -> Result<Arc<l2::NumbersClientFfi>, Outcome> {
        self.client(id, "NumbersClient", as_numbers)
    }

    fn widgets(&self, id: u64) -> Result<Arc<l2::WidgetsClientFfi>, Outcome> {
        self.client(id, "WidgetsClient", as_widgets)
    }

    fn events(&self, id: u64) -> Result<Arc<l2::EventsClientFfi>, Outcome> {
        self.client(id, "EventsClient", as_events)
    }

    fn view(&self, id: u64) -> Result<Arc<l2::WidgetViewFfi>, Outcome> {
        self.client(id, "WidgetView", as_view)
    }

    fn label(&self, id: u64) -> Result<Arc<l2::LabelFfi>, Outcome> {
        self.client(id, "Label", as_label)
    }

    /// The object a call returned, kept under an id of its own.
    fn object<T>(&self, result: Result<Arc<T>, FfiError>, wrap: fn(Arc<T>) -> Client) -> Outcome {
        match result {
            Ok(object) => {
                let id = self.keep_client(wrap(object));
                locked(&self.objects).insert(id);
                Outcome::Kept(id)
            }
            Err(FfiError::Call { bytes }) => failed(&bytes),
        }
    }

    /// The view the call took as its `index`th object argument.
    fn view_argument(
        &self,
        call: &pb::Call,
        index: usize,
    ) -> Result<Arc<l2::WidgetViewFfi>, Outcome> {
        let Some(&id) = call.objects.get(index) else {
            return Err(crash(format!("no object argument {index}")));
        };
        if !locked(&self.objects).contains(&id) {
            return Err(crash(format!("no object argument {index}")));
        }
        self.view(id)
    }

    /// Releases an object at once; a second release, or an id that is no
    /// object, is a no-op.
    fn release(&self, id: u64) -> Outcome {
        if locked(&self.objects).remove(&id) {
            locked(&self.clients).remove(&id);
        }
        unit()
    }

    fn keep(&self, handle: Handle) -> Outcome {
        let id = self.next_id();
        locked(&self.handles).insert(id, handle);
        Outcome::Kept(id)
    }

    fn list(&self, result: Result<Arc<FfiListCall>, FfiError>) -> Outcome {
        match result {
            Ok(list) => self.keep(Handle::List(list)),
            Err(FfiError::Call { bytes }) => failed(&bytes),
        }
    }

    fn items(&self, result: Result<Arc<FfiHandle>, FfiError>) -> Outcome {
        match result {
            Ok(items) => self.keep(Handle::Items(items)),
            Err(FfiError::Call { bytes }) => failed(&bytes),
        }
    }

    async fn call(&self, call: &pb::Call) -> Outcome {
        let args = call.args.clone();
        let ctx = call_ctx(call.ctx.as_option());
        let client = call.client;
        match call.export.as_str() {
            "api_bones__NumbersClient__MAX_PAGE_SIZE" => {
                Outcome::Ok(l2::api_bones_numbersclient_max_page_size())
            }
            "api_bones__NumbersClient__clamp" => answer(l2::api_bones_numbersclient_clamp(args)),
            "api_bones__NumbersClient__echo_fields" => {
                answer(l2::api_bones_numbersclient_echo_fields(args))
            }
            "api_bones__digits__doubled" => answer(l2::api_bones_digits_doubled(args)),
            "api_bones__NumbersClient__list" => match self.numbers(client) {
                Ok(client) => self.list(l2::api_bones_numbersclient_list(client, args, ctx)),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetsClient__list_widget_parts" => match self.widgets(client) {
                Ok(client) => self.list(l2::api_bones_widgetsclient_list_widget_parts(
                    client, args, ctx,
                )),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetsClient__batch_get_widgets" => match self.widgets(client) {
                Ok(client) => self.items(l2::api_bones_widgetsclient_batch_get_widgets(
                    client, args, ctx,
                )),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetsClient__get_widget" => match self.widgets(client) {
                Ok(client) => {
                    answer(l2::api_bones_widgetsclient_get_widget(client, args, ctx).await)
                }
                Err(outcome) => outcome,
            },
            "api_bones__WidgetsClient__remember_widget" => match self.widgets(client) {
                Ok(client) => {
                    answer(l2::api_bones_widgetsclient_remember_widget(client, args, ctx).await)
                }
                Err(outcome) => outcome,
            },
            "api_bones__WidgetsClient__open_view" => match self.widgets(client) {
                Ok(client) => self.object(
                    l2::api_bones_widgetsclient_open_view(client, args, ctx).await,
                    Client::View,
                ),
                Err(outcome) => outcome,
            },
            "api_bones__EventsClient__watch" => match self.events(client) {
                Ok(client) => self.items(l2::api_bones_eventsclient_watch(client, args, ctx).await),
                Err(outcome) => outcome,
            },
            _ => self.call_object(call, args, ctx).await,
        }
    }

    /// The exports of the objects and of the client calls that cross them.
    async fn call_object(&self, call: &pb::Call, args: Vec<u8>, ctx: FfiCallCtx) -> Outcome {
        let client = call.client;
        match call.export.as_str() {
            "api_bones__WidgetsClient__same_widget" => {
                match (
                    self.widgets(client),
                    self.view_argument(call, 0),
                    self.view_argument(call, 1),
                ) {
                    (Ok(client), Ok(a), Ok(b)) => {
                        answer(l2::api_bones_widgetsclient_same_widget(client, args, a, b))
                    }
                    (Err(outcome), _, _) | (_, Err(outcome), _) | (_, _, Err(outcome)) => outcome,
                }
            }
            "api_bones__WidgetsClient__watch_view" => {
                match (self.widgets(client), self.view_argument(call, 0)) {
                    (Ok(client), Ok(view)) => self.items(
                        l2::api_bones_widgetsclient_watch_view(client, args, ctx, view).await,
                    ),
                    (Err(outcome), _) | (_, Err(outcome)) => outcome,
                }
            }
            "api_bones__WidgetsClient__live_views" => match self.widgets(client) {
                Ok(client) => answer(l2::api_bones_widgetsclient_live_views(client, args)),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetView__name" => match self.view(client) {
                Ok(view) => answer(l2::api_bones_widgetview_name(view, args)),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetView__label" => match self.view(client) {
                Ok(view) => self.object(l2::api_bones_widgetview_label(view, args), Client::Label),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetView__kind_is" => match self.view(client) {
                Ok(view) => answer(l2::api_bones_widgetview_kind_is(view, args)),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetView__reload" => match self.view(client) {
                Ok(view) => self.object(
                    l2::api_bones_widgetview_reload(view, args, ctx).await,
                    Client::View,
                ),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetView__watch" => match self.view(client) {
                Ok(view) => self.items(l2::api_bones_widgetview_watch(view, args, ctx).await),
                Err(outcome) => outcome,
            },
            "api_bones__WidgetView__close_watches" => match self.view(client) {
                Ok(view) => match l2::api_bones_widgetview_close_watches(view, args) {
                    Ok(_) => unit(),
                    Err(FfiError::Call { bytes }) => failed(&bytes),
                },
                Err(outcome) => outcome,
            },
            "api_bones__Label__text" => match self.label(client) {
                Ok(label) => answer(l2::api_bones_label_text(label, args)),
                Err(outcome) => outcome,
            },
            other => unsupported(format!("export {other}")),
        }
    }

    async fn handle_op(&self, op: &pb::HandleOp) -> Outcome {
        use pb::handle_op::Kind;
        let kind = op.kind.as_known();
        if kind == Some(Kind::KIND_DROP) {
            // No handle of that id: the caller dropped a client or an object.
            if locked(&self.handles).remove(&op.handle).is_none() {
                locked(&self.objects).remove(&op.handle);
                locked(&self.clients).remove(&op.handle);
            }
            return unit();
        }
        if kind == Some(Kind::KIND_RELEASE) {
            return self.release(op.handle);
        }
        let Some(handle) = locked(&self.handles).get(&op.handle).cloned() else {
            return crash(format!("handle {} is not open", op.handle));
        };
        match (kind, handle) {
            (Some(Kind::KIND_NEXT), Handle::List(list)) => item(list.next().await),
            (Some(Kind::KIND_NEXT), Handle::Items(items)) => item(items.next().await),
            (Some(Kind::KIND_CANCEL), handle) => {
                handle.cancel();
                unit()
            }
            (Some(Kind::KIND_SPAN), handle) => Outcome::Span(Box::new(pb::Span {
                id: handle.span(),
                ..pb::Span::default()
            })),
            (Some(Kind::KIND_PREFETCH), Handle::List(list)) => {
                list.with_prefetch(u8::try_from(op.arg).unwrap_or(u8::MAX));
                unit()
            }
            (Some(Kind::KIND_PREFETCH), Handle::Items(_)) => unsupported("prefetch of a handle"),
            (Some(Kind::KIND_RESUME_AT), Handle::List(list)) => {
                list.resume_at(op.cursor.clone());
                unit()
            }
            (Some(Kind::KIND_RESUME_AT), Handle::Items(_)) => unsupported("resume_at of a handle"),
            // The refusals (`READ_STARTED`, `canceled`) are the wrapper's own
            // error, as a `next` carries them.
            (Some(Kind::KIND_FIRST_PAGE), Handle::List(list)) => {
                item(list.first_page().await.map(Some))
            }
            (Some(Kind::KIND_FIRST_PAGE), Handle::Items(_)) => {
                unsupported("first page of a handle")
            }
            _ => unsupported("a handle operation of no known kind"),
        }
    }
}

fn report_bytes(outcome: Outcome) -> Vec<u8> {
    encode_report(&pb::Report {
        outcome: Some(outcome),
        ..pb::Report::default()
    })
}

/// The first report of the dispatcher: who it is and what it carries.
#[must_use]
pub fn hello() -> Vec<u8> {
    report_bytes(Outcome::Hello(Box::new(pb::Hello {
        lane: "ffi".to_owned(),
        package: env!("CARGO_PKG_NAME").to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        runtime: "rust".to_owned(),
        dispatch_sha256: "compiled".to_owned(),
        exports: EXPORTS.iter().map(|export| (*export).to_owned()).collect(),
        idioms: IDIOMS.map(str::to_owned).to_vec(),
        ..pb::Hello::default()
    })))
}

fn pull() -> Vec<u8> {
    report_bytes(Outcome::Pull(Box::default()))
}

/// Pumps `core`: says hello, then answers every command, one task per
/// command so a pending read never holds back the cancel that ends it. An
/// abandonment aborts the task of the call it names. The
/// exit code is the one the run's `finish` carries; a pump that was closed
/// without one is 1, and a command that does not decode is 2.
pub async fn pump(core: Arc<Core>, dispatcher: Arc<Dispatcher>) -> i32 {
    drive(
        move |report| {
            let core = Arc::clone(&core);
            async move { core.next(&report).await }
        },
        dispatcher,
    )
    .await
}

/// [`pump`] over `turn`, the foreign side's turn: the report it hands in and
/// the command it receives back.
async fn drive<T, F>(turn: T, dispatcher: Arc<Dispatcher>) -> i32
where
    T: Fn(Vec<u8>) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = Option<Vec<u8>>> + Send + 'static,
{
    let mut report = hello();
    let mut calls: HashMap<u64, AbortHandle> = HashMap::new();
    while let Some(bytes) = turn(report).await {
        report = pull();
        let command = match decode_command(&bytes) {
            Ok(command) => command,
            Err(error) => {
                eprintln!("the ffi lane received {error}");
                return 2;
            }
        };
        if let Some(Op::Finish(finish)) = &command.op {
            return finish.exit_code;
        }
        calls.retain(|_, call| !call.is_finished());
        let (turn, dispatcher) = (turn.clone(), Arc::clone(&dispatcher));
        if let Some(Op::Abandon(abandon)) = &command.op {
            if let Some(call) = calls.remove(&abandon.command) {
                call.abort();
            }
            let answered = pb::Report {
                id: command.id,
                outcome: Some(unit()),
                ..pb::Report::default()
            };
            tokio::spawn(async move { turn(encode_report(&answered)).await });
            continue;
        }
        let call = matches!(command.op, Some(Op::Call(_))).then_some(command.id);
        let task = tokio::spawn(async move {
            let answered = dispatcher.dispatch(command).await;
            turn(encode_report(&answered)).await;
        });
        if let Some(id) = call {
            calls.insert(id, task.abort_handle());
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use api_bones_sdk::__private::decode_wrapped;
    use api_bones_sdk_testkit::Contract;
    use api_bones_sdk_testkit::Shape;
    use api_bones_sdk_testkit::wire::{CallError, encode_command};

    use super::*;

    /// The one port nothing listens on: a call reaches the transport and
    /// comes back as an `unavailable` error without a server.
    const UNREACHABLE: &str = "http://127.0.0.1:1";

    struct Anonymous;

    impl FfiHost for Anonymous {
        fn credential(&self, _refresh: bool) -> Result<Vec<u8>, FfiError> {
            Ok(Vec::new())
        }
        fn anonymous(&self) -> bool {
            true
        }
        fn unauthenticated(&self) {}
        fn locale(&self) -> Option<String> {
            None
        }
        fn span_start(&self, _start: Vec<u8>) -> Vec<u8> {
            Vec::new()
        }
        fn span_end(&self, _end: Vec<u8>) {}
    }

    /// The export of `EXPORTS` that ends with `suffix`, so no test counts
    /// positions.
    fn named(suffix: &str) -> &'static str {
        let mut found = EXPORTS.iter().filter(|export| export.ends_with(suffix));
        let named = found.next().unwrap_or_else(|| panic!("no export {suffix}"));
        assert!(found.next().is_none(), "{suffix} names several exports");
        named
    }

    fn dispatcher() -> Arc<Dispatcher> {
        Dispatcher::new(Arc::new(|id| {
            (id == 1).then(|| Arc::new(Anonymous) as Arc<dyn FfiHost>)
        }))
    }

    async fn run(dispatcher: &Dispatcher, id: u64, op: Op) -> Outcome {
        let report = dispatcher
            .dispatch(pb::Command {
                id,
                op: Some(op),
                ..pb::Command::default()
            })
            .await;
        assert_eq!(report.id, id);
        report.outcome.expect("an outcome")
    }

    fn open_op(client: &str, host: u64, options: Vec<u8>) -> Op {
        Op::Open(Box::new(pb::Open {
            client: client.to_owned(),
            base_url: Some(UNREACHABLE.to_owned()),
            host,
            options,
            ..pb::Open::default()
        }))
    }

    fn call_op(client: u64, export: &str, args: Vec<u8>) -> Op {
        Op::Call(Box::new(pb::Call {
            client,
            export: export.to_owned(),
            args,
            ..pb::Call::default()
        }))
    }

    fn handle_op(handle: u64, kind: pb::handle_op::Kind, arg: u32) -> Op {
        Op::Handle(Box::new(pb::HandleOp {
            handle,
            kind: kind.into(),
            arg,
            ..pb::HandleOp::default()
        }))
    }

    async fn open(dispatcher: &Dispatcher, client: &str) -> u64 {
        match run(dispatcher, 1, open_op(client, 1, Vec::new())).await {
            Outcome::Kept(id) => id,
            other => panic!("not a client: {other:?}"),
        }
    }

    fn unit_of(outcome: Outcome) {
        match outcome {
            Outcome::Unit(_) => {}
            other => panic!("not a unit: {other:?}"),
        }
    }

    fn handle_of(outcome: Outcome) -> u64 {
        match outcome {
            Outcome::Kept(id) => id,
            other => panic!("not a handle: {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_statics_answer_without_a_client() {
        let dispatcher = dispatcher();
        let Outcome::Ok(max) = run(
            &dispatcher,
            2,
            call_op(0, named("__MAX_PAGE_SIZE"), Vec::new()),
        )
        .await
        else {
            panic!("no constant");
        };
        assert_eq!(
            decode_wrapped::<u32>(&max).expect("a wrapped u32"),
            l2::NumbersClient::MAX_PAGE_SIZE
        );
        for export in [named("__clamp"), named("__echo_fields")] {
            let outcome = run(&dispatcher, 3, call_op(0, export, Vec::new())).await;
            assert!(matches!(outcome, Outcome::Ok(_)), "{export}: {outcome:?}");
        }
        let refused = run(
            &dispatcher,
            4,
            call_op(0, named("__clamp"), vec![0xff, 0xff]),
        )
        .await;
        assert!(matches!(refused, Outcome::Error(_)), "{refused:?}");
    }

    #[tokio::test]
    async fn an_open_names_the_client_a_call_uses() {
        let dispatcher = dispatcher();
        for name in ["NumbersClient", "WidgetsClient", "EventsClient"] {
            let _ = open(&dispatcher, name).await;
        }
        let Outcome::Unsupported(lacks) =
            run(&dispatcher, 5, open_op("OtherClient", 1, Vec::new())).await
        else {
            panic!("an unknown client opened");
        };
        assert_eq!(lacks.idiom, "open OtherClient");
        let Outcome::Crash(lost) =
            run(&dispatcher, 6, open_op("NumbersClient", 9, Vec::new())).await
        else {
            panic!("a client opened without its host");
        };
        assert!(lost.message.contains("no host 9"));
        let refused = run(&dispatcher, 7, open_op("WidgetsClient", 1, vec![1])).await;
        assert!(matches!(refused, Outcome::Error(_)), "{refused:?}");
    }

    #[tokio::test]
    async fn an_sdk_opens_every_client_together_and_needs_a_base_address() {
        let dispatcher = dispatcher();
        let Outcome::OpenedSdk(opened) = run(&dispatcher, 5, open_op(SDK, 1, Vec::new())).await
        else {
            panic!("the sdk did not open");
        };
        let names: Vec<_> = opened.clients.iter().map(|c| c.client.as_str()).collect();
        assert_eq!(names, SDK_CLIENTS);
        let widgets = opened.clients[1].id;
        let outcome = run(
            &dispatcher,
            6,
            call_op(widgets, named("__get_widget"), Vec::new()),
        )
        .await;
        assert!(matches!(outcome, Outcome::Error(_)), "{outcome:?}");
        let without = Op::Open(Box::new(pb::Open {
            client: SDK.to_owned(),
            host: 1,
            ..pb::Open::default()
        }));
        let Outcome::Error(refusal) = run(&dispatcher, 7, without).await else {
            panic!("the sdk opened without a base address");
        };
        assert!(
            refusal.message.contains("no page origin; pass baseUrl"),
            "{refusal:?}"
        );
        let Outcome::Crash(lost) = run(&dispatcher, 8, open_op(SDK, 9, Vec::new())).await else {
            panic!("the sdk opened without its host");
        };
        assert!(lost.message.contains("no host 9"));
    }

    #[tokio::test]
    async fn a_function_of_a_client_module_runs_with_no_client() {
        let dispatcher = dispatcher();
        let doubled = run(
            &dispatcher,
            7,
            call_op(0, "api_bones__digits__doubled", vec![0x08, 21]),
        )
        .await;
        assert!(
            matches!(&doubled, Outcome::Ok(bytes) if bytes[..] == [0x08, 42]),
            "{doubled:?}"
        );
    }

    #[tokio::test]
    async fn a_call_needs_the_client_type_of_its_export() {
        let dispatcher = dispatcher();
        let numbers = open(&dispatcher, "NumbersClient").await;
        let foreign = EXPORTS.iter().filter(|export| {
            !export.starts_with("api_bones__NumbersClient__")
                && !export.starts_with("api_bones__digits__")
        });
        for export in foreign {
            let Outcome::Crash(wrong) =
                run(&dispatcher, 8, call_op(numbers, export, Vec::new())).await
            else {
                panic!("{export} ran on a numbers client");
            };
            assert!(
                wrong.message.contains("is not an open"),
                "{}",
                wrong.message
            );
        }
        let Outcome::Crash(wrong) = run(
            &dispatcher,
            9,
            call_op(77, named("NumbersClient__list"), Vec::new()),
        )
        .await
        else {
            panic!("a list ran on a client that is not open");
        };
        assert!(wrong.message.contains("client 77"));
    }

    #[tokio::test]
    async fn the_object_exports_reach_the_transport_of_their_client() {
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        for export in [named("__open_view"), named("__remember_widget")] {
            let outcome = run(&dispatcher, 14, call_op(widgets, export, Vec::new())).await;
            assert!(
                matches!(outcome, Outcome::Error(_)),
                "{export}: {outcome:?}"
            );
        }
        let Outcome::Crash(wrong) = run(
            &dispatcher,
            15,
            call_op(widgets, named("__reload"), Vec::new()),
        )
        .await
        else {
            panic!("a reload ran on a widgets client");
        };
        assert!(
            wrong.message.contains("is not an open WidgetView"),
            "{}",
            wrong.message
        );
    }

    /// A call that names `objects` as the objects it takes.
    fn object_call_op(client: u64, export: &str, args: Vec<u8>, objects: Vec<u64>) -> Op {
        Op::Call(Box::new(pb::Call {
            client,
            export: export.to_owned(),
            args,
            objects,
            ..pb::Call::default()
        }))
    }

    /// Keeps a widgets client as if a call had returned it as an object, so
    /// the bookkeeping of objects runs without a server to open a view from.
    fn kept_as_object(dispatcher: &Dispatcher, widgets: u64) -> u64 {
        let client = locked(&dispatcher.clients)
            .get(&widgets)
            .cloned()
            .expect("an open client");
        let id = dispatcher.keep_client(client);
        locked(&dispatcher.objects).insert(id);
        id
    }

    #[tokio::test]
    async fn the_live_views_of_a_client_answer_as_a_wrapped_count() {
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let Outcome::Ok(count) = run(
            &dispatcher,
            50,
            call_op(widgets, named("__live_views"), Vec::new()),
        )
        .await
        else {
            panic!("no count");
        };
        assert_eq!(decode_wrapped::<u32>(&count).expect("a wrapped u32"), 0);
        let numbers = open(&dispatcher, "NumbersClient").await;
        let Outcome::Crash(wrong) = run(
            &dispatcher,
            51,
            call_op(numbers, named("__live_views"), Vec::new()),
        )
        .await
        else {
            panic!("a count ran on a numbers client");
        };
        assert!(wrong.message.contains("is not an open WidgetsClient"));
    }

    #[tokio::test]
    async fn the_exports_of_a_view_and_a_label_need_the_object_they_are_called_on() {
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        for (export, kind) in [
            (named("__name"), "WidgetView"),
            (named("__label"), "WidgetView"),
            (named("__kind_is"), "WidgetView"),
            (named("__reload"), "WidgetView"),
            (named("WidgetView__watch"), "WidgetView"),
            (named("__close_watches"), "WidgetView"),
            (named("__text"), "Label"),
        ] {
            for client in [widgets, 77] {
                let Outcome::Crash(wrong) =
                    run(&dispatcher, 52, call_op(client, export, Vec::new())).await
                else {
                    panic!("{export} ran on {client}");
                };
                assert!(
                    wrong.message.contains(&format!("is not an open {kind}")),
                    "{export}: {}",
                    wrong.message
                );
            }
        }
    }

    #[tokio::test]
    async fn two_widgets_are_compared_by_the_objects_the_call_carries() {
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let same = named("__same_widget");
        for objects in [vec![], vec![91], vec![91, 92]] {
            let Outcome::Crash(lost) = run(
                &dispatcher,
                53,
                object_call_op(widgets, same, Vec::new(), objects),
            )
            .await
            else {
                panic!("two widgets were compared without their objects");
            };
            assert!(
                lost.message.contains("no object argument 0"),
                "{}",
                lost.message
            );
        }
        // A client is no object: its id names no view either.
        let numbers = open(&dispatcher, "NumbersClient").await;
        let Outcome::Crash(lost) = run(
            &dispatcher,
            54,
            object_call_op(widgets, same, Vec::new(), vec![numbers, numbers]),
        )
        .await
        else {
            panic!("a client was compared as a view");
        };
        assert!(lost.message.contains("no object argument 0"));
        // An object that is no view is refused as a view.
        let other = kept_as_object(&dispatcher, widgets);
        let Outcome::Crash(lost) = run(
            &dispatcher,
            55,
            object_call_op(widgets, same, Vec::new(), vec![other, other]),
        )
        .await
        else {
            panic!("a widgets client was compared as a view");
        };
        assert!(lost.message.contains("is not an open WidgetView"));
    }

    #[tokio::test]
    async fn a_watch_of_a_view_through_a_client_needs_the_view_it_takes() {
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let watch = named("__watch_view");
        let other = kept_as_object(&dispatcher, widgets);
        for (objects, refusal) in [
            (vec![], "no object argument 0"),
            (vec![other], "is not an open WidgetView"),
        ] {
            let Outcome::Crash(lost) = run(
                &dispatcher,
                64,
                object_call_op(widgets, watch, Vec::new(), objects),
            )
            .await
            else {
                panic!("a view was watched without its view");
            };
            assert!(lost.message.contains(refusal), "{}", lost.message);
        }
    }

    #[tokio::test]
    async fn a_release_forgets_the_object_once_and_nothing_else() {
        use pb::handle_op::Kind;
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let object = kept_as_object(&dispatcher, widgets);
        let live = || locked(&dispatcher.clients).contains_key(&object);
        assert!(live());
        let released = run(&dispatcher, 56, handle_op(object, Kind::KIND_RELEASE, 0)).await;
        assert!(matches!(released, Outcome::Unit(_)), "{released:?}");
        assert!(!live());
        assert!(!locked(&dispatcher.objects).contains(&object));
        let again = run(&dispatcher, 57, handle_op(object, Kind::KIND_RELEASE, 0)).await;
        assert!(matches!(again, Outcome::Unit(_)), "{again:?}");
        let unknown = run(&dispatcher, 58, handle_op(4242, Kind::KIND_RELEASE, 0)).await;
        assert!(matches!(unknown, Outcome::Unit(_)), "{unknown:?}");
        // A client is no object: releasing its id leaves it open.
        let kept = run(&dispatcher, 59, handle_op(widgets, Kind::KIND_RELEASE, 0)).await;
        assert!(matches!(kept, Outcome::Unit(_)), "{kept:?}");
        let still = run(
            &dispatcher,
            60,
            call_op(widgets, named("__live_views"), Vec::new()),
        )
        .await;
        assert!(matches!(still, Outcome::Ok(_)), "{still:?}");
    }

    #[tokio::test]
    async fn a_drop_of_an_id_that_is_no_handle_forgets_it() {
        use pb::handle_op::Kind;
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let object = kept_as_object(&dispatcher, widgets);
        unit_of(run(&dispatcher, 70, handle_op(object, Kind::KIND_DROP, 0)).await);
        assert!(!locked(&dispatcher.clients).contains_key(&object));
        assert!(!locked(&dispatcher.objects).contains(&object));
        assert!(locked(&dispatcher.clients).contains_key(&widgets));
        unit_of(run(&dispatcher, 71, handle_op(widgets, Kind::KIND_DROP, 0)).await);
        assert!(!locked(&dispatcher.clients).contains_key(&widgets));
        unit_of(run(&dispatcher, 72, handle_op(widgets, Kind::KIND_DROP, 0)).await);
    }

    #[tokio::test]
    async fn a_collection_with_objects_forgets_every_object_and_no_client() {
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let first = kept_as_object(&dispatcher, widgets);
        let second = kept_as_object(&dispatcher, widgets);
        let plain = run(&dispatcher, 61, Op::Gc(Box::default())).await;
        assert!(matches!(plain, Outcome::Unit(_)), "{plain:?}");
        assert!(locked(&dispatcher.clients).contains_key(&first));
        let collected = Op::Gc(Box::new(pb::Gc {
            objects: true,
            ..pb::Gc::default()
        }));
        let forgotten = run(&dispatcher, 62, collected).await;
        assert!(matches!(forgotten, Outcome::Unit(_)), "{forgotten:?}");
        {
            let clients = locked(&dispatcher.clients);
            assert!(!clients.contains_key(&first));
            assert!(!clients.contains_key(&second));
            assert!(clients.contains_key(&widgets), "a client is no object");
        }
        assert!(locked(&dispatcher.objects).is_empty());
        let Outcome::Crash(gone) = run(
            &dispatcher,
            63,
            call_op(first, named("__live_views"), Vec::new()),
        )
        .await
        else {
            panic!("a forgotten object answered");
        };
        assert!(gone.message.contains(&format!("client {first}")));
    }

    #[tokio::test]
    async fn the_browser_session_client_is_no_part_of_this_lane() {
        let dispatcher = dispatcher();
        let Outcome::Unsupported(lacks) =
            run(&dispatcher, 16, open_op("SessionClient", 1, Vec::new())).await
        else {
            panic!("the session client opened in a lane that does not carry it");
        };
        assert_eq!(lacks.idiom, "open SessionClient");
        let carried: Vec<_> = EXPORTS
            .iter()
            .filter(|export| export.contains("__SessionClient__"))
            .collect();
        assert!(carried.is_empty(), "{carried:?}");
        assert!(!SDK_CLIENTS.contains(&"SessionClient"));
        let outcome = run(
            &dispatcher,
            17,
            call_op(0, "api_bones__SessionClient__who_am_i", Vec::new()),
        )
        .await;
        assert!(matches!(outcome, Outcome::Unsupported(_)), "{outcome:?}");
    }

    #[tokio::test]
    async fn an_unknown_export_is_unsupported_and_never_skipped() {
        let dispatcher = dispatcher();
        let Outcome::Unsupported(lacks) = run(
            &dispatcher,
            10,
            call_op(0, "api_bones__Canary__not_an_export", Vec::new()),
        )
        .await
        else {
            panic!("an unknown export was dispatched");
        };
        assert_eq!(lacks.idiom, "export api_bones__Canary__not_an_export");
    }

    #[tokio::test]
    async fn the_calls_that_reach_a_server_fail_with_the_transport_error() {
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let events = open(&dispatcher, "EventsClient").await;
        let get = run(
            &dispatcher,
            11,
            call_op(widgets, named("__get_widget"), Vec::new()),
        )
        .await;
        assert!(matches!(get, Outcome::Error(_)), "{get:?}");
        // A stream opens as a handle; its first read carries the failure.
        let watch = handle_of(
            run(
                &dispatcher,
                12,
                call_op(events, named("EventsClient__watch"), Vec::new()),
            )
            .await,
        );
        let next = handle_op(watch, pb::handle_op::Kind::KIND_NEXT, 0);
        let read = run(&dispatcher, 13, next).await;
        assert!(matches!(read, Outcome::Error(_)), "{read:?}");
    }

    #[tokio::test]
    async fn a_list_is_a_handle_that_reads_cancels_and_drops() {
        use pb::handle_op::Kind;
        let dispatcher = dispatcher();
        let numbers = open(&dispatcher, "NumbersClient").await;
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let ctx = pb::CallCtx {
            traceparent: "00-trace".to_owned(),
            tracestate: "k=v".to_owned(),
            prefetch: Some(1),
            ..pb::CallCtx::default()
        };
        let with_ctx = Op::Call(Box::new(pb::Call {
            client: numbers,
            export: named("NumbersClient__list").to_owned(),
            ctx: Some(ctx).into(),
            ..pb::Call::default()
        }));
        let numbers_list = handle_of(run(&dispatcher, 12, with_ctx).await);
        let parts = handle_of(
            run(
                &dispatcher,
                13,
                call_op(widgets, named("__list_widget_parts"), Vec::new()),
            )
            .await,
        );
        assert_ne!(numbers_list, parts);
        let read = run(&dispatcher, 14, handle_op(numbers_list, Kind::KIND_NEXT, 0)).await;
        assert!(matches!(read, Outcome::Error(_)), "{read:?}");
        unit_of(run(&dispatcher, 15, handle_op(parts, Kind::KIND_PREFETCH, 3)).await);
        unit_of(run(&dispatcher, 16, handle_op(parts, Kind::KIND_PREFETCH, 9000)).await);
        let span = run(&dispatcher, 17, handle_op(parts, Kind::KIND_SPAN, 0)).await;
        assert!(matches!(span, Outcome::Span(_)), "{span:?}");
        unit_of(run(&dispatcher, 18, handle_op(parts, Kind::KIND_CANCEL, 0)).await);
        let first = run(&dispatcher, 40, handle_op(parts, Kind::KIND_FIRST_PAGE, 0)).await;
        assert!(matches!(first, Outcome::Error(_)), "{first:?}");
        let Outcome::Item(read) = run(&dispatcher, 19, handle_op(parts, Kind::KIND_NEXT, 0)).await
        else {
            panic!("a canceled list did not end");
        };
        assert!(read.value.is_none());
        unit_of(run(&dispatcher, 20, handle_op(parts, Kind::KIND_DROP, 0)).await);
        unit_of(run(&dispatcher, 21, handle_op(parts, Kind::KIND_DROP, 0)).await);
        let Outcome::Crash(gone) = run(&dispatcher, 22, handle_op(parts, Kind::KIND_NEXT, 0)).await
        else {
            panic!("a dropped handle was read");
        };
        assert!(gone.message.contains(&format!("handle {parts}")));
    }

    #[tokio::test]
    async fn a_batch_is_a_handle_of_items() {
        use pb::handle_op::Kind;
        let dispatcher = dispatcher();
        let widgets = open(&dispatcher, "WidgetsClient").await;
        let batch = handle_of(
            run(
                &dispatcher,
                23,
                call_op(widgets, named("__batch_get_widgets"), Vec::new()),
            )
            .await,
        );
        let prefetch = run(&dispatcher, 24, handle_op(batch, Kind::KIND_PREFETCH, 1)).await;
        let Outcome::Unsupported(lacks) = prefetch else {
            panic!("a batch took a prefetch: {prefetch:?}");
        };
        assert!(lacks.idiom.contains("prefetch"));
        let first = run(&dispatcher, 41, handle_op(batch, Kind::KIND_FIRST_PAGE, 0)).await;
        let Outcome::Unsupported(lacks) = first else {
            panic!("a batch gave a first page: {first:?}");
        };
        assert!(lacks.idiom.contains("first page"));
        let span = run(&dispatcher, 25, handle_op(batch, Kind::KIND_SPAN, 0)).await;
        assert!(matches!(span, Outcome::Span(_)), "{span:?}");
        let cancel = run(&dispatcher, 26, handle_op(batch, Kind::KIND_CANCEL, 0)).await;
        assert!(matches!(cancel, Outcome::Unit(_)), "{cancel:?}");
        let Outcome::Item(read) = run(&dispatcher, 27, handle_op(batch, Kind::KIND_NEXT, 0)).await
        else {
            panic!("a canceled batch did not end");
        };
        assert!(read.value.is_none());
        let unspecified = run(&dispatcher, 28, handle_op(batch, Kind::KIND_UNSPECIFIED, 0)).await;
        assert!(
            matches!(unspecified, Outcome::Unsupported(_)),
            "{unspecified:?}"
        );
    }

    #[tokio::test]
    async fn a_collection_and_a_malformed_command_are_answered() {
        let dispatcher = dispatcher();
        let gc = run(&dispatcher, 29, Op::Gc(Box::default())).await;
        assert!(matches!(gc, Outcome::Unit(_)));
        let reset = run(&dispatcher, 130, Op::Reset(Box::default())).await;
        assert!(matches!(reset, Outcome::Unit(_)));
        let catalog = run(&dispatcher, 131, Op::Catalog(Box::default())).await;
        let Outcome::Unsupported(lacks) = catalog else {
            panic!("a catalog command is unsupported: {catalog:?}");
        };
        assert_eq!(lacks.idiom, "catalog");
        let finish = run(&dispatcher, 30, Op::Finish(Box::default())).await;
        assert!(matches!(finish, Outcome::Crash(_)));
        let report = dispatcher
            .dispatch(pb::Command {
                id: 31,
                ..pb::Command::default()
            })
            .await;
        assert!(matches!(report.outcome, Some(Outcome::Crash(_))));
    }

    #[test]
    fn a_result_crosses_as_the_bytes_the_export_produced() {
        assert!(matches!(answer(Ok(vec![1])), Outcome::Ok(bytes) if bytes == [1]));
        let sent = CallError {
            code: "ABC".to_owned(),
            ..CallError::default()
        };
        // Field 1, `code`, of three bytes.
        let bytes = [&[0x0a, 3][..], b"ABC"].concat();
        let refused = || FfiError::Call {
            bytes: bytes.clone(),
        };
        assert!(matches!(answer(Err(refused())), Outcome::Error(failure) if *failure == sent));
        assert!(matches!(item(Err(refused())), Outcome::Error(failure) if *failure == sent));
        let unreadable = FfiError::Call {
            bytes: vec![0xff, 0xff],
        };
        let Outcome::Crash(lost) = answer(Err(unreadable)) else {
            panic!("bytes that are no call error crossed");
        };
        assert!(lost.message.contains("the call error does not decode"));
        let Outcome::Item(read) = item(Ok(Some(vec![5]))) else {
            panic!("no item");
        };
        assert_eq!(read.value, Some(vec![5]));
        let Outcome::Item(end) = item(Ok(None)) else {
            panic!("no item");
        };
        assert!(end.value.is_none());
    }

    #[test]
    fn a_context_crosses_with_its_choices_and_defaults_to_none() {
        assert_eq!(call_ctx(None), FfiCallCtx::default());
        let wire = pb::CallCtx {
            traceparent: "00-t".to_owned(),
            tracestate: String::new(),
            baggage: "user=ada".to_owned(),
            prefetch: Some(300),
            ..pb::CallCtx::default()
        };
        assert_eq!(
            call_ctx(Some(&wire)),
            FfiCallCtx {
                traceparent: Some("00-t".to_owned()),
                tracestate: None,
                baggage: Some("user=ada".to_owned()),
                prefetch: Some(u8::MAX),
            }
        );
        let plain = call_ctx(Some(&pb::CallCtx::default()));
        assert_eq!(plain, FfiCallCtx::default());
    }

    #[tokio::test]
    async fn abandoning_a_command_that_already_ended_answers_a_unit() {
        let core = core();
        let pumped = tokio::spawn(pump(Arc::clone(&core), Dispatcher::over(&core)));
        core.ready().await.expect("the lane said hello");
        let report = core
            .send(Op::Abandon(Box::new(pb::Abandon {
                command: 99,
                ..pb::Abandon::default()
            })))
            .await
            .expect("answered");
        assert!(matches!(report.outcome, Some(Outcome::Unit(_))));
        core.finish(0);
        assert_eq!(pumped.await.expect("pumped"), 0);
    }

    #[test]
    fn the_hello_names_the_lane_its_exports_and_every_idiom() {
        let report = api_bones_sdk_testkit::wire::decode_report(&hello()).expect("decodes");
        let Some(Outcome::Hello(hello)) = report.outcome else {
            panic!("no hello");
        };
        assert_eq!(hello.lane, "ffi");
        assert_eq!(hello.exports, EXPORTS);
        assert_eq!(hello.idioms, IDIOMS);
        assert_eq!(hello.package, "api-bones-sdk-lane");
    }

    fn core() -> Arc<Core> {
        Core::new(Contract::new(
            EXPORTS.iter().map(|export| (*export, Shape::Await)),
        ))
    }

    #[tokio::test]
    async fn the_pump_answers_every_command_and_ends_with_the_exit_code_of_the_finish() {
        let core = core();
        let pumped = tokio::spawn(pump(Arc::clone(&core), Dispatcher::over(&core)));
        core.ready().await.expect("the lane said hello");
        let report = core.send(Op::Gc(Box::default())).await.expect("answered");
        assert!(matches!(report.outcome, Some(Outcome::Unit(_))));
        let report = core
            .send(open_op("NumbersClient", 5, Vec::new()))
            .await
            .expect("answered");
        let Some(Outcome::Crash(lost)) = report.outcome else {
            panic!("no crash");
        };
        assert!(lost.message.contains("no host 5"));
        core.finish(7);
        assert_eq!(pumped.await.expect("the pump ended"), 7);
    }

    #[tokio::test]
    async fn a_run_the_harness_ended_returns_the_exit_code_it_chose() {
        let core = core();
        let pumped = tokio::spawn(pump(Arc::clone(&core), Dispatcher::over(&core)));
        core.ready().await.expect("the lane said hello");
        core.end(2, "ended by the test");
        assert_eq!(pumped.await.expect("the pump ended"), 2);
    }

    /// A foreign turn that is handed `commands` one after the other.
    fn scripted(
        commands: Vec<Vec<u8>>,
    ) -> impl Fn(Vec<u8>) -> std::future::Ready<Option<Vec<u8>>> + Clone {
        let queue = Arc::new(Mutex::new(VecDeque::from(commands)));
        move |report| {
            let decoded = api_bones_sdk_testkit::wire::decode_report(&report).expect("a report");
            let next = match decoded.outcome {
                Some(Outcome::Hello(_) | Outcome::Pull(_)) => locked(&queue).pop_front(),
                _ => None,
            };
            std::future::ready(next)
        }
    }

    #[tokio::test]
    async fn a_pump_whose_commands_end_without_a_finish_is_red() {
        let gc = encode_command(1, Op::Gc(Box::default()));
        let code = drive(scripted(vec![gc]), dispatcher()).await;
        assert_eq!(code, 1);
    }

    #[tokio::test]
    async fn a_pump_that_cannot_read_a_command_ends_red() {
        let code = drive(scripted(vec![vec![0xff, 0xff]]), dispatcher()).await;
        assert_eq!(code, 2);
    }
}

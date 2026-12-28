// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The direct backend: runs the ops against the idiomatic Layer 2 clients of
//! the test service, in this process, against a real server on loopback.
//!
//! It is the oracle: the only backend whose outcomes may be written as a
//! golden, so every other backend is held to what the Rust SDK itself did.
//! Nothing here invents an answer: an op the SDK refuses is a refusal, and an
//! op this backend cannot run is refused as an invalid argument.

use api_bones_transport::identity::WORKLOAD_API_SOCKET;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_page::{Page, RevisionCache};
use api_bones_sdk::__private::encode_call_error;
use api_bones_sdk::call::CallEnv;
use api_bones_sdk::lane::{Batch, CatalogOp, LaneValue, ListCall, Stream};
use api_bones_sdk::{
    CallCtx, Error, PageKind, SpanEnd, SpanSink, SpanStart, SpanStarted, SpanStatus, Traceparent,
    Tracer,
};
use api_bones_test_service_l2::{
    EightFields, EventsClientProxy, LabelProxy, Number, NumbersClientProxy, NumbersOptions, Tick,
    Widget, WidgetPart, WidgetViewProxy, WidgetsClientProxy, digits_proxy,
};
use async_trait::async_trait;
use connectrpc::ConnectError;
use serde_json::{Value, json};

use super::formatted::{formatted_in, formatted_of, rendering};
use super::outcome::{Outcome, PageOut, Refusal};
use super::{Backend, HostSeen, SpanRecord};
use api_bones_sdk_testkit::catalog::loads_before_render;
use api_bones_sdk_testkit::golden::{Mode, RECORDER};
use api_bones_sdk_testkit::program::{
    Base, By, Client, FLEET_HTTP, FLEET_HTTPS, NUMBER_ITEM, Op, OpId, ScenarioProgram, SourceMode,
    SyncFn, WIDGET_PART_ITEM,
};
use api_bones_sdk_testkit::wire::pb;
use buffa::Message as _;

/// The members of the surface under test and the kind each has.
const SURFACE: [(&str, &str); 9] = [
    ("get_widget", "suspend"),
    ("list_widget_parts", "list"),
    ("batch_get_widgets", "batch"),
    ("list", "list"),
    ("watch", "stream"),
    ("clamp", "sync"),
    ("echo_fields", "sync"),
    ("MAX_PAGE_SIZE", "sync"),
    ("doubled", "sync"),
];

/// The locales a refusal is formatted in.
const LOCALES: [&str; 2] = ["en", "fr"];

/// What the credential source answers when a server refused its credential
/// and the core asks it to refresh.
#[derive(Debug, Clone, Default)]
enum OnRefresh {
    /// The same caller with a renewed `authorization`.
    #[default]
    Renew,
    /// The credential answered last still stands.
    Unchanged,
    /// Another caller.
    Another(Identity),
}

/// The caller as the host kit models it: its credential source, the counters
/// of what the host was told and asked, and the spans its tracer recorded.
#[derive(Default)]
struct Host {
    credential: Mutex<Credential>,
    anonymous: AtomicBool,
    delay_ms: AtomicU64,
    /// Whether the credential source answers nothing. One that rejects, one
    /// that cannot answer and one signed out are the same failure to the core.
    down: AtomicBool,
    trace: Mutex<Option<String>>,
    /// The `baggage` text the caller's calls carry.
    baggage: Mutex<Option<String>>,
    /// The header the source answers beside its own.
    extra_header: Mutex<Option<String>>,
    span_texts: Mutex<Vec<String>>,
    on_refresh: Mutex<OnRefresh>,
    change_before_send: Mutex<Option<Identity>>,
    silent: AtomicBool,
    reads: AtomicU64,
    refreshed: AtomicU64,
    told: AtomicU64,
    spans: Mutex<Vec<SpanRecord>>,
    /// Every answered ask of the credential source, in order, as
    /// `(refresh, the authorization answered, ms from the first ask to this
    /// one's start, ms from the first ask to this one's answer)`.
    asks: Mutex<Vec<(bool, String, u128, u128)>>,
    first_ask: OnceLock<Instant>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    /// What the credential source answers to one read, kept in `asks` with
    /// the times the read began and was answered, from the first read.
    async fn read(&self, ask: CredentialAsk) -> Result<Credential, ConnectError> {
        let first = *self.first_ask.get_or_init(Instant::now);
        let asked = first.elapsed().as_millis();
        let mut answered = self.answer(ask).await?;
        if let Some(name) = locked(&self.extra_header).clone() {
            answered
                .headers
                .push((name, b"from-the-credential".to_vec()));
        }
        let bearer = answered
            .headers
            .iter()
            .find(|(name, _)| name == "authorization")
            .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
            .unwrap_or_default();
        let at = first.elapsed().as_millis();
        locked(&self.asks).push((ask.refresh, bearer, asked, at));
        Ok(answered)
    }

    /// The asks of the credential source as
    /// `refresh=<bool> bearer=<bearer> asked=<ms>ms answered=<ms>ms`.
    fn asked(&self) -> Vec<String> {
        locked(&self.asks)
            .iter()
            .map(|(refresh, bearer, asked, answered)| {
                format!("refresh={refresh} bearer={bearer:?} asked={asked}ms answered={answered}ms")
            })
            .collect()
    }

    async fn answer(&self, ask: CredentialAsk) -> Result<Credential, ConnectError> {
        let delay = self.delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        if self.down.load(Ordering::SeqCst) {
            return Err(ConnectError::unavailable("the credential source is down"));
        }
        if ask.refresh {
            return Ok(self.renewed());
        }
        let read = self.reads.fetch_add(1, Ordering::SeqCst);
        let mut credential = locked(&self.credential).clone();
        if read >= 1
            && let Some(identity) = locked(&self.change_before_send).clone()
        {
            credential.identity = identity;
        }
        Ok(credential)
    }

    /// The credential after the core asked the source to refresh.
    fn renewed(&self) -> Credential {
        self.refreshed.fetch_add(1, Ordering::SeqCst);
        let mut credential = locked(&self.credential);
        match locked(&self.on_refresh).clone() {
            OnRefresh::Unchanged => return credential.clone(),
            OnRefresh::Renew => {}
            OnRefresh::Another(identity) => credential.identity = identity,
        }
        credential.headers = vec![("authorization".to_owned(), b"Bearer refreshed".to_vec())];
        credential.clone()
    }

    /// Switches the caller and signs it in.
    fn sign_in(&self, subject: &str, org: &str, bearer: Option<&str>) {
        let bearer = bearer.map_or_else(|| format!("Bearer bones:{subject}:{org}"), str::to_owned);
        *locked(&self.credential) = Credential {
            identity: Identity {
                subject: subject.to_owned(),
                org: org.to_owned(),
            },
            headers: vec![("authorization".to_owned(), bearer.into_bytes())],
        };
        self.down.store(false, Ordering::SeqCst);
        *locked(&self.change_before_send) = None;
    }

    /// Sets what the credential source does from now on.
    fn set_source(&self, mode: &SourceMode) {
        match mode {
            SourceMode::AnswersAfter { ms } => self.delay_ms.store(*ms, Ordering::SeqCst),
            SourceMode::Rejects | SourceMode::CannotAnswer | SourceMode::SignOut => {
                self.down.store(true, Ordering::SeqCst);
            }
            SourceMode::RefreshSame => *locked(&self.on_refresh) = OnRefresh::Unchanged,
            SourceMode::RefreshTo { subject, org } => {
                *locked(&self.on_refresh) = OnRefresh::Another(Identity {
                    subject: subject.clone(),
                    org: org.clone(),
                });
            }
            SourceMode::AnswersWithHeader { name } => {
                *locked(&self.extra_header) = Some(name.clone());
            }
            SourceMode::ChangesBeforeSend { subject, org } => {
                *locked(&self.change_before_send) = Some(Identity {
                    subject: subject.clone(),
                    org: org.clone(),
                });
            }
        }
    }

    /// Forgets the counters and the spans recorded so far.
    fn forget(&self) {
        self.reads.store(0, Ordering::SeqCst);
        self.told.store(0, Ordering::SeqCst);
        self.refreshed.store(0, Ordering::SeqCst);
        locked(&self.spans).clear();
        locked(&self.span_texts).clear();
        locked(&self.asks).clear();
    }
}

/// The caller's tracer sink: records every span the core opens and ends.
struct Recorder(Arc<Host>);

impl SpanSink for Recorder {
    fn start(&self, span: &SpanStart) -> SpanStarted {
        if self.0.silent.load(Ordering::SeqCst) {
            return SpanStarted::default();
        }
        let parent = span.parent.as_deref().and_then(Traceparent::parse);
        let Ok(minted) = Traceparent::mint(parent.as_ref()) else {
            return SpanStarted::default();
        };
        let traceparent = minted.to_string();
        locked(&self.0.span_texts).push(format!("{span:?}"));
        locked(&self.0.spans).push(SpanRecord {
            name: span.name.clone(),
            status: None,
            parent: span.parent.clone(),
            traceparent: traceparent.clone(),
        });
        SpanStarted::recording(traceparent)
    }

    fn end(&self, end: &SpanEnd) {
        locked(&self.0.span_texts).push(format!("{end:?}"));
        let status = match end.status {
            SpanStatus::Ok => "ok",
            SpanStatus::Error => "error",
            SpanStatus::Unset => "unset",
        };
        if let Some(record) = locked(&self.0.spans)
            .iter_mut()
            .find(|r| r.traceparent == end.traceparent)
        {
            record.status = Some(status.to_owned());
        }
    }
}

/// The clients of the test service, opened from one caller's env. They are the
/// lane proxies, so each call crosses the installed lane and runs on the real
/// client where none is installed.
#[derive(Clone, Default)]
struct Sdk {
    numbers: Option<NumbersClientProxy>,
    widgets: Option<WidgetsClientProxy>,
    events: Option<EventsClientProxy>,
}

impl Sdk {
    fn numbers(&self) -> Result<&NumbersClientProxy, Error> {
        self.numbers.as_ref().ok_or_else(|| unopened("numbers"))
    }

    fn widgets(&self) -> Result<&WidgetsClientProxy, Error> {
        self.widgets.as_ref().ok_or_else(|| unopened("widgets"))
    }

    fn events(&self) -> Result<&EventsClientProxy, Error> {
        self.events.as_ref().ok_or_else(|| unopened("events"))
    }
}

/// The refusal of a call to a client that was not opened.
fn unopened(client: &str) -> Error {
    Error::invalid_argument(format!("the {client} client was not opened"))
}

/// A list the backend holds: the two lists of the test service.
#[derive(Clone)]
enum Pages {
    Numbers(Arc<ListCall<Number>>),
    Parts(Arc<ListCall<WidgetPart>>),
}

/// What the interpreter opened and may read again.
#[derive(Clone)]
enum Held {
    List(Pages),
    Batch(Arc<Batch<Widget>>),
    Watch(Arc<Stream<Tick>>),
    /// A view, as one strong reference like a host's handle.
    View(Arc<WidgetViewProxy>),
    Label(Arc<LabelProxy>),
    /// An open the constructors refused. The refusal is the outcome of the
    /// first call on that SDK, where the contract names it.
    Refused(Error),
}

/// A number, as the field of it a program judges it by.
fn number_json(number: &Number) -> Value {
    NUMBER_ITEM.judged(&json!({"value": number.value}))
}

/// A widget part, as the field of it a program judges it by.
fn part_json(part: &WidgetPart) -> Value {
    WIDGET_PART_ITEM.judged(&json!({"name": part.name}))
}

/// One page, projected.
fn page_out<T>(page: &Page<T>, item: fn(&T) -> Value) -> PageOut {
    PageOut {
        items: page.items.iter().map(item).collect(),
        has_next: page.has_next,
        from_cache: page.from_cache,
        revision: !page.revision.is_empty(),
    }
}

impl Pages {
    async fn next(&self) -> Result<Option<PageOut>, Error> {
        Ok(match self {
            Self::Numbers(list) => list.next().await?.map(|p| page_out(&p, number_json)),
            Self::Parts(list) => list.next().await?.map(|p| page_out(&p, part_json)),
        })
    }

    async fn first_page(&self) -> Result<PageOut, Error> {
        Ok(match self {
            Self::Numbers(list) => page_out(&list.first_page().await?, number_json),
            Self::Parts(list) => page_out(&list.first_page().await?, part_json),
        })
    }

    fn cancel(&self) {
        match self {
            Self::Numbers(list) => list.cancel(),
            Self::Parts(list) => list.cancel(),
        }
    }

    fn set_prefetch(&self, pages: u8) {
        match self {
            Self::Numbers(list) => list.set_prefetch(pages),
            Self::Parts(list) => list.set_prefetch(pages),
        }
    }

    fn set_resume_at(&self, cursor: String) {
        match self {
            Self::Numbers(list) => list.set_resume_at(cursor),
            Self::Parts(list) => list.set_resume_at(cursor),
        }
    }

    fn span(&self) -> Option<String> {
        match self {
            Self::Numbers(list) => list.span(),
            Self::Parts(list) => list.span(),
        }
    }
}

/// The name a refusal gives the kind of a page failure.
fn page_kind_name(kind: PageKind) -> &'static str {
    match kind {
        PageKind::CursorInvalid => "cursor_invalid",
        PageKind::CursorExpired => "cursor_expired",
        PageKind::CursorQueryMismatch => "cursor_query_mismatch",
        PageKind::Rpc => "rpc",
    }
}

/// A refusal of the SDK, in the neutral shape. A refusal is retryable when the
/// server was unavailable or throttling.
fn refusal_of(error: &Error) -> Refusal {
    let page = error.page();
    let wait_ms = error
        .retry_after()
        .map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
    let connect = error.connect_code.as_wire();
    Refusal {
        class: if page.is_some() { "page" } else { "call" }.to_owned(),
        code: error.code.clone(),
        platform: error.platform.clone(),
        connect: connect.to_owned(),
        emitter: error.emitter.clone(),
        page_kind: page.map(|p| page_kind_name(p.kind).to_owned()),
        delivered_pages: page.map(|p| u64::from(p.delivered_pages)),
        delivered_items: page.map(|p| p.delivered_items),
        violations: crate::formatted::violations_of(error),
        retryable: error.retryable(),
        wait_ms,
        message: error.message.clone(),
        formatted: Value::Object(
            LOCALES
                .iter()
                .map(|locale| {
                    (
                        (*locale).to_owned(),
                        formatted_in(encode_call_error(error), locale, None),
                    )
                })
                .collect(),
        ),
    }
}

fn refused(error: &Error) -> Outcome {
    Outcome::Refused {
        refusal: refusal_of(error),
    }
}

/// The widget, as the message the contract names.
fn widget_value(widget: &Widget) -> Outcome {
    Outcome::Value {
        message: "contract.v1.Widget".to_owned(),
        fields: json!({"id": widget.id, "name": widget.name, "kind": widget.kind}),
    }
}

/// The text argument `key` of a call.
fn text(args: &Value, key: &str) -> Result<String, Error> {
    args[key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::invalid_argument(format!("the argument `{key}` is not text")))
}

/// The unsigned 32-bit argument `key` of a call.
fn number(args: &Value, key: &str) -> Result<u32, Error> {
    args[key]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| Error::invalid_argument(format!("the argument `{key}` is not a u32")))
}

/// A 64-bit argument, given as a number or as the text of one.
fn wide<T: std::str::FromStr>(args: &Value, key: &str) -> Result<T, Error> {
    let given = match &args[key] {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    given.parse().map_err(|_| {
        Error::invalid_argument(format!("the argument `{key}` is not a 64-bit number"))
    })
}

/// The eight fields a caller named.
fn eight_fields(args: &Value) -> Result<EightFields, Error> {
    Ok(EightFields {
        name: text(args, "name")?,
        quantity: number(args, "quantity")?,
        active: args["active"].as_bool().unwrap_or_default(),
        ratio: args["ratio"].as_f64().unwrap_or_default(),
        offset: wide(args, "offset")?,
        note: text(args, "note")?,
        limit: args["limit"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| Error::invalid_argument("the argument `limit` is not an i32"))?,
        serial: wide(args, "serial")?,
        ..EightFields::default()
    })
}

/// The eight fields as the message the contract names: 64-bit values as text.
fn eight_fields_value(fields: &EightFields) -> Outcome {
    Outcome::Value {
        message: "contract.sdk.v1.EightFields".to_owned(),
        fields: json!({
            "name": fields.name,
            "quantity": fields.quantity,
            "active": fields.active,
            "ratio": fields.ratio,
            "offset": fields.offset.to_string(),
            "note": fields.note,
            "limit": fields.limit,
            "serial": fields.serial.to_string(),
        }),
    }
}

/// A static export of the SDK.
fn sync(function: SyncFn, args: &Value) -> Result<Outcome, Error> {
    Ok(match function {
        SyncFn::Clamp => Outcome::Static {
            value: json!(NumbersClientProxy::clamp(
                number(args, "value")?,
                number(args, "low")?,
                number(args, "high")?
            )),
        },
        SyncFn::EchoFields => {
            eight_fields_value(&NumbersClientProxy::echo_fields(eight_fields(args)?))
        }
        SyncFn::MaxPageSize => Outcome::Static {
            value: json!(NumbersClientProxy::max_page_size()),
        },
        SyncFn::Doubled => Outcome::Static {
            value: json!(digits_proxy::doubled(number(args, "value")?)?),
        },
    })
}

/// `future` as the caller inside the trace `traceparent`, when it names one.
async fn in_trace<F: Future>(traceparent: Option<&str>, future: F) -> F::Output {
    match traceparent {
        Some(traceparent) => {
            let ctx = CallCtx {
                traceparent: Some(traceparent.to_owned()),
                ..CallCtx::current()
            };
            CallCtx::scope(ctx, future).await
        }
        None => future.await,
    }
}

/// One unary call of the surface.
async fn unary(sdk: Sdk, client: Client, method: String, args: Value) -> Result<Outcome, Error> {
    match (client, method.as_str()) {
        (Client::Widgets, "get_widget") => {
            let widget = Box::pin(sdk.widgets()?.get_widget(text(&args, "id")?)).await?;
            Ok(widget_value(&widget))
        }
        (Client::Widgets, "live_views") => Ok(Outcome::Static {
            value: json!(sdk.widgets()?.live_views()),
        }),
        _ => Err(Error::invalid_argument(format!(
            "`{method}` of {client:?} is not a unary call of the surface"
        ))),
    }
}

/// Reads a batch to its end: the per-id results, in request order.
async fn read_batch(batch: &Batch<Widget>) -> Result<Outcome, Error> {
    let mut of = Vec::new();
    while let Some(chunk) = batch.next().await? {
        of.extend(chunk.iter().map(|result| match result {
            Ok(widget) => widget_value(widget),
            Err(error) => refused(error),
        }));
    }
    Ok(Outcome::Values { of })
}

/// How long since `started`, in milliseconds.
fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Walks `pages` to its end, or leaves it after `leave_after` items. The Layer
/// 2 list is page-granular, so a walk by items reads the same pages and keeps
/// the items in order.
async fn walk(pages: &Pages, leave_after: Option<u32>) -> Outcome {
    let started = Instant::now();
    let limit = leave_after.map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    let (mut delivered, mut items) = (Vec::new(), Vec::new());
    let (mut over, mut refusal) = (false, None);
    while limit.is_none_or(|limit| items.len() < limit) {
        match pages.next().await {
            Ok(Some(page)) => {
                let room = limit.map_or(page.items.len(), |limit| limit - items.len());
                items.extend(page.items.iter().take(room).cloned());
                if page.items.len() <= room {
                    delivered.push(page);
                }
            }
            Ok(None) => {
                over = true;
                break;
            }
            Err(error) => {
                refusal = Some(refusal_of(&error));
                break;
            }
        }
    }
    if limit.is_some() {
        pages.cancel();
    }
    Outcome::Walk {
        pages: delivered,
        items,
        over,
        refusal,
        elapsed_ms: elapsed_ms(started),
    }
}

/// Collects the ticks of a watch to its end, or leaves it after `leave_after`.
async fn collect(watch: &Stream<Tick>, leave_after: Option<u32>) -> Outcome {
    let started = Instant::now();
    let limit = leave_after.map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    let (mut ticks, mut refusal) = (Vec::new(), None);
    while limit.is_none_or(|limit| ticks.len() < limit) {
        match watch.next().await {
            Ok(Some(tick)) => ticks.push(json!(tick.sequence)),
            Ok(None) => break,
            Err(error) => {
                refusal = Some(refusal_of(&error));
                break;
            }
        }
    }
    if limit.is_some() {
        watch.cancel();
    }
    Outcome::Ticks {
        ticks,
        refusal,
        elapsed_ms: elapsed_ms(started),
    }
}

/// The direct oracle: the idiomatic Layer 2 of the test service, called as a
/// Rust consumer calls it.
pub struct DirectBackend {
    base_url: String,
    alt_base_url: String,
    host: Arc<Host>,
    revisions: RevisionCache,
    sdks: Mutex<HashMap<OpId, Sdk>>,
    held: Mutex<HashMap<OpId, Held>>,
    /// What `SDK_CALL_GOLDEN` asked of the run.
    mode: Mode,
    /// Whether the program being run loads its locales with ops of its own.
    loads_itself: AtomicBool,
    /// Whether the program being run has loaded a locale with an op of its own.
    loaded: AtomicBool,
}

impl DirectBackend {
    /// A backend whose SDKs open against `base_url`, or `alt_base_url` when an
    /// op asks for the other address of the fixture. One backend is one
    /// caller: its credential source, tracer and revision cache are its own.
    #[must_use]
    pub fn new(base_url: impl Into<String>, alt_base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            alt_base_url: alt_base_url.into(),
            host: Arc::new(Host::default()),
            revisions: RevisionCache::default(),
            sdks: Mutex::new(HashMap::new()),
            held: Mutex::new(HashMap::new()),
            mode: Mode::from_env(),
            loads_itself: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
        }
    }

    /// What every call of the clients runs in: the caller's credential source,
    /// re-read before every send, and the tracer that records the spans.
    fn env(&self) -> CallEnv {
        let env = if self.host.anonymous.load(Ordering::SeqCst) {
            CallEnv::anonymous()
        } else {
            let host = Arc::clone(&self.host);
            CallEnv::new(move |ask: CredentialAsk| {
                let host = Arc::clone(&host);
                async move { host.read(ask).await }
            })
        };
        let told = Arc::clone(&self.host);
        env.with_tracer(Tracer::new(Arc::new(Recorder(Arc::clone(&self.host)))))
            .with_revision_cache(self.revisions.clone())
            .on_unauthenticated(Arc::new(move || {
                told.told.fetch_add(1, Ordering::SeqCst);
            }))
    }

    /// The trace a call runs in: the one it names, else the caller's own.
    fn trace_of(&self, named: Option<&str>) -> Option<String> {
        named
            .map(str::to_owned)
            .or_else(|| locked(&self.host.trace).clone())
    }

    fn sdk(&self, id: &str) -> Result<Sdk, Error> {
        if let Some(Held::Refused(error)) = locked(&self.held).get(id) {
            return Err(error.clone());
        }
        locked(&self.sdks)
            .get(id)
            .cloned()
            .ok_or_else(|| Error::invalid_argument(format!("`{id}` is not an open SDK")))
    }

    fn held(&self, id: &str) -> Result<Held, Error> {
        locked(&self.held)
            .get(id)
            .cloned()
            .ok_or_else(|| Error::invalid_argument(format!("`{id}` was never opened")))
    }

    fn pages(&self, id: &str) -> Result<Pages, Error> {
        match self.held(id)? {
            Held::List(pages) => Ok(pages),
            _ => Err(Error::invalid_argument(format!("`{id}` is not a list"))),
        }
    }

    /// The object `id` names, as one more strong reference. An object that was
    /// released, or never issued, is refused as a released handle; the clone
    /// keeps a method in flight whole when the caller lets go meanwhile.
    fn object(&self, id: &str) -> Result<Held, Error> {
        match locked(&self.held).get(id) {
            Some(held @ (Held::View(_) | Held::Label(_))) => Ok(held.clone()),
            Some(_) => Err(Error::invalid_argument(format!("`{id}` is not an object"))),
            None => Err(Error::handle_released()),
        }
    }

    fn keep(&self, id: &OpId, held: Held) -> Outcome {
        locked(&self.held).insert(id.clone(), held);
        Outcome::Opened
    }

    fn open(
        &self,
        id: &OpId,
        base: Base,
        default_page_size: Option<u32>,
    ) -> Result<Outcome, Error> {
        let url = self.url_of(base)?;
        Ok(self.hold_opened(id, self.open_clients(url, default_page_size)))
    }

    /// Opens the one client `client` at `base` and holds it as the SDK `id`.
    fn open_client(&self, id: &OpId, base: Base, client: Client) -> Result<Outcome, Error> {
        let url = self.url_of(base)?;
        Ok(self.hold_opened(id, self.open_one(url, client)))
    }

    fn url_of(&self, base: Base) -> Result<&str, Error> {
        let url = match base {
            Base::Server => Some(self.base_url.as_str()),
            Base::Alt => Some(self.alt_base_url.as_str()),
            Base::FleetHttp => Some(FLEET_HTTP),
            Base::FleetHttps => Some(FLEET_HTTPS),
            Base::None => None,
        };
        url.ok_or_else(|| Error::invalid_argument("no page origin; pass baseUrl"))
    }

    /// Keeps the SDK `id`, or the refusal its calls answer.
    fn hold_opened(&self, id: &OpId, opened: Result<Sdk, Error>) -> Outcome {
        match opened {
            Ok(sdk) => {
                locked(&self.held).remove(id);
                locked(&self.sdks).insert(id.clone(), sdk);
            }
            Err(error) => {
                locked(&self.sdks).remove(id);
                locked(&self.held).insert(id.clone(), Held::Refused(error));
            }
        }
        Outcome::Opened
    }

    fn open_one(&self, url: &str, client: Client) -> Result<Sdk, Error> {
        let env = self.env();
        let mut sdk = Sdk::default();
        match client {
            Client::Numbers => sdk.numbers = Some(NumbersClientProxy::new(url, env)?),
            Client::Widgets => sdk.widgets = Some(WidgetsClientProxy::new(url, env)?),
            Client::Events => sdk.events = Some(EventsClientProxy::new(url, env)?),
        }
        Ok(sdk)
    }

    /// The clients of the test service at `url`. The constructors refuse a
    /// base address the SDK may not call, here, at open.
    fn open_clients(&self, url: &str, default_page_size: Option<u32>) -> Result<Sdk, Error> {
        let env = self.env();
        let options = NumbersOptions {
            default_page_size,
            ..NumbersOptions::default()
        };
        let numbers = NumbersClientProxy::new(url, env.clone())?.with_options(
            &options,
            |client, options| {
                Ok::<_, Error>(client.with_default_page_size(options.default_page_size))
            },
        )?;
        let sdk = Sdk {
            numbers: Some(numbers),
            widgets: Some(WidgetsClientProxy::new(url, env.clone())?),
            events: Some(EventsClientProxy::new(url, env)?),
        };
        Ok(sdk)
    }

    async fn call(&self, op: &Op) -> Result<Outcome, Error> {
        match op {
            Op::Call {
                sdk,
                client,
                method,
                args,
                trace,
                ..
            } => {
                let sdk = self.sdk(sdk)?;
                let trace = self.trace_of(trace.as_deref());
                Box::pin(in_trace(
                    trace.as_deref(),
                    unary(sdk, *client, method.clone(), args.clone()),
                ))
                .await
            }
            _ => match op.fan_out() {
                Some((sdk, client, method, each)) => {
                    Box::pin(self.call_each(sdk, client, method, each)).await
                }
                None => Err(Error::invalid_argument("not a call")),
            },
        }
    }

    /// One concurrent call per entry of `each`, answered in the order of the entries.
    async fn call_each<'a>(
        &self,
        sdk: &str,
        client: Client,
        method: &str,
        each: impl IntoIterator<Item = &'a Value>,
    ) -> Result<Outcome, Error> {
        let sdk = self.sdk(sdk)?;
        let tasks: Vec<_> = each
            .into_iter()
            .map(|args| tokio::spawn(unary(sdk.clone(), client, method.to_owned(), args.clone())))
            .collect();
        let mut of = Vec::new();
        for task in tasks {
            of.push(match task.await {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(error)) => refused(&error),
                Err(crashed) => refused(&Error::internal(format!("the call crashed: {crashed}"))),
            });
        }
        Ok(Outcome::Values { of })
    }

    fn open_list(&self, op: &Op) -> Result<Outcome, Error> {
        let Op::ListOpen {
            id,
            sdk,
            client,
            method,
            args,
            page_size,
            prefetch,
            trace,
        } = op
        else {
            return Err(Error::invalid_argument("not a list"));
        };
        let sdk = self.sdk(sdk)?;
        let traceparent = self.trace_of(trace.as_deref());
        let ctx = CallCtx {
            traceparent,
            prefetch: *prefetch,
            ..CallCtx::current()
        };
        let pages = CallCtx::with(ctx, || match (client, method.as_str()) {
            (Client::Numbers, "list") => sdk
                .numbers()
                .map(|numbers| Pages::Numbers(Arc::new(numbers.list(*page_size)))),
            (Client::Widgets, "list_widget_parts") => sdk.widgets().and_then(|widgets| {
                let widget = text(args, "widget_id")?;
                Ok(Pages::Parts(Arc::new(
                    widgets.list_widget_parts(widget, *page_size),
                )))
            }),
            _ => Err(Error::invalid_argument(format!(
                "`{method}` of {client:?} is not a list of the surface"
            ))),
        })?;
        Ok(self.keep(id, Held::List(pages)))
    }

    async fn read_list(&self, op: &Op) -> Result<Outcome, Error> {
        Ok(match op {
            Op::ListNext { of, .. } => match self.pages(of)?.next().await? {
                Some(page) => Outcome::Page { page },
                None => Outcome::End,
            },
            Op::ListFirstPage { of, .. } => Outcome::Page {
                page: self.pages(of)?.first_page().await?,
            },
            Op::ListWithPrefetch { of, pages } => {
                self.pages(of)?.set_prefetch(*pages);
                Outcome::Unit
            }
            Op::ListResumeAt { of, cursor } => {
                self.pages(of)?.set_resume_at(cursor.clone());
                Outcome::Unit
            }
            Op::ListCancel { of } => {
                self.pages(of)?.cancel();
                Outcome::Unit
            }
            Op::ListSpan { of, .. } => Outcome::Span {
                traceparent: self.pages(of)?.span(),
            },
            Op::Walk {
                of, leave_after, ..
            } => walk(&self.pages(of)?, *leave_after).await,
            _ => return Err(Error::invalid_argument("not a list read")),
        })
    }

    async fn stream(&self, op: &Op) -> Result<Outcome, Error> {
        match op {
            Op::BatchOpen { id, sdk, ids } => {
                let batch = self.sdk(sdk)?.widgets()?.batch_get_widgets(ids.clone());
                Ok(self.keep(id, Held::Batch(Arc::new(batch))))
            }
            Op::BatchRead { of, .. } => match self.held(of)? {
                Held::Batch(batch) => read_batch(&batch).await,
                _ => Err(Error::invalid_argument(format!("`{of}` is not a batch"))),
            },
            Op::WatchOpen { id, sdk, ticks } => {
                let events = self.sdk(sdk)?.events()?.clone();
                let trace = self.trace_of(None);
                let watch = Box::pin(in_trace(trace.as_deref(), events.watch(*ticks))).await;
                Ok(self.keep(id, Held::Watch(Arc::new(watch))))
            }
            Op::WatchNext { of, .. } => match self.held(of)? {
                Held::Watch(watch) => Ok(match watch.next().await? {
                    Some(tick) => Outcome::Static {
                        value: json!(tick.sequence),
                    },
                    None => Outcome::End,
                }),
                _ => Err(Error::invalid_argument(format!("`{of}` is not a watch"))),
            },
            Op::WatchCollect {
                of, leave_after, ..
            } => match self.held(of)? {
                Held::Watch(watch) => Ok(collect(&watch, *leave_after).await),
                _ => Err(Error::invalid_argument(format!("`{of}` is not a watch"))),
            },
            _ => Err(Error::invalid_argument("not a batch or a watch")),
        }
    }

    /// An object op: opens, calls, derives from or releases an object.
    async fn object_op(&self, op: &Op) -> Result<Outcome, Error> {
        match op {
            Op::ObjectOpen {
                id,
                sdk,
                client,
                method,
                args,
                trace,
            } => {
                let sdk = self.sdk(sdk)?;
                let trace = self.trace_of(trace.as_deref());
                let view = match (client, method.as_str()) {
                    (Client::Widgets, "open_view") => {
                        Box::pin(in_trace(
                            trace.as_deref(),
                            sdk.widgets()?.open_view(text(args, "id")?),
                        ))
                        .await?
                    }
                    _ => {
                        return Err(Error::invalid_argument(format!(
                            "`{method}` of {client:?} does not open an object"
                        )));
                    }
                };
                Ok(self.keep(id, Held::View(Arc::new(view))))
            }
            Op::ObjectSub { id, of, method } => match (self.object(of)?, method.as_str()) {
                (Held::View(view), "label") => {
                    Ok(self.keep(id, Held::Label(Arc::new(view.label()))))
                }
                _ => Err(Error::invalid_argument(format!(
                    "`{method}` is not a sub-object of `{of}`"
                ))),
            },
            Op::ObjectPass {
                sdk,
                client,
                method,
                of,
                ..
            } => self.object_pass(sdk, *client, method, of),
            Op::ObjectRelease { of } => {
                // Releasing twice, or an object never issued, is a no-op.
                let released = locked(&self.held).remove(of);
                match released {
                    Some(Held::View(view)) => view.0.release(),
                    Some(Held::Label(label)) => label.0.release(),
                    _ => {}
                }
                Ok(Outcome::Unit)
            }
            Op::ObjectCollect => {
                // The lane lets go of its objects and collects before the
                // caller drops its own, so the collection frees them and not
                // the release a drop asks for.
                if let LaneValue::Error(error) = api_bones_sdk::lane::gc_objects().await {
                    return Err(error);
                }
                locked(&self.held)
                    .retain(|_, held| !matches!(held, Held::View(_) | Held::Label(_)));
                Ok(Outcome::Unit)
            }
            other => route_object_method!(
                self,
                other,
                Err(Error::invalid_argument("not an object op"))
            ),
        }
    }

    /// A method of a held object, or of the client an object is a handle of.
    async fn object_call(
        &self,
        id: &OpId,
        of: &str,
        method: &str,
        args: &Value,
    ) -> Result<Outcome, Error> {
        if locked(&self.sdks).contains_key(of) {
            let sdk = self.sdk(of)?;
            return unary(sdk, Client::Widgets, method.to_owned(), args.clone()).await;
        }
        match (self.object(of)?, method) {
            (Held::View(view), "name") => Ok(Outcome::Static {
                value: json!(view.name()),
            }),
            (Held::View(view), "kind_is") => Ok(Outcome::Static {
                value: json!(view.kind_is(text(args, "kind")?)),
            }),
            (Held::View(view), "reload") => {
                let trace = self.trace_of(None);
                let reloaded = Box::pin(in_trace(trace.as_deref(), view.reload())).await?;
                Ok(self.keep(id, Held::View(Arc::new(reloaded))))
            }
            (Held::View(view), "close_watches") => {
                view.close_watches();
                Ok(Outcome::Unit)
            }
            (Held::Label(label), "text") => Ok(Outcome::Static {
                value: json!(label.text()),
            }),
            _ => Err(Error::invalid_argument(format!(
                "`{method}` is not a method of `{of}`"
            ))),
        }
    }

    /// A method of a held object that opens a stream, kept under `id`.
    async fn object_stream(
        &self,
        id: &OpId,
        of: &str,
        method: &str,
        args: &Value,
    ) -> Result<Outcome, Error> {
        match (self.object(of)?, method) {
            (Held::View(view), "watch") => {
                let ticks = number(args, "ticks")?;
                let trace = self.trace_of(None);
                let watch = Box::pin(in_trace(trace.as_deref(), view.watch(ticks))).await;
                Ok(self.keep(id, Held::Watch(Arc::new(watch))))
            }
            _ => Err(Error::invalid_argument(format!(
                "`{method}` is not a stream of `{of}`"
            ))),
        }
    }

    /// An export of the widgets client that accepts a held view and opens a
    /// stream, kept under `id`.
    async fn pass_stream(
        &self,
        id: &OpId,
        sdk: &str,
        objects: &[OpId],
        method: &str,
        args: &Value,
    ) -> Result<Outcome, Error> {
        let sdk = self.sdk(sdk)?;
        let [object] = objects else {
            return Err(Error::invalid_argument("a stream takes one object"));
        };
        match (self.object(object)?, method) {
            (Held::View(view), "watch_view") => {
                let ticks = number(args, "ticks")?;
                let trace = self.trace_of(None);
                let watching = sdk.widgets()?.watch_view(&view, ticks);
                let watch = Box::pin(in_trace(trace.as_deref(), watching)).await;
                Ok(self.keep(id, Held::Watch(Arc::new(watch))))
            }
            _ => Err(Error::invalid_argument(format!(
                "`{method}` is not a stream taking `{object}`"
            ))),
        }
    }

    /// A call of a client that receives held objects as arguments.
    fn object_pass(
        &self,
        sdk: &str,
        client: Client,
        method: &str,
        of: &[String],
    ) -> Result<Outcome, Error> {
        let sdk = self.sdk(sdk)?;
        let [first, second] = of else {
            return Err(Error::invalid_argument("a pass takes two objects"));
        };
        match (client, method, self.object(first)?, self.object(second)?) {
            (Client::Widgets, "same_widget", Held::View(a), Held::View(b)) => Ok(Outcome::Static {
                value: json!(sdk.widgets()?.same_widget(&a, &b)),
            }),
            _ => Err(Error::invalid_argument(format!(
                "`{method}` of {client:?} does not take these objects"
            ))),
        }
    }

    /// A host op: acts on the caller.
    fn host(&self, op: &Op) -> Result<Outcome, Error> {
        match op {
            Op::HostCaller {
                subject,
                org,
                bearer,
            } => {
                self.host.sign_in(subject, org, bearer.as_deref());
            }
            Op::HostAnonymous => self.host.anonymous.store(true, Ordering::SeqCst),
            // A native direct backend with no Workload API at the platform
            // socket holds no workload identity.
            Op::FleetBare => {
                if std::fs::symlink_metadata(WORKLOAD_API_SOCKET).is_ok() {
                    return Err(Error::internal(format!(
                        "a real Workload API is present at {WORKLOAD_API_SOCKET}"
                    )));
                }
            }
            // Its call environment holds no host store: a bare host has
            // nothing to switch off.
            Op::HostBare => {}
            Op::HostSource { mode } => self.host.set_source(mode),
            Op::HostTrace { trace, span } => {
                *locked(&self.host.trace) = Some(format!("00-{trace}-{span}-01"));
            }
            Op::HostBaggage { text } => locked(&self.host.baggage).clone_from(text),
            Op::HostTracer { records } => self.host.silent.store(!records, Ordering::SeqCst),
            Op::HostForget => self.host.forget(),
            other => {
                return Err(Error::invalid_argument(format!(
                    "the direct backend runs no `{other:?}`"
                )));
            }
        }
        Ok(Outcome::Unit)
    }

    async fn dispatch(&self, op: &Op) -> Result<Outcome, Error> {
        match op {
            Op::Open {
                id,
                base,
                default_page_size,
            } => self.open(id, *base, *default_page_size),
            Op::OpenClient { id, base, client } => self.open_client(id, *base, *client),
            Op::Call { .. } | Op::CallConcurrent { .. } | Op::CallEach { .. } => {
                Box::pin(self.call(op)).await
            }
            Op::Sync { function, args, .. } => sync(*function, args),
            Op::HostRemember { sdk, widget, .. } => {
                // The call environment of this backend carries no host store:
                // the export is refused with `HOST_CAPABILITY_UNAVAILABLE`
                // before it sends anything.
                let sdk = self.sdk(sdk)?;
                let widget = Box::pin(sdk.widgets()?.remember_widget(widget.clone())).await?;
                Ok(widget_value(&widget))
            }
            Op::ListOpen { .. } => self.open_list(op),
            Op::ListNext { .. }
            | Op::ListFirstPage { .. }
            | Op::ListWithPrefetch { .. }
            | Op::ListResumeAt { .. }
            | Op::ListCancel { .. }
            | Op::ListSpan { .. }
            | Op::Walk {
                by: By::Pages | By::Items,
                ..
            } => self.read_list(op).await,
            Op::BatchOpen { .. }
            | Op::BatchRead { .. }
            | Op::WatchOpen { .. }
            | Op::WatchNext { .. }
            | Op::WatchCollect { .. } => Box::pin(self.stream(op)).await,
            object_ops!() => Box::pin(self.object_op(op)).await,
            Op::Release { gc } => {
                for (_, held) in locked(&self.held).drain() {
                    if let Held::List(pages) = held {
                        pages.cancel();
                    }
                }
                if *gc && let LaneValue::Error(error) = api_bones_sdk::lane::gc().await {
                    return Err(error);
                }
                Ok(Outcome::Unit)
            }
            Op::Wait { ms } => {
                tokio::time::sleep(Duration::from_millis(*ms)).await;
                Ok(Outcome::Unit)
            }
            Op::CatalogRender {
                of,
                locale,
                time_zone,
                ..
            } => self.render(of, locale, time_zone.as_deref()).await,
            Op::CatalogLoad { locale } => {
                let out = load(locale).await;
                if out.is_ok() {
                    self.loaded.store(true, Ordering::SeqCst);
                }
                out
            }
            Op::CatalogChunks { .. } => chunks().await,
            other => self.host(other),
        }
    }

    /// The refusal `of` rendered by the lane's runtime when the installed lane
    /// formats catalogs itself, else through the core formatter. The core
    /// formatter decides first, so the lane loads the locale before rendering
    /// unless the core refuses the render, or unless the program loads its
    /// locales itself. A lane text that differs from the core's text for a
    /// render the core formats is an internal error naming both, except the
    /// refusal `locale_not_loaded` of a lane that was never asked to load a
    /// non-English locale: that refusal is the answer the scenario judges.
    ///
    /// # Panics
    /// When a golden is being recorded and the installed lane formats catalogs
    /// itself: only the Rust core may record a golden.
    async fn render(
        &self,
        of: &str,
        locale: &str,
        time_zone: Option<&str>,
    ) -> Result<Outcome, Error> {
        let Some(Held::Refused(error)) = locked(&self.held).get(of).cloned() else {
            return Err(Error::invalid_argument(format!("`{of}` is not a refusal")));
        };
        let call_error = encode_call_error(&error);
        let core = formatted_in(call_error.clone(), locale, time_zone);
        let golden_kind = if core.get("refused").is_some() {
            "refused"
        } else {
            "value"
        };
        let load_first =
            loads_before_render(golden_kind) && !self.loads_itself.load(Ordering::SeqCst);
        let op = CatalogOp::Render {
            call_error,
            locale: locale.to_owned(),
            time_zone: time_zone.map(str::to_owned),
            load_first,
        };
        let answered = api_bones_sdk::lane::catalog(op).await;
        assert!(
            answered.is_none() || self.mode != Mode::Record,
            "a golden is recorded by the Rust core alone, and the installed lane formats \
             catalogs itself"
        );
        match answered {
            None => Ok(rendering(&core)),
            Some(LaneValue::Ok(wire)) => {
                let lane = formatted_of(&wire);
                let not_loaded = lane["refused"] == "locale_not_loaded"
                    && !load_first
                    && !self.loaded.load(Ordering::SeqCst)
                    && locale != "en";
                if core.get("refused").is_none()
                    && !not_loaded
                    && rendering(&lane) != rendering(&core)
                {
                    return Err(Error::internal(format!(
                        "lane rendered {lane:?}, the Rust core {core:?}"
                    )));
                }
                Ok(rendering(&lane))
            }
            Some(LaneValue::Error(error)) => Err(error),
            Some(other) => lane_refuses("catalog.render", &other),
        }
    }
}

/// `locale` made renderable in the lane's runtime; the native core embeds
/// every locale, so with no lane that formats catalogs there is nothing to
/// load.
async fn load(locale: &str) -> Result<Outcome, Error> {
    let op = CatalogOp::Load {
        locale: locale.to_owned(),
    };
    match api_bones_sdk::lane::catalog(op).await {
        None | Some(LaneValue::Unit) => Ok(Outcome::Unit),
        Some(LaneValue::Error(error)) => Err(error),
        Some(other) => lane_refuses("catalog.load", &other),
    }
}

/// The catalog chunk imports the lane's runtime recorded: `<emitter>/<locale>`
/// to the number of imports.
async fn chunks() -> Result<Outcome, Error> {
    match api_bones_sdk::lane::catalog(CatalogOp::Chunks).await {
        None => Err(Error::invalid_argument(
            "the direct backend imports no catalog chunk: it records none",
        )),
        Some(LaneValue::Ok(wire)) => {
            let imports = pb::ChunkImports::decode_from_slice(&wire).map_err(|error| {
                Error::internal(format!("the chunk imports do not decode: {error}"))
            })?;
            let counts = imports
                .imported
                .iter()
                .map(|(chunk, count)| (chunk.clone(), json!(count)))
                .collect();
            Ok(Outcome::Static {
                value: Value::Object(counts),
            })
        }
        Some(LaneValue::Error(error)) => Err(error),
        Some(other) => lane_refuses("catalog.chunks", &other),
    }
}

/// Stops the step: the installed lane cannot answer `wanted` as asked.
fn lane_refuses(wanted: &str, got: &LaneValue) -> ! {
    let installed = api_bones_sdk::lane::current();
    let name = installed.as_ref().map_or("installed", |lane| lane.name());
    api_bones_sdk::lane::refuse(name, wanted, got)
}

/// The op itself, or the op a spawn starts.
fn unspawned(op: &Op) -> &Op {
    match op {
        Op::Spawn { run, .. } => unspawned(run),
        other => other,
    }
}

/// Whether `scenario` drives the loading state of its catalogs itself, so no
/// render is sent with a load in front of it: it loads a locale, reads the
/// chunk imports, or judges a render as refused.
fn loads_itself(scenario: &ScenarioProgram) -> bool {
    let ops = || {
        scenario
            .steps
            .iter()
            .flat_map(|step| &step.ops)
            .map(unspawned)
    };
    let refused: Vec<&str> = ops()
        .filter_map(|op| match op {
            Op::ExpectError { of, .. } => Some(of.as_str()),
            _ => None,
        })
        .collect();
    ops().any(|op| match op {
        Op::CatalogLoad { .. } | Op::CatalogChunks { .. } => true,
        Op::CatalogRender { id, .. } => refused.contains(&id.as_str()),
        _ => false,
    })
}

#[async_trait]
impl Backend for DirectBackend {
    fn name(&self) -> &'static str {
        RECORDER
    }

    async fn run(&self, op: &Op) -> Outcome {
        let baggage = locked(&self.host.baggage).clone();
        let call = Box::pin(self.dispatch(op));
        let answer = match baggage {
            Some(baggage) => {
                let ctx = CallCtx {
                    baggage: Some(baggage),
                    ..CallCtx::current()
                };
                CallCtx::scope(ctx, call).await
            }
            None => call.await,
        };
        match answer {
            Ok(outcome) => outcome,
            Err(error) => {
                // The refusal of a call stays readable under the call's id, so
                // a later op can render it.
                if let Op::Call { id, .. } | Op::HostRemember { id, .. } = op {
                    locked(&self.held).insert(id.clone(), Held::Refused(error.clone()));
                }
                refused(&error)
            }
        }
    }

    fn begin(&self, scenario: &ScenarioProgram) {
        self.loads_itself
            .store(loads_itself(scenario), Ordering::SeqCst);
        self.loaded.store(false, Ordering::SeqCst);
    }

    async fn host_seen(&self) -> HostSeen {
        HostSeen {
            told: self.host.told.load(Ordering::SeqCst),
            refreshed: self.host.refreshed.load(Ordering::SeqCst),
        }
    }

    async fn host_asks(&self) -> Vec<String> {
        self.host.asked()
    }

    async fn spans(&self) -> Vec<SpanRecord> {
        locked(&self.host.spans).clone()
    }

    async fn span_texts(&self) -> Vec<String> {
        locked(&self.host.span_texts).clone()
    }

    async fn surface(&self, member: &str, kind: &str) -> Result<(), String> {
        match SURFACE.iter().find(|(name, _)| *name == member) {
            Some((_, has)) if *has == kind => Ok(()),
            Some((_, has)) => Err(format!(
                "`{member}` is a `{has}` method of the surface, not `{kind}`"
            )),
            None => Err(format!("`{member}` is not a member of the surface")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_bones_sdk_testkit::wire::boundary as bpb;

    fn backend() -> DirectBackend {
        DirectBackend::new("http://127.0.0.1:1", "http://127.0.0.1:2")
    }

    fn sync_op(function: SyncFn, args: Value) -> Op {
        Op::Sync {
            id: "s".to_owned(),
            function,
            args,
        }
    }

    #[tokio::test]
    async fn a_collecting_lane_keeps_no_state_a_reset_could_clear() {
        let lane = Catalogs::collecting(|| LaneValue::Unit);
        api_bones_sdk::lane::Lane::reset(&lane).await;
        assert_eq!(api_bones_sdk::lane::Lane::gc(&lane).await, LaneValue::Unit);
        assert_eq!(
            api_bones_sdk::lane::Lane::gc_objects(&lane).await,
            LaneValue::Unit
        );
    }

    #[tokio::test]
    async fn a_release_with_gc_collects_through_the_lane_and_hands_back_its_failure() {
        let release = Op::Release { gc: true };
        let uncollected = Op::Release { gc: false };
        let b = backend();
        assert_eq!(b.run(&release).await, Outcome::Unit, "no lane installed");
        api_bones_sdk::lane::install(Arc::new(Catalogs::collecting(|| {
            LaneValue::Error(Error::internal("gc failed"))
        })));
        assert_eq!(b.run(&uncollected).await, Outcome::Unit);
        let refused = b.run(&release).await;
        let refusal = refused.refusal().expect("the lane's failure is a refusal");
        assert_eq!(refusal.connect, "internal");
    }

    #[tokio::test]
    async fn the_direct_backend_is_the_recorder() {
        assert_eq!(backend().name(), RECORDER);
    }

    #[tokio::test]
    async fn static_exports_answer_without_a_server() {
        let b = backend();
        let clamped = b
            .run(&sync_op(
                SyncFn::Clamp,
                json!({"value": 50, "low": 1, "high": 10}),
            ))
            .await;
        assert_eq!(clamped, Outcome::Static { value: json!(10) });
        let doubled = b.run(&sync_op(SyncFn::Doubled, json!({"value": 21}))).await;
        assert_eq!(doubled, Outcome::Static { value: json!(42) });
        let overflowing = b
            .run(&sync_op(
                SyncFn::Doubled,
                json!({"value": 3_000_000_000_u32}),
            ))
            .await;
        assert!(
            matches!(&overflowing, Outcome::Refused { refusal } if refusal.platform == "VALIDATION_FAILED"),
            "{overflowing:?}"
        );
        let max = b.run(&sync_op(SyncFn::MaxPageSize, json!({}))).await;
        assert_eq!(
            max,
            Outcome::Static {
                value: json!(NumbersClientProxy::max_page_size())
            }
        );
    }

    #[tokio::test]
    async fn the_echo_answers_the_eight_fields_with_64_bit_values_as_text() {
        let args = json!({
            "name": "ada", "quantity": 7, "active": true, "ratio": 2.5,
            "offset": -42, "note": "kept", "limit": -3, "serial": "9007199254740993",
        });
        let echoed = backend().run(&sync_op(SyncFn::EchoFields, args)).await;
        let Outcome::Value { message, fields } = echoed else {
            panic!("the echo is a value: {echoed:?}");
        };
        assert_eq!(message, "contract.sdk.v1.EightFields");
        assert_eq!(fields["offset"], json!("-42"));
        assert_eq!(fields["serial"], json!("9007199254740993"));
        assert_eq!(fields["limit"], json!(-3));
        assert_eq!(fields["ratio"], json!(2.5));
    }

    #[tokio::test]
    async fn a_malformed_argument_is_a_refusal_not_a_guess() {
        let refused = backend()
            .run(&sync_op(SyncFn::Clamp, json!({"value": "x"})))
            .await;
        let refusal = refused.refusal().expect("a refusal");
        assert_eq!(refusal.class, "call");
        assert_eq!(refusal.connect, "invalid_argument");
        assert!(!refusal.retryable);
    }

    #[tokio::test]
    async fn an_sdk_opened_without_an_address_is_refused_in_both_locales() {
        let open = Op::Open {
            id: "sdk".to_owned(),
            base: Base::None,
            default_page_size: None,
        };
        let refused = backend().run(&open).await;
        let refusal = refused.refusal().expect("a refusal");
        assert_eq!(refusal.connect, "invalid_argument");
        for locale in LOCALES {
            assert!(
                refusal.formatted[locale]["text"].is_string(),
                "{locale}: {:?}",
                refusal.formatted
            );
        }
    }

    #[tokio::test]
    async fn an_open_the_constructors_refuse_is_refused_by_the_first_call() {
        let b = backend();
        let open = Op::Open {
            id: "sdk".to_owned(),
            base: Base::FleetHttp,
            default_page_size: None,
        };
        assert_eq!(b.run(&open).await, Outcome::Opened);
        let call = Op::Call {
            id: "widget".to_owned(),
            sdk: "sdk".to_owned(),
            client: Client::Widgets,
            method: "get_widget".to_owned(),
            args: json!({"id": "w1"}),
            trace: None,
        };
        let refused = b.run(&call).await;
        let refusal = refused.refusal().expect("a refusal");
        assert_eq!(refusal.code, "INSECURE_IN_FLEET");
        assert_eq!(refusal.emitter, "bones");
    }

    #[tokio::test]
    async fn a_remembered_widget_is_refused_for_want_of_a_host_store_before_anything_is_sent() {
        let b = backend();
        let open = Op::Open {
            id: "sdk".to_owned(),
            base: Base::Server,
            default_page_size: None,
        };
        assert_eq!(b.run(&open).await, Outcome::Opened);
        assert_eq!(b.run(&Op::HostBare).await, Outcome::Unit);
        let remember = Op::HostRemember {
            id: "r".to_owned(),
            sdk: "sdk".to_owned(),
            widget: "w1".to_owned(),
        };
        let refused = b.run(&remember).await;
        let refusal = refused.refusal().expect("a refusal");
        assert_eq!(refusal.code, "HOST_CAPABILITY_UNAVAILABLE");
        assert_eq!(refusal.connect, "failed_precondition");
        assert_eq!(refusal.emitter, "bones");
        assert!(refusal.message.contains("storage"), "{}", refusal.message);
        // The refusal stays readable under the op's id, so it can be rendered.
        let render = Op::CatalogRender {
            id: "text".to_owned(),
            of: "r".to_owned(),
            locale: "en".to_owned(),
            time_zone: None,
        };
        assert!(matches!(b.run(&render).await, Outcome::Value { .. }));
    }

    #[tokio::test]
    async fn a_remembered_widget_on_an_sdk_never_opened_is_refused() {
        let remember = Op::HostRemember {
            id: "r".to_owned(),
            sdk: "nowhere".to_owned(),
            widget: "w1".to_owned(),
        };
        let refused = backend().run(&remember).await;
        assert!(refused.refusal().is_some());
    }

    #[tokio::test]
    async fn an_sdk_opens_against_the_server_and_the_alt_address() {
        let b = backend();
        for base in [Base::Server, Base::Alt] {
            let open = Op::Open {
                id: "sdk".to_owned(),
                base,
                default_page_size: Some(5),
            };
            assert_eq!(b.run(&open).await, Outcome::Opened);
        }
    }

    #[tokio::test]
    async fn an_unknown_handle_is_refused() {
        let next = Op::ListNext {
            id: "n".to_owned(),
            of: "nowhere".to_owned(),
        };
        let refused = backend().run(&next).await;
        assert!(
            refused
                .refusal()
                .expect("a refusal")
                .message
                .contains("never opened")
        );
    }

    #[tokio::test]
    async fn the_caller_signs_in_with_a_default_or_a_given_bearer() {
        let b = backend();
        let read = |b: &DirectBackend| {
            let host = Arc::clone(&b.host);
            async move {
                host.read(CredentialAsk::default())
                    .await
                    .expect("the source answers")
            }
        };
        b.run(&Op::HostCaller {
            subject: "ada".into(),
            org: "acme".into(),
            bearer: None,
        })
        .await;
        let credential = read(&b).await;
        assert_eq!(credential.identity.subject, "ada");
        assert_eq!(credential.headers[0].1, b"Bearer bones:ada:acme".to_vec());
        b.run(&Op::HostCaller {
            subject: "ada".into(),
            org: "acme".into(),
            bearer: Some("Bearer odd".into()),
        })
        .await;
        assert_eq!(read(&b).await.headers[0].1, b"Bearer odd".to_vec());
    }

    #[tokio::test]
    async fn a_refresh_renews_or_keeps_the_credential_and_is_counted() {
        let b = backend();
        b.run(&Op::HostCaller {
            subject: "ada".into(),
            org: "acme".into(),
            bearer: None,
        })
        .await;
        let ask = CredentialAsk { refresh: true };
        let renewed = b.host.read(ask).await.expect("the source answers");
        assert_eq!(renewed.headers[0].1, b"Bearer refreshed".to_vec());
        b.run(&Op::HostSource {
            mode: SourceMode::RefreshTo {
                subject: "bob".into(),
                org: "acme".into(),
            },
        })
        .await;
        assert_eq!(
            b.host.read(ask).await.expect("answers").identity.subject,
            "bob"
        );
        b.run(&Op::HostSource {
            mode: SourceMode::RefreshSame,
        })
        .await;
        assert_eq!(
            b.host.read(ask).await.expect("answers").identity.subject,
            "bob"
        );
        assert_eq!(
            b.host_seen().await,
            HostSeen {
                told: 0,
                refreshed: 3
            }
        );
        b.run(&Op::HostForget).await;
        assert_eq!(b.host_seen().await, HostSeen::default());
    }

    #[tokio::test]
    async fn every_ask_of_the_credential_source_is_kept_with_what_it_answered() {
        let b = backend();
        b.run(&Op::HostCaller {
            subject: "ada".into(),
            org: "acme".into(),
            bearer: None,
        })
        .await;
        b.host
            .read(CredentialAsk::default())
            .await
            .expect("the source answers");
        b.host
            .read(CredentialAsk { refresh: true })
            .await
            .expect("the source answers");
        let asked = b.host_asks().await;
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(
            asked[0].starts_with(r#"refresh=false bearer="Bearer bones:ada:acme" asked="#),
            "{asked:?}"
        );
        assert!(
            asked[1].starts_with(r#"refresh=true bearer="Bearer refreshed" asked="#),
            "{asked:?}"
        );
        b.run(&Op::HostForget).await;
        assert_eq!(b.host_asks().await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_source_that_signed_out_answers_nothing_until_the_caller_signs_in() {
        let b = backend();
        b.run(&Op::HostSource {
            mode: SourceMode::SignOut,
        })
        .await;
        assert!(b.host.read(CredentialAsk::default()).await.is_err());
        b.run(&Op::HostCaller {
            subject: "ada".into(),
            org: "acme".into(),
            bearer: None,
        })
        .await;
        assert!(b.host.read(CredentialAsk::default()).await.is_ok());
    }

    #[tokio::test]
    async fn a_source_that_rejects_is_one_that_cannot_answer() {
        let b = backend();
        for mode in [SourceMode::Rejects, SourceMode::CannotAnswer] {
            b.run(&Op::HostSource { mode }).await;
            let refused = b
                .host
                .read(CredentialAsk::default())
                .await
                .expect_err("the source answers nothing");
            assert_eq!(refused.code, connectrpc::ErrorCode::Unavailable);
        }
    }

    #[tokio::test]
    async fn forgetting_restarts_the_reads_and_a_sign_in_ends_the_identity_change() {
        let b = backend();
        let sign_in = Op::HostCaller {
            subject: "ada".into(),
            org: "acme".into(),
            bearer: None,
        };
        let change = Op::HostSource {
            mode: SourceMode::ChangesBeforeSend {
                subject: "bob".into(),
                org: "acme".into(),
            },
        };
        let subject = || {
            let host = Arc::clone(&b.host);
            async move {
                host.read(CredentialAsk::default())
                    .await
                    .expect("answers")
                    .identity
                    .subject
            }
        };
        b.run(&sign_in).await;
        assert_eq!(subject().await, "ada");
        b.run(&Op::HostForget).await;
        b.run(&change).await;
        assert_eq!(subject().await, "ada");
        assert_eq!(subject().await, "bob");
        b.run(&sign_in).await;
        assert_eq!(subject().await, "ada");
    }

    #[tokio::test]
    async fn the_identity_changes_from_the_second_read_on() {
        let b = backend();
        b.run(&Op::HostCaller {
            subject: "ada".into(),
            org: "acme".into(),
            bearer: None,
        })
        .await;
        b.run(&Op::HostSource {
            mode: SourceMode::ChangesBeforeSend {
                subject: "bob".into(),
                org: "acme".into(),
            },
        })
        .await;
        let first = b
            .host
            .read(CredentialAsk::default())
            .await
            .expect("answers");
        let second = b
            .host
            .read(CredentialAsk::default())
            .await
            .expect("answers");
        assert_eq!(
            (
                first.identity.subject.as_str(),
                second.identity.subject.as_str()
            ),
            ("ada", "bob")
        );
    }

    #[tokio::test]
    async fn the_tracer_records_spans_unless_it_declines() {
        let b = backend();
        let sink = Recorder(Arc::clone(&b.host));
        let start = SpanStart {
            name: "contract.v1.WidgetsService/GetWidget".to_owned(),
            start_time_ms: 0.0,
            kind: api_bones_sdk::SpanKind::Client,
            parent: None,
            tracestate: None,
            attributes: api_bones_sdk::Attributes::default(),
        };
        let started = sink.start(&start);
        assert!(started.recording);
        sink.end(&SpanEnd {
            traceparent: started.traceparent.clone(),
            end_time_ms: 1.0,
            status: SpanStatus::Ok,
            error: None,
            attributes: api_bones_sdk::Attributes::default(),
        });
        let spans = b.spans().await;
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].status.as_deref(), Some("ok"));
        assert_eq!(spans[0].traceparent, started.traceparent);
        b.run(&Op::HostTracer { records: false }).await;
        assert!(!sink.start(&start).recording);
        assert_eq!(b.spans().await.len(), 1);
    }

    #[test]
    fn a_page_refusal_names_what_was_delivered_and_a_throttle_names_its_wait() {
        let paged = Error::canceled().on_page(PageKind::CursorExpired, 2, 7);
        let refusal = refusal_of(&paged);
        assert_eq!(refusal.class, "page");
        assert_eq!(refusal.page_kind.as_deref(), Some("cursor_expired"));
        assert_eq!(
            (refusal.delivered_pages, refusal.delivered_items),
            (Some(2), Some(7))
        );
        assert!(!refusal.retryable);
        assert_eq!(refusal_of(&Error::canceled()).class, "call");
    }

    #[tokio::test]
    async fn the_surface_names_each_member_with_its_kind() {
        let b = backend();
        assert_eq!(b.surface("watch", "stream").await, Ok(()));
        assert_eq!(b.surface("MAX_PAGE_SIZE", "sync").await, Ok(()));
        assert!(b.surface("clamp", "stream").await.is_err());
        assert!(b.surface("nowhere", "sync").await.is_err());
    }

    #[test]
    fn a_page_is_projected_with_its_origin_and_revision() {
        let page = Page {
            from_cache: true,
            has_next: false,
            items: Arc::from(vec![Number {
                value: 4,
                ..Number::default()
            }]),
            revision: "r1".to_owned(),
            total: None,
        };
        let out = page_out(&page, number_json);
        assert_eq!(
            out,
            PageOut {
                items: vec![json!(4)],
                has_next: false,
                from_cache: true,
                revision: true
            }
        );
    }

    fn object_call(of: &str, method: &str) -> Op {
        Op::ObjectCall {
            id: "o".to_owned(),
            of: of.to_owned(),
            method: method.to_owned(),
            args: json!({}),
        }
    }

    fn assert_released(outcome: &Outcome) {
        let refusal = outcome.refusal().expect("a refusal");
        assert_eq!(refusal.code, "HANDLE_RELEASED");
        assert_eq!(refusal.connect, "failed_precondition");
        assert_eq!(refusal.platform, "GONE");
    }

    #[tokio::test]
    async fn an_object_never_issued_or_released_refuses_every_use_as_released() {
        let b = backend();
        b.run(&Op::Open {
            id: "sdk".to_owned(),
            base: Base::Server,
            default_page_size: None,
        })
        .await;
        assert_released(&b.run(&object_call("gone", "name")).await);
        assert_released(&b.run(&object_call("gone", "reload")).await);
        let sub = Op::ObjectSub {
            id: "l".to_owned(),
            of: "gone".to_owned(),
            method: "label".to_owned(),
        };
        assert_released(&b.run(&sub).await);
        let pass = Op::ObjectPass {
            id: "p".to_owned(),
            sdk: "sdk".to_owned(),
            client: Client::Widgets,
            method: "same_widget".to_owned(),
            of: vec!["gone".to_owned(), "gone".to_owned()],
        };
        assert_released(&b.run(&pass).await);
    }

    #[tokio::test]
    async fn an_object_call_of_an_sdk_is_a_sync_call_on_the_objects_client() {
        let b = backend();
        b.run(&Op::Open {
            id: "sdk".to_owned(),
            base: Base::Server,
            default_page_size: None,
        })
        .await;
        assert_eq!(
            b.run(&object_call("sdk", "live_views")).await,
            Outcome::Static { value: json!(0) }
        );
        let unknown = b.run(&object_call("sdk", "nope")).await;
        assert_eq!(
            unknown.refusal().expect("a refusal").connect,
            "invalid_argument"
        );
    }

    fn render(of: &str, locale: &str, time_zone: Option<&str>) -> Op {
        Op::CatalogRender {
            id: "r".to_owned(),
            of: of.to_owned(),
            locale: locale.to_owned(),
            time_zone: time_zone.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn a_refused_call_is_rendered_through_the_core_formatter() {
        let b = backend();
        refused_widget(&b).await;
        let Outcome::Value { message, fields } = b.run(&render("w", "en", None)).await else {
            panic!("a rendering");
        };
        assert_eq!(message, "bones.sdk.v1.FormattedError");
        assert!(fields["text"].is_string(), "{fields}");
        assert!(fields.get("hint").is_some(), "{fields}");
    }

    #[tokio::test]
    async fn rendering_in_an_unknown_time_zone_is_refused_by_the_formatter() {
        let b = backend();
        refused_widget(&b).await;
        assert_unknown_time_zone_refused(&b).await;
    }

    #[tokio::test]
    async fn only_a_refusal_is_rendered_and_loading_a_locale_has_nothing_to_do() {
        let b = backend();
        let nothing = b.run(&render("nothing", "en", None)).await;
        assert_eq!(
            nothing.refusal().expect("a refusal").connect,
            "invalid_argument"
        );
        load_is_unit_and_chunks_are_refused(&b).await;
    }

    #[tokio::test]
    async fn releasing_an_object_twice_or_never_issued_is_a_no_op() {
        let b = backend();
        let release = Op::ObjectRelease {
            of: "gone".to_owned(),
        };
        assert_eq!(b.run(&release).await, Outcome::Unit);
        assert_eq!(b.run(&release).await, Outcome::Unit);
    }

    #[tokio::test]
    async fn releasing_a_held_value_that_is_no_object_forgets_it_and_a_collection_keeps_it() {
        let b = backend();
        locked(&b.held).insert("x".to_owned(), Held::Refused(Error::internal("refused")));
        assert_eq!(b.run(&Op::ObjectCollect).await, Outcome::Unit);
        assert!(locked(&b.held).contains_key("x"));
        let release = Op::ObjectRelease { of: "x".to_owned() };
        assert_eq!(b.run(&release).await, Outcome::Unit);
        assert!(!locked(&b.held).contains_key("x"));
    }

    #[tokio::test]
    async fn a_collection_with_nothing_held_is_a_no_op() {
        assert_eq!(backend().run(&Op::ObjectCollect).await, Outcome::Unit);
    }

    #[tokio::test]
    async fn a_collection_hands_back_the_lane_failure() {
        api_bones_sdk::lane::install(Arc::new(Catalogs::collecting(|| {
            LaneValue::Error(Error::internal("gc failed"))
        })));
        let refused = backend().run(&Op::ObjectCollect).await;
        assert_eq!(refused.refusal().expect("a refusal").connect, "internal");
    }

    /// A lane that answers each catalog operation with what `answer` says,
    /// remembers the operations it was asked, and answers `gc` and
    /// `gc_objects` with what `collect` returns.
    struct Catalogs {
        answer: fn(&CatalogOp) -> Option<LaneValue>,
        collect: fn() -> LaneValue,
        asked: Mutex<Vec<CatalogOp>>,
    }

    impl Catalogs {
        fn new(answer: fn(&CatalogOp) -> Option<LaneValue>, collect: fn() -> LaneValue) -> Self {
            Self {
                answer,
                collect,
                asked: Mutex::new(Vec::new()),
            }
        }

        /// A lane that only collects.
        fn collecting(collect: fn() -> LaneValue) -> Self {
            Self::new(|_| None, collect)
        }

        fn installed(answer: fn(&CatalogOp) -> Option<LaneValue>) -> Arc<Self> {
            let lane = Arc::new(Self::new(answer, || LaneValue::Unit));
            api_bones_sdk::lane::install(Arc::<Self>::clone(&lane));
            lane
        }

        fn asked(&self) -> Vec<CatalogOp> {
            locked(&self.asked).clone()
        }
    }

    #[async_trait]
    impl api_bones_sdk::lane::Lane for Catalogs {
        fn name(&self) -> &'static str {
            "catalogs"
        }

        async fn open(
            &self,
            _: &'static str,
            _: &str,
            _: CallEnv,
            _: Vec<u8>,
        ) -> Result<u64, Error> {
            Err(Error::internal("not opened"))
        }

        async fn open_sdk(
            &self,
            _: &'static str,
            _: Option<&str>,
            _: CallEnv,
        ) -> Result<Vec<(String, u64)>, Error> {
            Err(Error::internal("not opened"))
        }

        async fn call(&self, _: u64, _: &'static str, _: Vec<u8>, _: CallCtx) -> LaneValue {
            LaneValue::Unit
        }

        async fn handle(&self, _: u64, _: api_bones_sdk::lane::HandleOp) -> LaneValue {
            LaneValue::Unit
        }

        async fn gc(&self) -> LaneValue {
            (self.collect)()
        }

        async fn gc_objects(&self) -> LaneValue {
            (self.collect)()
        }

        async fn reset(&self) {}

        async fn catalog(&self, op: CatalogOp) -> Option<LaneValue> {
            let answer = (self.answer)(&op);
            locked(&self.asked).push(op);
            answer
        }
    }

    fn format_result(outcome: bpb::format_result::Outcome) -> LaneValue {
        let result = bpb::FormatResult {
            outcome: Some(outcome),
            ..bpb::FormatResult::default()
        };
        LaneValue::Ok(result.encode_to_vec())
    }

    fn formatted_text(text: &str) -> LaneValue {
        let formatted = bpb::format_result::Formatted {
            text: text.to_owned(),
            ..bpb::format_result::Formatted::default()
        };
        format_result(bpb::format_result::Outcome::Formatted(Box::new(formatted)))
    }

    /// The answer of a lane whose formatter is the core's own.
    fn core_formatted(op: &CatalogOp) -> Option<LaneValue> {
        let CatalogOp::Render {
            call_error,
            locale,
            time_zone,
            ..
        } = op
        else {
            return None;
        };
        api_bones_test_service_l2::__api_bones_l2_register();
        let wire = api_bones_sdk_ffi::format::format_error_bytes(
            call_error.clone(),
            locale,
            time_zone.clone(),
        );
        Some(LaneValue::Ok(wire))
    }

    fn assert_one_render_sent_without_loading(lane: &Catalogs) {
        let asked = lane.asked();
        let [CatalogOp::Render { load_first, .. }] = asked.as_slice() else {
            panic!("one render: {asked:?}");
        };
        assert!(!load_first);
    }

    async fn load_is_unit_and_chunks_are_refused(b: &DirectBackend) {
        let load = Op::CatalogLoad {
            locale: "de".to_owned(),
        };
        assert_eq!(b.run(&load).await, Outcome::Unit);
        let chunks = b.run(&Op::CatalogChunks { id: "c".to_owned() }).await;
        assert!(chunks.refusal().is_some());
    }

    async fn assert_unknown_time_zone_refused(b: &DirectBackend) {
        let out = b.run(&render("w", "en", Some("Not/AZone"))).await;
        let refusal = out.refusal().expect("a refusal");
        assert_eq!(
            (refusal.class.as_str(), refusal.code.as_str()),
            ("format", "unknown_time_zone")
        );
    }

    async fn refused_widget(b: &DirectBackend) {
        let call = Op::Call {
            id: "w".to_owned(),
            sdk: "never_opened".to_owned(),
            client: Client::Widgets,
            method: "get_widget".to_owned(),
            args: json!({"id": "w1"}),
            trace: None,
        };
        assert!(b.run(&call).await.refusal().is_some());
    }

    #[tokio::test]
    async fn a_render_goes_to_a_lane_that_formats_catalogs_and_loads_the_locale_first() {
        let lane = Catalogs::installed(core_formatted);
        let b = backend();
        refused_widget(&b).await;
        let rendered = b.run(&render("w", "fr", Some("UTC"))).await;
        let asked = lane.asked();
        let [
            CatalogOp::Render {
                call_error,
                locale,
                time_zone,
                load_first,
            },
        ] = asked.as_slice()
        else {
            panic!("one render: {asked:?}");
        };
        assert_ne!(*call_error, Vec::<u8>::new());
        assert_eq!(locale, "fr");
        assert_eq!(time_zone.as_deref(), Some("UTC"));
        assert!(load_first);
        let Outcome::Value { message, fields } = &rendered else {
            panic!("a rendering: {rendered:?}");
        };
        assert_eq!(message, "bones.sdk.v1.FormattedError");
        assert!(fields["text"].as_str().is_some_and(|text| !text.is_empty()));
        let core = formatted_in(call_error.clone(), "fr", Some("UTC"));
        assert_eq!(rendered, rendering(&core));
    }

    #[tokio::test]
    async fn a_lane_text_that_differs_from_the_core_text_fails_the_render() {
        Catalogs::installed(|_| Some(formatted_text("Widget verrouillé")));
        let b = backend();
        refused_widget(&b).await;
        let out = b.run(&render("w", "fr", None)).await;
        let refusal = out.refusal().expect("a refusal");
        assert_eq!(refusal.connect, "internal");
        assert!(
            refusal.message.contains("lane rendered")
                && refusal.message.contains("Widget verrouillé")
                && refusal.message.contains("the Rust core"),
            "{}",
            refusal.message
        );
    }

    /// A lane that refuses every render with `locale_not_loaded` and leaves
    /// any other catalog op unanswered.
    fn lane_refusing_locale_not_loaded() -> Arc<Catalogs> {
        Catalogs::installed(|op| {
            matches!(op, CatalogOp::Render { .. }).then(|| {
                format_result(bpb::format_result::Outcome::RefusedRule(
                    "locale_not_loaded".to_owned(),
                ))
            })
        })
    }

    async fn rendering_refused_by_lane(b: &DirectBackend, locale: &str) -> Refusal {
        refused_widget(b).await;
        b.run(&render("w", locale, None))
            .await
            .refusal()
            .expect("a refusal")
            .clone()
    }

    /// A backend whose program judges the render of `locale` as refused, so the
    /// render is sent without a load in front of it.
    fn backend_judging_render_of(locale: &str) -> DirectBackend {
        let b = backend();
        b.begin(&program_of(vec![
            render("w", locale, None),
            expect_error_of("r"),
        ]));
        b
    }

    #[tokio::test]
    async fn a_locale_the_lane_never_loaded_is_the_refusal_the_scenario_judges() {
        lane_refusing_locale_not_loaded();
        let b = backend_judging_render_of("de");
        let refusal = rendering_refused_by_lane(&b, "de").await;
        assert_eq!(
            (refusal.class.as_str(), refusal.code.as_str()),
            ("format", "locale_not_loaded")
        );
    }

    #[tokio::test]
    async fn a_locale_not_loaded_refusal_after_a_load_is_an_internal_error() {
        lane_refusing_locale_not_loaded();
        let b = backend_judging_render_of("de");
        let load = Op::CatalogLoad {
            locale: "de".to_owned(),
        };
        assert_eq!(b.run(&load).await, Outcome::Unit);
        let refusal = rendering_refused_by_lane(&b, "de").await;
        assert_eq!(refusal.connect, "internal");
        assert!(
            refusal.message.contains("lane rendered"),
            "{}",
            refusal.message
        );
    }

    #[tokio::test]
    async fn a_locale_not_loaded_refusal_of_a_render_that_loads_first_is_an_internal_error() {
        let lane = lane_refusing_locale_not_loaded();
        let b = backend();
        let refusal = rendering_refused_by_lane(&b, "de").await;
        assert!(
            lane.asked().iter().any(|op| matches!(
                op,
                CatalogOp::Render {
                    load_first: true,
                    ..
                }
            )),
            "{:?}",
            lane.asked()
        );
        assert_eq!(refusal.connect, "internal");
        assert!(
            refusal.message.contains("lane rendered"),
            "{}",
            refusal.message
        );
    }

    #[tokio::test]
    async fn a_locale_not_loaded_refusal_for_english_is_an_internal_error() {
        lane_refusing_locale_not_loaded();
        let b = backend_judging_render_of("en");
        let refusal = rendering_refused_by_lane(&b, "en").await;
        assert_eq!(refusal.connect, "internal");
        assert!(
            refusal.message.contains("lane rendered"),
            "{}",
            refusal.message
        );
    }

    #[tokio::test]
    async fn a_lane_text_differing_from_the_core_is_an_internal_error_for_a_judged_render() {
        Catalogs::installed(|_| Some(formatted_text("Widget verrouillé")));
        let b = backend_judging_render_of("fr");
        let refusal = rendering_refused_by_lane(&b, "fr").await;
        assert_eq!(refusal.connect, "internal");
        assert!(
            refusal.message.contains("lane rendered"),
            "{}",
            refusal.message
        );
    }

    #[tokio::test]
    async fn a_lane_text_equal_to_the_core_text_is_the_rendering() {
        Catalogs::installed(core_formatted);
        let b = backend();
        refused_widget(&b).await;
        let out = b.run(&render("w", "fr", None)).await;
        assert!(out.refusal().is_none(), "{out:?}");
    }

    fn program_of(ops: Vec<Op>) -> ScenarioProgram {
        ScenarioProgram {
            slug: "s".to_owned(),
            title: "s".to_owned(),
            line: 1,
            steps: vec![api_bones_sdk_testkit::program::StepProgram {
                when_block: None,
                text: "a step".to_owned(),
                kind: api_bones_sdk_testkit::program::Kind::Sdk,
                ops,
            }],
        }
    }

    #[tokio::test]
    async fn a_program_that_loads_its_locales_has_its_render_sent_without_loading_first() {
        let lane = Catalogs::installed(core_formatted);
        let b = backend();
        b.begin(&program_of(vec![Op::CatalogLoad {
            locale: "fr".to_owned(),
        }]));
        refused_widget(&b).await;
        let _ = b.run(&render("w", "fr", None)).await;
        assert_one_render_sent_without_loading(&lane);
        b.begin(&program_of(vec![render("w", "fr", None)]));
        let _ = b.run(&render("w", "fr", None)).await;
        let asked = lane.asked();
        let [_, CatalogOp::Render { load_first, .. }] = asked.as_slice() else {
            panic!("two renders: {asked:?}");
        };
        assert!(load_first);
    }

    fn expect_error_of(of: &str) -> Op {
        Op::ExpectError {
            of: of.to_owned(),
            check: api_bones_sdk_testkit::program::ErrorExpect::default(),
        }
    }

    #[test]
    fn a_program_loads_itself_when_it_loads_reads_the_chunks_or_judges_a_render() {
        assert!(loads_itself(&program_of(vec![Op::CatalogLoad {
            locale: "fr".to_owned()
        }])));
        assert!(loads_itself(&program_of(vec![Op::CatalogChunks {
            id: "c".to_owned()
        }])));
        assert!(loads_itself(&program_of(vec![
            render("w", "fr", None),
            expect_error_of("r"),
        ])));
        assert!(loads_itself(&program_of(vec![Op::Spawn {
            id: "s".to_owned(),
            run: Box::new(Op::CatalogLoad {
                locale: "fr".to_owned()
            }),
        }])));
        assert!(loads_itself(&program_of(vec![
            Op::Spawn {
                id: "r".to_owned(),
                run: Box::new(render("w", "fr", None)),
            },
            expect_error_of("r"),
        ])));
    }

    #[test]
    fn a_program_that_renders_without_judging_the_load_state_does_not_load_itself() {
        assert!(!loads_itself(&program_of(vec![render("w", "fr", None)])));
        assert!(!loads_itself(&program_of(vec![
            render("w", "fr", None),
            expect_error_of("other"),
        ])));
        assert!(!loads_itself(&program_of(vec![expect_error_of("r")])));
    }

    #[tokio::test]
    async fn a_program_that_judges_a_refused_render_has_it_sent_without_loading_first() {
        let lane = Catalogs::installed(core_formatted);
        let b = backend();
        b.begin(&program_of(vec![
            render("w", "fr", None),
            expect_error_of("r"),
        ]));
        refused_widget(&b).await;
        let _ = b.run(&render("w", "fr", None)).await;
        assert_one_render_sent_without_loading(&lane);
    }

    #[tokio::test]
    async fn a_golden_is_never_recorded_through_a_lane_that_formats_catalogs() {
        Catalogs::installed(core_formatted);
        let mut b = backend();
        b.mode = Mode::Record;
        refused_widget(&b).await;
        let stopped = tokio::spawn(async move { b.run(&render("w", "fr", None)).await }).await;
        let panic = stopped.expect_err("the step stops").into_panic();
        let text = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
            .expect("a message");
        assert!(text.contains("recorded by the Rust core alone"), "{text}");
    }

    #[tokio::test]
    async fn a_golden_is_recorded_through_the_core_when_the_lane_has_no_catalogs() {
        Catalogs::installed(|_| None);
        let mut b = backend();
        b.mode = Mode::Record;
        refused_widget(&b).await;
        let Outcome::Value { fields, .. } = b.run(&render("w", "en", None)).await else {
            panic!("a rendering");
        };
        assert!(fields["text"].is_string(), "{fields}");
    }

    #[tokio::test]
    async fn a_render_the_core_refuses_is_sent_without_loading_and_answers_the_rule() {
        let lane = Catalogs::installed(|_| {
            Some(format_result(bpb::format_result::Outcome::RefusedRule(
                "unknown_time_zone".to_owned(),
            )))
        });
        let b = backend();
        refused_widget(&b).await;
        assert_unknown_time_zone_refused(&b).await;
        assert_one_render_sent_without_loading(&lane);
    }

    #[tokio::test]
    async fn a_lane_with_no_catalogs_leaves_the_render_and_the_load_to_the_core() {
        let lane = Catalogs::installed(|_| None);
        let b = backend();
        refused_widget(&b).await;
        let Outcome::Value { fields, .. } = b.run(&render("w", "en", None)).await else {
            panic!("a rendering");
        };
        assert!(fields["text"].is_string(), "{fields}");
        load_is_unit_and_chunks_are_refused(&b).await;
        assert_eq!(lane.asked().len(), 3);
    }

    #[tokio::test]
    async fn a_render_the_lane_fails_is_that_refusal() {
        Catalogs::installed(|_| Some(LaneValue::Error(Error::internal("no formatter"))));
        let b = backend();
        refused_widget(&b).await;
        let out = b.run(&render("w", "en", None)).await;
        assert_eq!(out.refusal().expect("a refusal").connect, "internal");
    }

    #[tokio::test]
    async fn a_render_the_lane_lacks_stops_the_step() {
        Catalogs::installed(|_| Some(LaneValue::Unsupported("catalog.render".to_owned())));
        let b = backend();
        refused_widget(&b).await;
        let stopped = tokio::spawn(async move { b.run(&render("w", "en", None)).await }).await;
        let panic = stopped.expect_err("the step stops").into_panic();
        let text = panic.downcast_ref::<String>().expect("a message");
        assert_eq!(text, "lane catalogs lacks idiom catalog.render");
    }

    #[tokio::test]
    async fn a_load_goes_to_the_lane_and_its_failure_is_the_refusal() {
        let lane = Catalogs::installed(|_| Some(LaneValue::Unit));
        let b = backend();
        let load = Op::CatalogLoad {
            locale: "de".to_owned(),
        };
        assert_eq!(b.run(&load).await, Outcome::Unit);
        assert_eq!(
            lane.asked(),
            [CatalogOp::Load {
                locale: "de".to_owned()
            }]
        );
        Catalogs::installed(|_| Some(LaneValue::Error(Error::internal("no chunk"))));
        let refused = b.run(&load).await;
        assert_eq!(refused.refusal().expect("a refusal").connect, "internal");
    }

    #[tokio::test]
    async fn the_chunk_imports_of_the_lane_are_a_static_of_counts_by_chunk() {
        let lane = Catalogs::installed(|_| {
            let imports = pb::ChunkImports {
                imported: [("bones/fr".to_owned(), 1), ("svc/fr".to_owned(), 2)]
                    .into_iter()
                    .collect(),
                ..pb::ChunkImports::default()
            };
            Some(LaneValue::Ok(imports.encode_to_vec()))
        });
        let out = backend()
            .run(&Op::CatalogChunks { id: "c".to_owned() })
            .await;
        assert_eq!(
            out,
            Outcome::Static {
                value: json!({"bones/fr": 1, "svc/fr": 2})
            }
        );
        assert_eq!(lane.asked(), [CatalogOp::Chunks]);
    }

    #[tokio::test]
    async fn chunk_imports_that_do_not_decode_or_that_the_lane_fails_are_a_refusal() {
        Catalogs::installed(|_| Some(LaneValue::Ok(vec![0xff, 0xff])));
        let chunks = Op::CatalogChunks { id: "c".to_owned() };
        let b = backend();
        let garbled = b.run(&chunks).await;
        assert_eq!(garbled.refusal().expect("a refusal").connect, "internal");
        Catalogs::installed(|_| Some(LaneValue::Error(Error::internal("no record"))));
        let failed = b.run(&chunks).await;
        assert_eq!(failed.refusal().expect("a refusal").connect, "internal");
    }

    #[tokio::test]
    async fn chunk_imports_the_lane_lacks_stop_the_step() {
        Catalogs::installed(|_| Some(LaneValue::Unsupported("catalog.chunks".to_owned())));
        let b = backend();
        let stopped =
            tokio::spawn(async move { b.run(&Op::CatalogChunks { id: "c".to_owned() }).await })
                .await;
        let panic = stopped.expect_err("the step stops").into_panic();
        let text = panic.downcast_ref::<String>().expect("a message");
        assert_eq!(text, "lane catalogs lacks idiom catalog.chunks");
    }
}

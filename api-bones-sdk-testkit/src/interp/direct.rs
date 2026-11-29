// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The direct backend: runs the ops against the idiomatic Layer 2 clients of
//! the test service, in this process, against a real server on loopback.
//!
//! It is the oracle: the only backend whose outcomes may be written as a
//! golden, so every other backend is held to what the Rust SDK itself did.
//! Nothing here invents an answer: an op the SDK refuses is a refusal, and an
//! op this backend cannot run is refused as an invalid argument.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_page::{Page, RevisionCache};
use api_bones_sdk::__private::encode_call_error;
use api_bones_sdk::call::CallEnv;
use api_bones_sdk::lane::{Batch, LaneValue, ListCall, Stream};
use api_bones_sdk::{
    CallCtx, Error, PageKind, SpanEnd, SpanSink, SpanStart, SpanStarted, SpanStatus, Traceparent,
    Tracer,
};
use api_bones_test_service_l2::{
    EightFields, EventsClientProxy, Number, NumbersClientProxy, NumbersOptions, Tick, Widget,
    WidgetPart, WidgetsClientProxy,
};
use async_trait::async_trait;
use connectrpc::ConnectError;
use serde_json::{Value, json};

use super::formatted::formatted_in;
use super::outcome::{Outcome, PageOut, Refusal};
use super::{Backend, HostSeen, SpanRecord};
use crate::golden::RECORDER;
use crate::program::{
    Base, By, Client, NUMBER_ITEM, Op, OpId, SourceMode, SyncFn, WIDGET_PART_ITEM,
};

/// The members of the surface under test and the kind each has.
const SURFACE: [(&str, &str); 8] = [
    ("get_widget", "suspend"),
    ("list_widget_parts", "list"),
    ("batch_get_widgets", "batch"),
    ("list", "list"),
    ("watch", "stream"),
    ("clamp", "sync"),
    ("echo_fields", "sync"),
    ("MAX_PAGE_SIZE", "sync"),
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
    on_refresh: Mutex<OnRefresh>,
    change_before_send: Mutex<Option<Identity>>,
    silent: AtomicBool,
    reads: AtomicU64,
    refreshed: AtomicU64,
    told: AtomicU64,
    spans: Mutex<Vec<SpanRecord>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    /// What the credential source answers to one read.
    async fn read(&self, ask: CredentialAsk) -> Result<Credential, ConnectError> {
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
        locked(&self.0.spans).push(SpanRecord {
            name: span.name.clone(),
            status: None,
            parent: span.parent.clone(),
            traceparent: traceparent.clone(),
        });
        SpanStarted::recording(traceparent)
    }

    fn end(&self, end: &SpanEnd) {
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
#[derive(Clone)]
struct Sdk {
    numbers: NumbersClientProxy,
    widgets: WidgetsClientProxy,
    events: EventsClientProxy,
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
        page_kind: page.map(|p| page_kind_name(p.kind).to_owned()),
        delivered_pages: page.map(|p| u64::from(p.delivered_pages)),
        delivered_items: page.map(|p| p.delivered_items),
        retryable: matches!(connect, "unavailable" | "resource_exhausted"),
        wait_ms,
        message: error.message.clone(),
        formatted: Value::Object(
            LOCALES
                .iter()
                .map(|locale| {
                    (
                        (*locale).to_owned(),
                        formatted_in(encode_call_error(error), locale),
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
            let widget = Box::pin(sdk.widgets.get_widget(text(&args, "id")?)).await?;
            Ok(widget_value(&widget))
        }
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
        let url = match base {
            Base::Server => Some(self.base_url.as_str()),
            Base::Alt => Some(self.alt_base_url.as_str()),
            Base::None => None,
        };
        let url = url.ok_or_else(|| Error::invalid_argument("no page origin; pass baseUrl"))?;
        let env = self.env();
        let options = NumbersOptions {
            default_page_size,
            ..NumbersOptions::default()
        };
        let sdk = Sdk {
            numbers: NumbersClientProxy::new(url, env.clone())?.with_options(
                &options,
                |client, options| {
                    Ok::<_, Error>(client.with_default_page_size(options.default_page_size))
                },
            )?,
            widgets: WidgetsClientProxy::new(url, env.clone())?,
            events: EventsClientProxy::new(url, env)?,
        };
        locked(&self.sdks).insert(id.clone(), sdk);
        Ok(Outcome::Opened)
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
            Op::CallConcurrent {
                sdk,
                client,
                method,
                args,
                n,
                ..
            } => {
                let sdk = self.sdk(sdk)?;
                let tasks: Vec<_> = (0..*n)
                    .map(|_| {
                        tokio::spawn(unary(sdk.clone(), *client, method.clone(), args.clone()))
                    })
                    .collect();
                let mut of = Vec::new();
                for task in tasks {
                    of.push(match task.await {
                        Ok(Ok(outcome)) => outcome,
                        Ok(Err(error)) => refused(&error),
                        Err(crashed) => {
                            refused(&Error::internal(format!("the call crashed: {crashed}")))
                        }
                    });
                }
                Ok(Outcome::Values { of })
            }
            _ => Err(Error::invalid_argument("not a call")),
        }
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
            (Client::Numbers, "list") => Ok(Pages::Numbers(Arc::new(sdk.numbers.list(*page_size)))),
            (Client::Widgets, "list_widget_parts") => text(args, "widget_id").map(|widget| {
                Pages::Parts(Arc::new(sdk.widgets.list_widget_parts(widget, *page_size)))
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
                let batch = self.sdk(sdk)?.widgets.batch_get_widgets(ids.clone());
                Ok(self.keep(id, Held::Batch(Arc::new(batch))))
            }
            Op::BatchRead { of, .. } => match self.held(of)? {
                Held::Batch(batch) => read_batch(&batch).await,
                _ => Err(Error::invalid_argument(format!("`{of}` is not a batch"))),
            },
            Op::WatchOpen { id, sdk, ticks } => {
                let events = self.sdk(sdk)?.events;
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
            Op::HostSource { mode } => self.host.set_source(mode),
            Op::HostTrace { trace, span } => {
                *locked(&self.host.trace) = Some(format!("00-{trace}-{span}-01"));
            }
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
            Op::Call { .. } | Op::CallConcurrent { .. } => Box::pin(self.call(op)).await,
            Op::Sync { function, args, .. } => sync(*function, args),
            Op::ListOpen { .. } => self.open_list(op),
            Op::ListNext { .. }
            | Op::ListFirstPage { .. }
            | Op::ListWithPrefetch { .. }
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
            other => self.host(other),
        }
    }
}

#[async_trait]
impl Backend for DirectBackend {
    fn name(&self) -> &'static str {
        RECORDER
    }

    async fn run(&self, op: &Op) -> Outcome {
        Box::pin(self.dispatch(op))
            .await
            .unwrap_or_else(|error| refused(&error))
    }

    async fn host_seen(&self) -> HostSeen {
        HostSeen {
            told: self.host.told.load(Ordering::SeqCst),
            refreshed: self.host.refreshed.load(Ordering::SeqCst),
        }
    }

    async fn spans(&self) -> Vec<SpanRecord> {
        locked(&self.host.spans).clone()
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

    /// A lane that only collects: its `gc` answers what the function returns.
    struct Collecting(fn() -> LaneValue);

    #[async_trait]
    impl api_bones_sdk::lane::Lane for Collecting {
        fn name(&self) -> &'static str {
            "collecting"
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
            (self.0)()
        }
    }

    #[tokio::test]
    async fn a_release_with_gc_collects_through_the_lane_and_hands_back_its_failure() {
        let release = Op::Release { gc: true };
        let uncollected = Op::Release { gc: false };
        let b = backend();
        assert_eq!(b.run(&release).await, Outcome::Unit, "no lane installed");
        api_bones_sdk::lane::install(Arc::new(Collecting(|| {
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
}

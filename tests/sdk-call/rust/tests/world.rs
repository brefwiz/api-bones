// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The call helper every Layer 2 method runs through, driven as a Layer 2 consumer drives it (the test service's
//! generated Layer 2 clients: `WidgetsClient`, `NumbersClient`,
//! `EventsClient`) against a real connectrpc server on loopback that records
//! what each request carried.
//!
//! The world and the step table shared by every contract the Rust lane runs
//! literally; each contract has its own test target, which names its feature
//! file and runs it with its own passes after [`fill_rigs`].

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use api_bones::connect::{ConnectCode, ErrorInfo, with_error_info};
use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_contract_rust::{
    BatchGetWidgetsRequest, BatchGetWidgetsResponse, EventsServiceExt, GetWidgetRequest,
    GetWidgetResponse, ListIdempotentRequest, ListIdempotentResponse, ListNoSideEffectsRequest,
    ListNoSideEffectsResponse, ListRequest, ListResponse, ListWidgetPartsRequest,
    ListWidgetPartsResponse, NumbersService, NumbersServiceExt, WidgetsService, WidgetsServiceExt,
};
use api_bones_page::{Page, RevisionCache};
use api_bones_sdk::call::CallEnv;
use api_bones_sdk::{
    CallCtx, Error, Handle, PageKind, SpanEnd, SpanKind, SpanSink, SpanStart, SpanStarted,
    SpanStatus, Traceparent, Tracer,
};
use api_bones_sdk_call_fixture::paging::{
    Numbered, NumbersBody, header, numbered, numbers_body, optional_header, paged_index,
    parts_response, unchanged, widget, widget_response,
};
use api_bones_test_service_l2::{
    ApiBonesSdk, Number, Tick, Widget as L2Widget, WidgetPart, WidgetsClientProxy,
};
use brefwiz_cucumber_steps::WarmupPool;
use connectrpc::{
    ConnectError, Encodable, ErrorCode, ErrorDetail, RequestContext, Response, Router,
    ServiceRequest, ServiceResult,
};
use cucumber::{given, then, when};
use http::{HeaderMap, HeaderValue};
use serde_json::Value;

#[path = "steps/catalogs.rs"]
mod catalogs;
#[path = "steps/client_header.rs"]
mod client_header;
#[path = "steps/first_page.rs"]
mod first_page;
#[path = "steps/fleet.rs"]
mod fleet;
#[path = "steps/host_capability.rs"]
mod host_capability;
#[path = "steps/jar.rs"]
mod jar;
#[path = "steps/list_collect.rs"]
mod list_collect;
#[path = "steps/locale.rs"]
mod locale;
#[path = "steps/object.rs"]
mod object;
#[path = "steps/plan_refusal.rs"]
mod plan_refusal;
#[path = "steps/stream.rs"]
mod stream;
#[path = "../../../rust/tests/steps/support.rs"]
mod support;
#[path = "steps/ticks.rs"]
mod ticks;
#[path = "steps/typed_errors.rs"]
mod typed_errors;
#[path = "steps/violations.rs"]
mod violations;

use support::{batch_response, serve_loopback, unserved_widget_methods};

/// The name the scenarios give a span status.
fn status_name(status: SpanStatus) -> &'static str {
    match status {
        SpanStatus::Ok => "ok",
        SpanStatus::Error => "error",
        SpanStatus::Unset => "unset",
    }
}

/// The name the scenarios give the kind of a page failure.
fn page_kind_name(kind: PageKind) -> &'static str {
    match kind {
        PageKind::CursorInvalid => "cursor_invalid",
        PageKind::CursorExpired => "cursor_expired",
        PageKind::CursorQueryMismatch => "cursor_query_mismatch",
        PageKind::Rpc => "rpc",
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("the recorder is never poisoned")
}

/// A batch the caller opened and has not read yet.
type OpenedBatch = Arc<Handle<Vec<Result<L2Widget, Error>>>>;

/// What one request carried.
#[derive(Debug, Clone)]
struct Seen {
    traceparent: String,
    /// The `authorization` header; empty when the request carried none.
    authorization: String,
    /// The `baggage` header; absent when the request carried none.
    baggage: Option<String>,
    /// The `accept-language` header; absent when the request carried none.
    accept_language: Option<String>,
    /// The `x-client-sdk` header; absent when the request carried none.
    client_sdk: Option<String>,
    timeout_ms: u64,
    /// The page size a list request asked for; zero for any other request or
    /// none asked.
    page_size: u32,
}

/// The Connect code, the service code and the further details a call is
/// refused with.
type Refusal = (ErrorCode, ErrorInfo, Vec<ErrorDetail>);

/// The server's script and record, the caller's credential source and the
/// caller's span record.
#[derive(Debug, Default)]
struct Shared {
    widgets: Mutex<HashMap<String, String>>,
    /// The kind of each widget, by widget id; empty for a widget with none.
    kinds: Mutex<HashMap<String, String>>,
    /// The widgets `GetWidget` refuses, by id, with the Connect code, the
    /// service code and the further details it refuses them with.
    refused_widgets: Mutex<HashMap<String, Refusal>>,
    /// The whole seconds the refusal of a widget names in its `retry-after`,
    /// by id; a refusal with none names no wait.
    refused_waits: Mutex<HashMap<String, u64>>,
    /// How long the widgets server takes to answer each widget, in
    /// milliseconds.
    widget_delay_ms: AtomicU64,
    /// The `baggage` header every widget answer carries.
    answer_baggage: Mutex<Option<String>>,
    /// The locale the caller's session names.
    locale: Mutex<Option<String>>,
    /// The head of the request the public lane received, lowercased.
    public_head: Mutex<Option<String>>,
    /// The pages the numbers server serves; the cursor `cN` names page `N`.
    pages: Mutex<Vec<Vec<u32>>>,
    /// The pages of parts each widget has, by widget id; the cursor `cN` names
    /// page `N`.
    parts: Mutex<HashMap<String, Vec<Vec<String>>>>,
    /// How long the numbers server takes to answer each page, in milliseconds.
    page_delay_ms: AtomicU64,
    /// The cursors of the numbers page reads dropped before they were
    /// answered, and of those answered.
    pages_aborted: Mutex<Vec<String>>,
    pages_answered: Mutex<Vec<String>>,
    /// The methods of the widget calls dropped before they were answered, and
    /// of those answered.
    calls_aborted: Mutex<Vec<String>>,
    calls_answered: Mutex<Vec<String>>,
    /// How many ticks the events server sends.
    ticks: AtomicU32,
    /// How long the events server waits before each tick, in milliseconds.
    tick_ms: AtomicU64,
    seen: Mutex<Vec<Seen>>,
    /// Requests the server still refuses as unavailable.
    refusals: AtomicUsize,
    /// Requests the server still refuses as unauthenticated.
    unauthenticated: AtomicUsize,
    /// Requests the server still throttles as resource exhausted.
    exhausted: AtomicUsize,
    /// Requests the server still admits before it starts throttling.
    admitted: AtomicUsize,
    /// The whole seconds each throttle names in its `retry-after`.
    retry_after_s: AtomicU64,
    /// Requests the server still fails as internal.
    failing: AtomicUsize,
    /// How many times the host was told a server refused the caller.
    told: AtomicUsize,
    /// Whether the caller's credential source can no longer answer.
    source_broken: AtomicBool,
    /// The revision cache of the caller's env.
    revisions: Revisions,
    /// The subject the server switches the caller to while it handles a request.
    switch_to: Mutex<Option<String>>,
    /// The subject the server switches the caller to while it handles the
    /// request for the page at this zero-based index.
    switch_on_page: Mutex<Option<(usize, String)>>,
    /// The credential the caller's source answers with.
    credential: Mutex<Credential>,
    /// Whether the caller presents no credential at all.
    anonymous: AtomicBool,
    /// The `authorization` value the server gives the caller's source while it
    /// handles a request.
    refresh_to: Mutex<Option<Vec<u8>>>,
    /// How many times the caller's source was read.
    reads: AtomicUsize,
    /// How many times the caller's source was asked to refresh.
    refreshes: AtomicUsize,
    /// What the caller's source answers when it is asked to refresh.
    on_refresh: Mutex<OnRefresh>,
    /// How long the caller's source takes to answer, in milliseconds.
    credential_delay_ms: AtomicU64,
    /// Whether the events server refuses its stream as unauthenticated after
    /// its first tick.
    refuse_after_tick: AtomicBool,
    /// The subject the source answers with from its second read on.
    change_before_send: Mutex<Option<String>>,
    /// Every span the caller's tracer opened, and every one it ended.
    starts: Mutex<Vec<SpanStart>>,
    ends: Mutex<Vec<SpanEnd>>,
    started: AtomicBool,
    /// The zero-based page whose cursor the numbers server refuses as expired.
    expire_at_page: Mutex<Option<usize>>,
    /// Whether the numbers server answers with bytes no decoder reads.
    garble: AtomicBool,
    /// Whether the caller's tracer declines to record: its sink gives no span.
    silent: AtomicBool,
}

/// What the caller's credential source answers when a server refused its
/// credential and the core asks it to refresh.
#[derive(Debug, Default, Clone)]
enum OnRefresh {
    /// The same caller with a renewed `authorization`.
    #[default]
    Renew,
    /// Nothing new: the credential it answered last still stands.
    Unchanged,
    /// Another caller.
    Another(Identity),
}

/// The revision cache of the caller's env, shown by whether it holds a chain.
#[derive(Clone, Default)]
struct Revisions(RevisionCache);

impl fmt::Debug for Revisions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Revisions")
            .field("empty", &self.0.is_empty())
            .finish()
    }
}

/// Spends one of the refusals `owed` still counts; whether one was owed.
fn spend(owed: &AtomicUsize) -> bool {
    let mut left = owed.load(Ordering::SeqCst);
    while left > 0 {
        match owed.compare_exchange(left, left - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => left = now,
        }
    }
    false
}

impl Shared {
    /// Records what `ctx` carried, then answers the failure the script still
    /// owes, if any. Every service of the lane's server admits its requests
    /// through here.
    fn admit(&self, ctx: &RequestContext) -> Result<(), ConnectError> {
        self.admit_sized(ctx, 0)
    }

    /// Refuses the cursor of the page the scripted expiry names.
    fn refuse_expired(&self, index: usize, emitter: &str) -> Result<(), ConnectError> {
        if *lock(&self.expire_at_page) != Some(index) {
            return Ok(());
        }
        Err(with_error_info(
            ConnectError::new(ErrorCode::FailedPrecondition, "the cursor expired"),
            &ErrorInfo {
                code: "CURSOR_EXPIRED".into(),
                emitter: emitter.into(),
                ..Default::default()
            },
        ))
    }

    /// [`Shared::admit`] for a list request that asked for `page_size`.
    fn admit_sized(&self, ctx: &RequestContext, page_size: u32) -> Result<(), ConnectError> {
        lock(&self.seen).push(Seen {
            traceparent: header(ctx, "traceparent"),
            authorization: header(ctx, "authorization"),
            baggage: optional_header(ctx, "baggage"),
            accept_language: optional_header(ctx, "accept-language"),
            client_sdk: optional_header(ctx, "x-client-sdk"),
            timeout_ms: header(ctx, "connect-timeout-ms")
                .parse()
                .unwrap_or_default(),
            page_size,
        });
        let refreshed = lock(&self.refresh_to).take();
        if let Some(authorization) = refreshed {
            lock(&self.credential).headers = vec![("authorization".to_owned(), authorization)];
        }
        if spend(&self.unauthenticated) {
            return Err(ConnectError::unauthenticated("the caller is not signed in"));
        }
        if spend(&self.refusals) {
            return Err(ConnectError::unavailable("the server is down"));
        }
        if spend(&self.failing) {
            return Err(ConnectError::internal("the server failed"));
        }
        if !spend(&self.admitted) && spend(&self.exhausted) {
            let retry_after = HeaderValue::from(self.retry_after_s.load(Ordering::SeqCst));
            let mut headers = HeaderMap::new();
            headers.insert(http::header::RETRY_AFTER, retry_after);
            return Err(
                ConnectError::resource_exhausted("the server is throttling").with_headers(headers)
            );
        }
        Ok(())
    }

    /// Switches the caller to `subject`.
    fn switch_caller(&self, subject: &str) {
        let mut credential = lock(&self.credential);
        *credential = as_subject(&credential, subject);
    }

    /// Switches the caller when the script says to switch on any request.
    fn switch_if_scripted(&self) {
        let scripted = lock(&self.switch_to).take();
        if let Some(subject) = scripted {
            self.switch_caller(&subject);
        }
    }

    /// Switches the caller when the script says to switch on page `index`.
    fn switch_if_scripted_on_page(&self, index: usize) {
        let mut scripted = lock(&self.switch_on_page);
        if scripted.as_ref().is_some_and(|(page, _)| *page == index) {
            let subject = scripted.take().map(|(_, subject)| subject);
            drop(scripted);
            if let Some(subject) = subject {
                self.switch_caller(&subject);
            }
        }
    }
}

fn as_subject(credential: &Credential, subject: &str) -> Credential {
    let mut changed = credential.clone();
    changed.identity.subject = subject.to_owned();
    changed
}

/// The caller's tracer sink: records every span the core opens and ends, and
/// is recording, so each span carries an id of its own.
struct Recorder(Arc<Shared>);

impl SpanSink for Recorder {
    fn start(&self, span: &SpanStart) -> SpanStarted {
        if self.0.silent.load(Ordering::SeqCst) {
            return SpanStarted::default();
        }
        lock(&self.0.starts).push(span.clone());
        let parent = span.parent.as_deref().and_then(Traceparent::parse);
        SpanStarted::recording(
            Traceparent::mint(parent.as_ref())
                .expect("the test host has a secure random source")
                .to_string(),
        )
    }

    fn end(&self, end: &SpanEnd) {
        if self.0.silent.load(Ordering::SeqCst) {
            return;
        }
        lock(&self.0.ends).push(end.clone());
    }
}

#[derive(Clone)]
struct Service(Arc<Shared>);

impl WidgetsService for Service {
    async fn get_widget<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, GetWidgetRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<GetWidgetResponse> + Send + use<'a>> {
        let asked = request.to_owned_message();
        let admitted = self.0.admit(&ctx);
        if admitted.is_ok() {
            self.0.switch_if_scripted();
        }
        let delay = self.0.widget_delay_ms.load(Ordering::SeqCst);
        let mut watch = AbortWatch {
            aborted: &self.0.calls_aborted,
            answered_log: &self.0.calls_answered,
            key: GET_WIDGET,
            answered: false,
        };
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        watch.answered = true;
        admitted?;
        if let Some((code, info, details)) = lock(&self.0.refused_widgets).get(&asked.id).cloned() {
            let mut refusal =
                with_error_info(ConnectError::new(code, "the widget is refused"), &info);
            refusal.details.extend(details);
            if let Some(seconds) = lock(&self.0.refused_waits).get(&asked.id) {
                refusal
                    .response_headers_mut()
                    .insert(http::header::RETRY_AFTER, HeaderValue::from(*seconds));
            }
            return Err(refusal);
        }
        let name = lock(&self.0.widgets)
            .get(&asked.id)
            .cloned()
            .ok_or_else(|| ConnectError::not_found("no such widget"))?;
        let mut response = widget_response(&asked.id, &name);
        if let Some(kind) = lock(&self.0.kinds).get(&asked.id) {
            response.widget = api_bones_contract_rust::Widget {
                kind: kind.clone(),
                ..widget(&asked.id, &name)
            }
            .into();
        }
        match lock(&self.0.answer_baggage).clone() {
            Some(baggage) => Ok(Response::new(response).with_header("baggage", baggage)),
            None => Response::ok(response),
        }
    }

    async fn batch_get_widgets<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, BatchGetWidgetsRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<BatchGetWidgetsResponse> + Send + use<'a>> {
        let asked = request.to_owned_message();
        self.0.admit(&ctx)?;
        self.0.switch_if_scripted();
        let response = {
            let widgets = lock(&self.0.widgets);
            batch_response(&asked.ids, |id| {
                widgets.get(id).map(|name| widget(id, name))
            })
        };
        Response::ok(response)
    }

    async fn list_widget_parts<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListWidgetPartsRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<ListWidgetPartsResponse> + Send + use<'a>> {
        let asked = request.to_owned_message();
        let page = asked.page.clone().into_option().unwrap_or_default();
        self.0.admit_sized(&ctx, page.page_size)?;
        if !lock(&self.0.widgets).contains_key(&asked.widget_id) {
            return Err(ConnectError::not_found("no such widget"));
        }
        if unchanged(&ctx, &page.cursor) {
            return Ok(Response::new(ListWidgetPartsResponse::default())
                .with_header("bones-not-modified", "1"));
        }
        let index = paged_index(&page.cursor);
        self.0.refuse_expired(index, "widgets")?;
        let pages = lock(&self.0.parts)
            .get(&asked.widget_id)
            .cloned()
            .unwrap_or_default();
        Response::ok(parts_response(&pages, index))
    }

    unserved_widget_methods!(
        "the feature serves only GetWidget, BatchGetWidgets and ListWidgetParts",
        serving list_widget_parts
    );
}

/// The method name `GetWidget` is observed by.
const GET_WIDGET: &str = "WidgetsService/GetWidget";

/// Records whether the server was dropped from a request while it waited to
/// answer: the server drops the request's future when the caller abandons the
/// request.
struct AbortWatch<'a> {
    aborted: &'a Mutex<Vec<String>>,
    answered_log: &'a Mutex<Vec<String>>,
    key: &'a str,
    answered: bool,
}

impl Drop for AbortWatch<'_> {
    fn drop(&mut self) {
        let list = if self.answered {
            self.answered_log
        } else {
            self.aborted
        };
        lock(list).push(self.key.to_owned());
    }
}

/// The `NumbersService` of the lane's server.
#[derive(Clone)]
struct NumbersServer(Arc<Shared>);

impl NumbersServer {
    /// The page the cursor `cN` names, page `N`; `None` when the server is
    /// set to garble its answers.
    async fn page(&self, cursor: &str) -> Result<Option<Numbered>, ConnectError> {
        let index = paged_index(cursor);
        self.0.switch_if_scripted_on_page(index);
        let delay = self.0.page_delay_ms.load(Ordering::SeqCst);
        let mut watch = AbortWatch {
            aborted: &self.0.pages_aborted,
            answered_log: &self.0.pages_answered,
            key: cursor,
            answered: false,
        };
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        watch.answered = true;
        self.0.refuse_expired(index, "numbers")?;
        if self.0.garble.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let pages = lock(&self.0.pages).clone();
        Ok(Some(numbered(&pages, index)))
    }
}

impl NumbersService for NumbersServer {
    async fn list_no_side_effects<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListNoSideEffectsRequest>,
    ) -> ServiceResult<impl Encodable<ListNoSideEffectsResponse> + Send + use<'a>> {
        let request = request.to_owned_message();
        let page = request.page.clone().into_option().unwrap_or_default();
        self.0.admit_sized(&ctx, page.page_size)?;
        if unchanged(&ctx, &page.cursor) {
            return Ok(
                Response::new(NumbersBody::Page(ListNoSideEffectsResponse::default()))
                    .with_header("bones-not-modified", "1"),
            );
        }
        Response::ok(numbers_body(self.page(&page.cursor).await?, |n| {
            ListNoSideEffectsResponse {
                items: n.items,
                page: n.page.into(),
                ..Default::default()
            }
        }))
    }

    async fn list_idempotent<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListIdempotentRequest>,
    ) -> ServiceResult<impl Encodable<ListIdempotentResponse> + Send + use<'a>> {
        self.0.admit(&ctx)?;
        let page = request
            .to_owned_message()
            .page
            .into_option()
            .unwrap_or_default();
        Response::ok(numbers_body(self.page(&page.cursor).await?, |n| {
            ListIdempotentResponse {
                items: n.items,
                page: n.page.into(),
                ..Default::default()
            }
        }))
    }

    async fn list<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListRequest>,
    ) -> ServiceResult<impl Encodable<ListResponse> + Send + use<'a>> {
        self.0.admit(&ctx)?;
        let page = request
            .to_owned_message()
            .page
            .into_option()
            .unwrap_or_default();
        Response::ok(numbers_body(self.page(&page.cursor).await?, |n| {
            ListResponse {
                items: n.items,
                page: n.page.into(),
                ..Default::default()
            }
        }))
    }
}

/// A widgets client the caller opened, shown by what it is.
struct OpenedWidgets {
    client: api_bones_test_service_l2::WidgetsClient,
}

impl fmt::Debug for OpenedWidgets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpenedWidgets(WidgetsClient)")
    }
}

/// The numbers client of the SDK the caller opened, shown by what it is.
struct OpenedNumbers {
    client: api_bones_test_service_l2::NumbersClient,
}

impl fmt::Debug for OpenedNumbers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpenedNumbers(NumbersClient)")
    }
}

/// A second loopback address of the lane's server and the connections it has
/// accepted.
#[derive(Debug)]
struct OtherAddress {
    url: String,
    accepted: Arc<AtomicUsize>,
}

/// Listens on a fresh loopback port, counting each connection and relaying it to
/// `server`. The listener lives as long as the process: connections are shared
/// by origin for that long, so its port must not serve a later scenario.
async fn relay(server: SocketAddr) -> OtherAddress {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the loopback relay binds");
    let address = listener
        .local_addr()
        .expect("the loopback relay has an address");
    let accepted = Arc::new(AtomicUsize::new(0));
    let counted = accepted.clone();
    tokio::spawn(async move {
        while let Ok((mut inbound, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut outbound = tokio::net::TcpStream::connect(server)
                    .await
                    .expect("the lane's server accepts");
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            });
        }
    });
    OtherAddress {
        url: format!("http://{address}"),
        accepted,
    }
}

/// The numbers client of the caller's one session, shown by what it is.
struct Session<T>(T);

impl<T> fmt::Debug for Session<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session(NumbersClient)")
    }
}

#[derive(Debug, Default, cucumber::World)]
#[world(init = Self::prepared)]
pub struct SdkCallWorld {
    /// The client whose session the scenario ends.
    session: Option<Session<api_bones_test_service_l2::NumbersClient>>,
    /// The widgets client of the SDK the scenario opened from the caller's
    /// session.
    opened_widgets: Option<OpenedWidgets>,
    /// The numbers client of the SDK the scenario opened from the caller's
    /// session.
    opened_numbers: Option<OpenedNumbers>,
    /// The widgets client the scenario opened without the other clients.
    widgets_alone: Option<OpenedWidgets>,
    shared: Arc<Shared>,
    address: Option<SocketAddr>,
    server: Option<tokio::task::JoinHandle<()>>,
    /// The server a redirect points at; its backlog holds every connection
    /// made to it.
    second_server: Option<std::net::TcpListener>,
    trace: Option<String>,
    /// The `baggage` text the caller's calls carry.
    pub(crate) baggage: Option<String>,
    /// The widget the caller got.
    widget: Option<L2Widget>,
    /// The per-id results of the batch the caller got.
    batch: Vec<Result<L2Widget, Error>>,
    /// The batch the caller opened and has not read yet.
    opened_batch: Option<OpenedBatch>,
    /// The results of the widget calls the caller made at once.
    concurrent: Vec<Result<L2Widget, Error>>,
    /// The pages of numbers the caller read, in order.
    pages_read: Vec<Vec<u32>>,
    /// The pages of widget parts the caller received, by part name.
    part_pages: Vec<Vec<String>>,
    /// The `traceparent` of the span of the list walk.
    walk_span: Option<String>,
    /// Whether the walk gave nothing more after it ended.
    walk_over: bool,
    /// The numbers of the pages the caller received, in order.
    items_read: Vec<u32>,
    /// Every number of the list the caller collected whole.
    collected: Option<list_collect::Collected>,
    /// The first page the caller read on its own.
    first_page: Option<Page<Number>>,
    /// The list the caller opened and reads page by page.
    list: Option<Arc<Handle<Page<Number>>>>,
    /// The read of the next page of the list that is still waiting for its
    /// page.
    pending: Option<tokio::task::JoinHandle<Result<Option<Page<Number>>, Error>>>,
    /// What the pending read returned once it finished.
    pending_read: Option<Result<Option<Page<Number>>, Error>>,
    /// The widget call that is still waiting for its answer.
    pending_call: Option<tokio::task::JoinHandle<Result<L2Widget, Error>>>,
    /// What the first page of a numbers list opened after the scenario's
    /// calls returned.
    probe: Option<Result<Option<Page<Number>>, Error>>,
    /// The ticks the caller received.
    ticks: Vec<Tick>,
    /// The watch the caller opened and reads tick by tick.
    watch: Option<api_bones_sdk::lane::Stream<Tick>>,
    /// Whether the watch gave nothing more after it ended.
    watch_over: bool,
    /// The pages that filled the revision cache, as the caller still holds
    /// them.
    held: Vec<Page<Number>>,
    /// The pages of the widget's parts that filled the revision cache, as the
    /// caller still holds them.
    held_parts: Vec<Page<WidgetPart>>,
    /// Every caller that filled the revision cache, in order.
    cache_owners: Vec<Identity>,
    /// Whether each page the caller read came from the revision cache.
    pages_cached: Vec<bool>,
    /// What the call whose refusal arguments are read answered.
    typed_answer: Option<Result<L2Widget, Error>>,
    /// Why the call, the chunk, a page or a tick was refused.
    refusal: Option<Error>,
    /// What the last static function or constant the caller used answered.
    static_answer: Option<u32>,
    /// The session the opener package opened over the caller's jar.
    opener_session: Option<String>,
    /// What the static rack's store answered when read back after it was given a value.
    rack_store_held: Option<Option<String>>,
    /// Whether the static rack answered that it is empty.
    rack_empty: Option<bool>,
    /// What the whole-message export answered to the eight fields it was sent.
    echoed: Option<api_bones_test_service_l2::EightFields>,
    /// The page size the caller's numbers client asks for when a call names
    /// none.
    default_page_size: Option<u32>,
    /// The scenario's other address of the server, once asked for.
    other_address: Option<OtherAddress>,
    /// The views and the client of the object scenarios.
    objects: object::Objects,
    /// The base address the caller's clients are built at instead of the
    /// lane's server, when a scenario names one.
    fleet_base: Option<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
    /// The fixture server of a call refused over a cookie jar.
    jar: jar::JarServer,
}

brefwiz_cucumber_steps::refusal_ledger!(SdkCallWorld, refusals);

impl Drop for SdkCallWorld {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

impl SdkCallWorld {
    fn seen(&self) -> Vec<Seen> {
        lock(&self.shared.seen).clone()
    }
}

/// A lane server listening before any scenario asks for one, with the script
/// and record it serves. One scenario owns it.
struct Rig {
    shared: Arc<Shared>,
    server: tokio::task::JoinHandle<()>,
    address: SocketAddr,
}

/// The servers filled in the background while the passes run.
static RIGS: OnceLock<Arc<WarmupPool<Rig>>> = OnceLock::new();

/// How many servers the pool holds ahead of the scenarios.
const RIG_BATCH: usize = 128;

/// How many fillers start them.
const RIG_FILLERS: usize = 8;

/// Serves the `WidgetsService`, `NumbersService` and `EventsService` services
/// over `shared` on one loopback address.
async fn listen(shared: &Arc<Shared>) -> (tokio::task::JoinHandle<()>, SocketAddr) {
    shared.started.store(true, Ordering::SeqCst);
    let router = WidgetsServiceExt::register(Arc::new(Service(shared.clone())), Router::new());
    let router = NumbersServiceExt::register(Arc::new(NumbersServer(shared.clone())), router);
    let router = EventsServiceExt::register(Arc::new(ticks::EventsServer(shared.clone())), router);
    serve_loopback(router).await
}

/// Starts filling the server pool the scenarios draw from. Each test target
/// calls it once, inside its runtime, before its passes run.
pub fn fill_rigs() {
    let pool = WarmupPool::spawn(
        || async {
            let shared = Arc::<Shared>::default();
            let (server, address) = listen(&shared).await;
            Some(Rig {
                shared,
                server,
                address,
            })
        },
        RIG_BATCH,
        RIG_FILLERS,
        |filler| {
            tokio::spawn(filler);
        },
    );
    assert!(RIGS.set(pool).is_ok(), "one run per test target");
}

impl SdkCallWorld {
    /// A world over a pooled server, or an empty one whose server starts at the
    /// first step that needs it when the pool has none ready.
    fn prepared() -> Self {
        let mut world = Self::default();
        if let Some(rig) = RIGS.get().and_then(|pool| pool.take()) {
            world.shared = rig.shared;
            world.address = Some(rig.address);
            world.server = Some(rig.server);
        }
        world
    }
}

/// Starts the lane's server once, unless the world already holds one.
async fn serve(world: &mut SdkCallWorld) {
    if world.shared.started.load(Ordering::SeqCst) {
        return;
    }
    let (server, address) = listen(&world.shared).await;
    world.address = Some(address);
    world.server = Some(server);
}

/// Where the lane's server listens.
fn base_url(world: &SdkCallWorld) -> String {
    if let Some(base) = &world.fleet_base {
        return base.clone();
    }
    let address = world.address.expect("a Given started the lane's server");
    format!("http://{address}")
}

/// What the caller's credential source answers to one read.
async fn read_credential(shared: &Shared, ask: CredentialAsk) -> Result<Credential, ConnectError> {
    let delay = shared.credential_delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    if shared.source_broken.load(Ordering::SeqCst) {
        return Err(ConnectError::unavailable("the credential source is down"));
    }
    if ask.refresh {
        shared.refreshes.fetch_add(1, Ordering::SeqCst);
        let renewed = match lock(&shared.on_refresh).clone() {
            OnRefresh::Unchanged => return Ok(lock(&shared.credential).clone()),
            OnRefresh::Renew => None,
            OnRefresh::Another(identity) => Some(identity),
        };
        let mut credential = lock(&shared.credential);
        credential.headers = vec![("authorization".to_owned(), b"Bearer refreshed".to_vec())];
        if let Some(identity) = renewed {
            credential.identity = identity;
        }
        return Ok(credential.clone());
    }
    let read = shared.reads.fetch_add(1, Ordering::SeqCst);
    let credential = lock(&shared.credential).clone();
    Ok(match lock(&shared.change_before_send).as_deref() {
        Some(subject) if read >= 1 => as_subject(&credential, subject),
        _ => credential,
    })
}

/// What every call of the lane's clients runs in: the caller's credential
/// source, re-read before every send, and the span record.
fn call_env(world: &SdkCallWorld) -> CallEnv {
    let shared = world.shared.clone();
    let told = world.shared.clone();
    let env = if shared.anonymous.load(Ordering::SeqCst) {
        CallEnv::anonymous()
    } else {
        CallEnv::new(move |ask: CredentialAsk| {
            let shared = shared.clone();
            async move { read_credential(&shared, ask).await }
        })
    };
    let named = world.shared.clone();
    env.with_locale(move || lock(&named.locale).clone())
        .with_tracer(Tracer::new(Arc::new(Recorder(world.shared.clone()))))
        .with_revision_cache(world.shared.revisions.0.clone())
        .on_unauthenticated(Arc::new(move || {
            told.told.fetch_add(1, Ordering::SeqCst);
        }))
}

/// `numbers` as the comma-separated list the feature names a page with.
fn join_numbers(numbers: &[u32]) -> String {
    numbers
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn numbers(list: &str) -> Vec<u32> {
    list.split(',')
        .filter(|number| !number.is_empty())
        .map(|number| number.parse().expect("a number"))
        .collect()
}

#[given(expr = "the widgets server has the widget {string} named {string}")]
async fn given_widget(world: &mut SdkCallWorld, id: String, name: String) {
    lock(&world.shared.widgets).insert(id, name);
    serve(world).await;
}

#[given(expr = "the widgets server has the widgets {string} named {string}")]
async fn given_widgets(world: &mut SdkCallWorld, ids: String, name: String) {
    for id in ids.split(',') {
        lock(&world.shared.widgets).insert(id.to_owned(), name.clone());
    }
    serve(world).await;
}

#[given(expr = "the widget {string} has the parts {string}")]
fn given_parts(world: &mut SdkCallWorld, id: String, pages: String) {
    let pages = pages
        .split('|')
        .map(|page| page.split(',').map(str::to_owned).collect())
        .collect();
    lock(&world.shared.parts).insert(id, pages);
}

#[given(expr = "the numbers server has the pages {string}")]
async fn given_pages(world: &mut SdkCallWorld, pages: String) {
    *lock(&world.shared.pages) = pages.split('|').map(numbers).collect();
    serve(world).await;
}

#[given(expr = "the widgets server takes {int} ms to answer each widget")]
fn given_widget_delay(world: &mut SdkCallWorld, millis: u64) {
    world.shared.widget_delay_ms.store(millis, Ordering::SeqCst);
}

#[given(expr = "the numbers server takes {int} ms to answer each page")]
fn given_page_delay(world: &mut SdkCallWorld, millis: u64) {
    world.shared.page_delay_ms.store(millis, Ordering::SeqCst);
}

#[given(expr = "the widgets server fails the first {int} requests as internal")]
fn given_failing(world: &mut SdkCallWorld, failures: usize) {
    world.shared.failing.store(failures, Ordering::SeqCst);
}

#[given(expr = "the widgets server refuses the first {int} requests as unavailable")]
fn given_refusals(world: &mut SdkCallWorld, refusals: usize) {
    world.shared.refusals.store(refusals, Ordering::SeqCst);
}

#[given(
    expr = "the widgets server refuses the first {int} requests as resource exhausted with a Retry-After of {int} seconds"
)]
fn given_throttled(world: &mut SdkCallWorld, refusals: usize, seconds: u64) {
    world.shared.retry_after_s.store(seconds, Ordering::SeqCst);
    world.shared.exhausted.store(refusals, Ordering::SeqCst);
}

#[given(
    expr = "the widgets server admits {int} requests then refuses the rest as resource exhausted with a Retry-After of {int} seconds"
)]
fn given_rate_limit(world: &mut SdkCallWorld, admitted: usize, seconds: u64) {
    world.shared.retry_after_s.store(seconds, Ordering::SeqCst);
    world.shared.admitted.store(admitted, Ordering::SeqCst);
    world.shared.exhausted.store(usize::MAX, Ordering::SeqCst);
}

#[given(expr = "the SDK caller is {string} of organization {string}")]
fn given_caller(world: &mut SdkCallWorld, subject: String, org: String) {
    *lock(&world.shared.credential) = Credential {
        identity: Identity { subject, org },
        headers: vec![("authorization".to_owned(), b"Bearer caller".to_vec())],
    };
}

#[given(expr = "the numbers client defaults to the page size {int}")]
fn given_default_page_size(world: &mut SdkCallWorld, size: u32) {
    world.default_page_size = Some(size);
}

#[given("the caller is anonymous")]
fn given_anonymous(world: &mut SdkCallWorld) {
    world.shared.anonymous.store(true, Ordering::SeqCst);
}

#[given(expr = "the caller switches to {string} of organization {string}")]
fn caller_switches(world: &mut SdkCallWorld, subject: String, org: String) {
    world
        .shared
        .credential
        .lock()
        .expect("the recorder is never poisoned")
        .identity = Identity { subject, org };
}

#[given("the caller's token is refreshed")]
fn when_token_refreshed(world: &mut SdkCallWorld) {
    lock(&world.shared.credential).headers =
        vec![("authorization".to_owned(), b"Bearer refreshed".to_vec())];
}

#[given(expr = "the server refreshes the caller's token to {string} while it handles a request")]
fn given_refresh_on_request(world: &mut SdkCallWorld, authorization: String) {
    *lock(&world.shared.refresh_to) = Some(authorization.into_bytes());
}

#[given(expr = "the caller is inside the trace {string} at the span {string}")]
fn given_trace(world: &mut SdkCallWorld, trace: String, span: String) {
    world.trace = Some(format!("00-{trace}-{span}-01"));
}

#[given(expr = "the caller's identity changes to {string} before the first send")]
fn given_change_before_send(world: &mut SdkCallWorld, subject: String) {
    *lock(&world.shared.change_before_send) = Some(subject);
}

#[given(expr = "the server switches the caller to {string} while it handles a request")]
fn given_switch(world: &mut SdkCallWorld, subject: String) {
    *lock(&world.shared.switch_to) = Some(subject);
}

#[given(
    expr = "the server switches the caller to {string} while it handles the request for page {int}"
)]
fn given_switch_on_page(world: &mut SdkCallWorld, subject: String, page: usize) {
    *lock(&world.shared.switch_on_page) = Some((page - 1, subject));
}

#[given(expr = "the {word} server refuses the first {int} requests as unauthenticated")]
fn given_unauthenticated(world: &mut SdkCallWorld, _service: String, refusals: usize) {
    world
        .shared
        .unauthenticated
        .store(refusals, Ordering::SeqCst);
}

#[given("the caller's credential source cannot answer")]
fn given_source_broken(world: &mut SdkCallWorld) {
    world.shared.source_broken.store(true, Ordering::SeqCst);
}

/// A source that rejects and one that cannot answer are one failure to the
/// core: it answers nothing.
#[given("the caller's credential source rejects")]
fn given_source_rejects(world: &mut SdkCallWorld) {
    world.shared.source_broken.store(true, Ordering::SeqCst);
}

#[given(expr = "the credential source answers a credential with the header {string}")]
fn given_credential_header(world: &mut SdkCallWorld, header: String) {
    lock(&world.shared.credential)
        .headers
        .push((header, b"from-the-credential".to_vec()));
}

#[given(expr = "the caller's credential source answers after {int} ms")]
fn given_source_slow(world: &mut SdkCallWorld, millis: u64) {
    world
        .shared
        .credential_delay_ms
        .store(millis, Ordering::SeqCst);
}

#[given("the caller's credential source answers the same credential when asked to refresh")]
fn given_refresh_unchanged(world: &mut SdkCallWorld) {
    *lock(&world.shared.on_refresh) = OnRefresh::Unchanged;
}

#[given(
    expr = "the caller's credential source answers {string} of organization {string} when asked to refresh"
)]
fn given_refresh_another(world: &mut SdkCallWorld, subject: String, org: String) {
    *lock(&world.shared.on_refresh) = OnRefresh::Another(Identity { subject, org });
}

#[given(expr = "the numbers server has {int} pages of {int} numbers each")]
async fn given_sized_pages(world: &mut SdkCallWorld, pages: u32, size: u32) {
    *lock(&world.shared.pages) = (0..pages)
        .map(|page| (page * size + 1..=(page + 1) * size).collect())
        .collect();
    serve(world).await;
}

/// One complete walk of the numbers list that is not the call under test and
/// need not leave anything in the revision cache.
#[given("the caller has walked the numbers list through the SDK")]
async fn given_walked_numbers(world: &mut SdkCallWorld) {
    let list = open_numbers(world).await;
    hold_filling_walk(world, &list, false).await;
}

/// What the caller held of the walk is gone; the revision cache alone keeps
/// the chain.
#[given("the caller dropped every page and the host collected its garbage")]
fn given_pages_dropped(world: &mut SdkCallWorld) {
    world.held.clear();
    world.held_parts.clear();
}

/// Walks `list` to its end, keeping every page, then forgets what the walk
/// sent, read and recorded: it fills the revision cache and is not the call
/// under test.
async fn hold_filling_walk<T: Send + Sync + 'static>(
    world: &SdkCallWorld,
    list: &Handle<Page<T>>,
    must_fill: bool,
) -> Vec<Page<T>> {
    let mut held = Vec::new();
    while let Some(page) = list.next().await.expect("every page of the filling walk") {
        held.push(page);
    }
    assert!(
        !must_fill || !world.shared.revisions.0.is_empty(),
        "the filling walk left the revision cache empty"
    );
    lock(&world.shared.seen).clear();
    lock(&world.shared.starts).clear();
    lock(&world.shared.ends).clear();
    world.shared.reads.store(0, Ordering::SeqCst);
    world.shared.refreshes.store(0, Ordering::SeqCst);
    held
}

/// One complete walk of the widget's parts fills the revision cache, its pages
/// still held; the walk that fills it is not the call under test.
#[given(expr = "the revision cache holds the parts of the widget {string}")]
async fn given_cached_parts(world: &mut SdkCallWorld, id: String) {
    let owner = lock(&world.shared.credential).identity.clone();
    world.cache_owners.push(owner);
    let client = api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    let list = client.list_widget_parts(id, None);
    let pages = hold_filling_walk(world, &list, true).await;
    world.held_parts.extend(pages);
}

/// Fills the caller env's revision cache the way a caller does: one complete
/// walk of the numbers list through the SDK, its pages still held. The walk
/// that fills it is not the call under test, so what it sent, read and
/// recorded is forgotten.
#[given("the revision cache holds the numbers list")]
async fn given_cached_numbers(world: &mut SdkCallWorld) {
    let owner = lock(&world.shared.credential).identity.clone();
    world.cache_owners.push(owner);
    let list = open_numbers(world).await;
    let pages = hold_filling_walk(world, &list, true).await;
    world.held.extend(pages);
}

/// The same walk as the one that fills the revision cache, through one client
/// that stays the caller's session: the steps after it end that session.
#[given("the caller's session holds the numbers list")]
async fn given_session_holds_numbers(world: &mut SdkCallWorld) {
    let owner = lock(&world.shared.credential).identity.clone();
    world.cache_owners.push(owner);
    let client = api_bones_test_service_l2::NumbersClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI")
        .with_default_page_size(world.default_page_size);
    let list = client.list(None);
    let pages = hold_filling_walk(world, &list, true).await;
    world.held.extend(pages);
    world.session = Some(Session(client));
}

#[given("the caller signs out")]
fn given_signed_out(world: &mut SdkCallWorld) {
    world.shared.source_broken.store(true, Ordering::SeqCst);
}

#[when("the caller signs in again")]
fn when_signed_in(world: &mut SdkCallWorld) {
    world.shared.source_broken.store(false, Ordering::SeqCst);
}

#[when("the caller reads the numbers list through the same session")]
async fn when_read_through_session(world: &mut SdkCallWorld) {
    let client = world
        .session
        .as_ref()
        .expect("a Given opened the caller's session")
        .0
        .clone();
    let list = client.list(None);
    world.refusal = list.next().await.err();
}

#[when(expr = "the caller gets the widget {string} through the SDK")]
async fn when_get(world: &mut SdkCallWorld, id: String) {
    if let Some(alone) = &world.widgets_alone {
        let client = alone.client.clone();
        return get_widget_through(world, &client, id).await;
    }
    // Through the lane proxy: with no lane it is the real client, with one the
    // lane's wrapper answers.
    match WidgetsClientProxy::new(&base_url(world), call_env(world)) {
        Ok(client) => {
            let outcome = in_caller_trace(world, client.get_widget(id)).await;
            keep_widget(world, outcome);
        }
        Err(error) => world.refusal = Some(error),
    }
}

/// The refusal of the call under test.
fn refusal(world: &SdkCallWorld) -> &Error {
    world.refusal.as_ref().expect("the call was refused")
}

#[given(expr = "the caller got the widget {string} once")]
async fn given_got_once(world: &mut SdkCallWorld, id: String) {
    when_get(world, id).await;
    assert!(
        world.refusal.is_none(),
        "the first call succeeds: {:?}",
        world.refusal
    );
}

#[when(expr = "the caller gets the widgets {string} through the SDK in concurrent calls")]
async fn when_get_each_concurrently(world: &mut SdkCallWorld, ids: String) {
    let client = api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    world.concurrent =
        futures_util::future::join_all(ids.split(',').map(|id| client.get_widget(id.to_owned())))
            .await;
}

#[when(
    expr = "the caller gets the widget {string} through the SDK until one call is refused, at most {int} times"
)]
async fn when_get_until_refused(world: &mut SdkCallWorld, id: String, most: usize) {
    let client = api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    world.concurrent = Vec::new();
    for _ in 0..most {
        match client.get_widget(id.clone()).await {
            Ok(widget) => world.concurrent.push(Ok(widget)),
            Err(error) => {
                world.refusal = Some(error);
                break;
            }
        }
    }
}

#[then(
    expr = "the {int} calls before the refusal each answered the widget {string} named {string}"
)]
fn then_answered_before_the_refusal(
    world: &mut SdkCallWorld,
    count: usize,
    id: String,
    name: String,
) {
    assert!(world.refusal.is_some(), "a call was refused");
    assert_eq!(world.concurrent.len(), count);
    for outcome in &world.concurrent {
        let widget = outcome.as_ref().expect("the call succeeded");
        assert_eq!(widget.id, id);
        assert_eq!(widget.name, name);
    }
}

#[given(expr = "the server answers with the baggage {string}")]
fn given_answered_baggage(world: &mut SdkCallWorld, baggage: String) {
    *lock(&world.shared.answer_baggage) = Some(baggage);
}

#[given("the server redirects to a second server")]
async fn given_redirect(world: &mut SdkCallWorld) {
    serve(world).await;
    let second = std::net::TcpListener::bind("127.0.0.1:0").expect("the second server binds");
    second
        .set_nonblocking(true)
        .expect("the second server polls");
    let origin = format!(
        "http://{}",
        second
            .local_addr()
            .expect("the second server has an address")
    );
    let (_task, address) = api_bones_sdk_call_fixture::redirect::serve(origin)
        .await
        .expect("the redirecting server binds");
    world.address = Some(address);
    world.second_server = Some(second);
}

/// A request needs a connection, so a server no one connected to saw none.
#[then(expr = "the second server saw {int} request\\(s)")]
fn then_second_count(world: &mut SdkCallWorld, count: usize) {
    let second = world
        .second_server
        .as_ref()
        .expect("a Given started the second server");
    let connections = std::iter::from_fn(|| second.accept().ok()).count();
    assert_eq!(connections, count);
}

#[given(expr = "the caller carries the baggage {string}")]
fn given_baggage(world: &mut SdkCallWorld, baggage: String) {
    world.baggage = Some(baggage);
}

/// Runs `call` carrying `baggage`, when the caller has any.
pub(crate) async fn in_baggage<T>(
    baggage: Option<String>,
    call: impl std::future::Future<Output = T>,
) -> T {
    match baggage {
        Some(baggage) => {
            let ctx = CallCtx {
                baggage: Some(baggage),
                ..CallCtx::current()
            };
            CallCtx::scope(ctx, call).await
        }
        None => call.await,
    }
}

/// Runs `call` as the caller, in its trace and with its baggage when it has
/// them.
pub(crate) async fn in_caller_trace<T>(
    world: &SdkCallWorld,
    call: impl std::future::Future<Output = T>,
) -> T {
    let ctx = CallCtx {
        traceparent: world.trace.clone(),
        baggage: world.baggage.clone(),
        ..Default::default()
    };
    if ctx.traceparent.is_none() && ctx.baggage.is_none() {
        call.await
    } else {
        CallCtx::scope(ctx, call).await
    }
}

/// Runs the widget call of `client` as the caller, in its trace when it has
/// one, and keeps the widget or the refusal.
async fn get_widget_through(
    world: &mut SdkCallWorld,
    client: &api_bones_test_service_l2::WidgetsClient,
    id: String,
) {
    let outcome = in_caller_trace(world, client.get_widget(id)).await;
    keep_widget(world, outcome);
}

/// Keeps the widget of a call, or its refusal.
fn keep_widget(world: &mut SdkCallWorld, outcome: Result<L2Widget, Error>) {
    match outcome {
        Ok(widget) => world.widget = Some(widget),
        Err(error) => world.refusal = Some(error),
    }
}

/// Opens the SDK from the caller's env at `base`, keeping it or the refusal.
fn open_sdk(world: &mut SdkCallWorld, base: Option<&str>) {
    match ApiBonesSdk::open(&call_env(world), base) {
        Ok(sdk) => {
            world.opened_widgets = Some(OpenedWidgets {
                client: sdk.widgets_client.clone(),
            });
            world.opened_numbers = Some(OpenedNumbers {
                client: sdk.numbers_client.clone(),
            });
        }
        Err(error) => world.refusal = Some(error),
    }
}

#[given(
    "the caller has opened the Api Bones SDK from the caller's session at the address of the server"
)]
fn when_open_at_server(world: &mut SdkCallWorld) {
    let url = base_url(world);
    open_sdk(world, Some(&url));
}

#[given("the caller has opened the widgets client alone")]
fn given_widgets_alone(world: &mut SdkCallWorld) {
    let url = base_url(world);
    let client = api_bones_test_service_l2::WidgetsClient::open(&call_env(world), Some(&url))
        .expect("the lane's server address is a URI");
    world.widgets_alone = Some(OpenedWidgets { client });
}

#[when("the caller opens the Api Bones SDK from the caller's session without a base address")]
fn when_open_without_base(world: &mut SdkCallWorld) {
    open_sdk(world, None);
}

/// The widgets client of the SDK the caller opened.
fn opened_widgets_client(world: &SdkCallWorld) -> api_bones_test_service_l2::WidgetsClient {
    world
        .opened_widgets
        .as_ref()
        .expect("a When opened the SDK")
        .client
        .clone()
}

/// The numbers client of the SDK the caller opened.
fn opened_numbers_client(world: &SdkCallWorld) -> api_bones_test_service_l2::NumbersClient {
    world
        .opened_numbers
        .as_ref()
        .expect("a When opened the SDK")
        .client
        .clone()
}

/// Opens the SDK at the scenario's other address of the server, its numbers
/// client defaulting to `default_page_size`.
async fn open_elsewhere(world: &mut SdkCallWorld, default_page_size: Option<u32>) {
    if world.other_address.is_none() {
        let server = world.address.expect("a Given started the lane's server");
        world.other_address = Some(relay(server).await);
    }
    let url = world.other_address.as_ref().map(|other| other.url.clone());
    world.default_page_size = default_page_size;
    open_sdk(world, url.as_deref());
}

#[given("the caller opens the SDK at another address of the server")]
async fn given_open_elsewhere(world: &mut SdkCallWorld) {
    open_elsewhere(world, None).await;
}

#[given(
    expr = "the caller opens the SDK at another address of the server with the default page size {int}"
)]
async fn given_open_elsewhere_sized(world: &mut SdkCallWorld, size: u32) {
    open_elsewhere(world, Some(size)).await;
}

#[given("the caller opens the SDK")]
fn given_opened(world: &mut SdkCallWorld) {
    let url = base_url(world);
    open_sdk(world, Some(&url));
}

#[given("a second SDK has filled the revision cache with the numbers list")]
async fn given_second_sdk_filled(world: &mut SdkCallWorld) {
    given_cached_numbers(world).await;
}

#[then(expr = "the other address accepted {int} connection\\(s)")]
fn then_other_address_accepted(world: &mut SdkCallWorld, count: usize) {
    let other = world
        .other_address
        .as_ref()
        .expect("a step opened the SDK at another address");
    assert_eq!(other.accepted.load(Ordering::SeqCst), count);
}

#[then(expr = "the server was asked for pages of {int} and then of {int}")]
fn then_asked_page_sizes(world: &mut SdkCallWorld, first: u32, second: u32) {
    assert!(
        !world.pages_read.is_empty(),
        "the second listing answered no page"
    );
    let asked: Vec<u32> = world.seen().iter().map(|seen| seen.page_size).collect();
    assert_eq!(asked, [first, second]);
}

#[given(expr = "the caller has got the widget {string} through the opened SDK")]
#[given(expr = "the caller gets the widget {string} through the opened SDK")]
#[when(expr = "the caller gets the widget {string} through the opened SDK")]
async fn when_get_opened(world: &mut SdkCallWorld, id: String) {
    world.widget = None;
    let client = opened_widgets_client(world);
    match client.get_widget(id).await {
        Ok(widget) => world.widget = Some(widget),
        Err(error) => world.refusal = Some(error),
    }
}

#[given("the caller lists the numbers through the opened SDK")]
#[when("the caller lists the numbers through the opened SDK")]
async fn when_list_opened(world: &mut SdkCallWorld) {
    world.pages_read.clear();
    world.pages_cached.clear();
    let size = world.default_page_size;
    let client = opened_numbers_client(world).with_default_page_size(size);
    list_and_read(world, &client, None).await;
}

/// Lists the numbers at `size` and reads every page.
async fn list_and_read(
    world: &mut SdkCallWorld,
    client: &api_bones_test_service_l2::NumbersClient,
    size: Option<u32>,
) {
    let list = client.list(size);
    read_every_page(world, &list).await;
}

/// Reads `list` to its end, recording each page's numbers, or the refusal
/// that stopped it.
async fn read_every_page(world: &mut SdkCallWorld, list: &Handle<Page<Number>>) {
    loop {
        match list.next().await {
            Ok(Some(page)) => {
                world.pages_cached.push(page.from_cache);
                world
                    .pages_read
                    .push(page.items.iter().map(|number| number.value).collect());
            }
            Ok(None) => return,
            Err(error) => {
                world.refusal = Some(error);
                return;
            }
        }
    }
}

#[then(expr = "the refusal says {string}")]
fn then_refusal_says(world: &mut SdkCallWorld, text: String) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert!(error.message.contains(&text), "refused with {error:?}");
}

#[when(expr = "the caller gets the widgets {string} through the SDK")]
async fn when_batch_get(world: &mut SdkCallWorld, ids: String) {
    let ids: Vec<String> = ids.split(',').map(str::to_owned).collect();
    let client = api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    let baggage = world.baggage.clone();
    let first = in_baggage(baggage, async {
        client.batch_get_widgets(ids).next().await
    })
    .await;
    match first {
        Ok(Some(chunk)) => world.batch = chunk,
        Ok(None) => panic!("the batch delivered no chunk"),
        Err(error) => world.refusal = Some(error),
    }
}

#[given(expr = "the caller has opened a batch of the widgets {string} through the SDK")]
fn given_batch_opened(world: &mut SdkCallWorld, ids: String) {
    let ids: Vec<String> = ids.split(',').map(str::to_owned).collect();
    let client = api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    world.opened_batch = Some(Arc::new(client.batch_get_widgets(ids)));
}

#[when("the caller reads the batch")]
async fn when_batch_read(world: &mut SdkCallWorld) {
    let batch = world
        .opened_batch
        .clone()
        .expect("a Given opened the batch");
    match batch.next().await {
        Ok(Some(chunk)) => world.batch = chunk,
        Ok(None) => panic!("the batch delivered no chunk"),
        Err(error) => world.refusal = Some(error),
    }
}

#[when(expr = "the caller lists the parts of the widget {string} through the SDK")]
async fn when_list_parts(world: &mut SdkCallWorld, id: String) {
    in_baggage(world.baggage.clone(), list_parts(world, id)).await;
}

#[when(
    expr = "the caller lists the parts of the widget {string} with the page size {int} through the SDK"
)]
async fn when_list_parts_sized(world: &mut SdkCallWorld, id: String, size: u32) {
    list_parts_sized(world, id, Some(size)).await;
}

async fn list_parts(world: &mut SdkCallWorld, id: String) {
    list_parts_sized(world, id, None).await;
}

async fn list_parts_sized(world: &mut SdkCallWorld, id: String, size: Option<u32>) {
    let client = api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    let list = client.list_widget_parts(id, size);
    loop {
        match list.next().await {
            Ok(Some(page)) => {
                world.pages_cached.push(page.from_cache);
                world
                    .part_pages
                    .push(page.items.iter().map(|part| part.name.clone()).collect());
            }
            Ok(None) => return,
            Err(error) => {
                world.refusal = Some(error);
                return;
            }
        }
    }
}

async fn open_numbers(world: &SdkCallWorld) -> Handle<Page<Number>> {
    open_numbers_at(world, &base_url(world)).await
}

async fn open_numbers_at(world: &SdkCallWorld, url: &str) -> Handle<Page<Number>> {
    open_numbers_ahead(world, url, None).await
}

/// Opens the list with the pages fetched ahead the caller chose; `None` leaves
/// the SDK's own choice.
async fn open_numbers_ahead(
    world: &SdkCallWorld,
    url: &str,
    prefetch: Option<u8>,
) -> Handle<Page<Number>> {
    let ctx = CallCtx {
        prefetch,
        ..CallCtx::current()
    };
    CallCtx::scope(ctx, async {
        api_bones_test_service_l2::NumbersClient::new(url, call_env(world))
            .expect("the lane's server address is a URI")
            .with_default_page_size(world.default_page_size)
            .list(None)
    })
    .await
}

/// The lane's server under another address: the same server and revisions, a
/// different origin for the caller's cache.
#[given(
    "the caller has opened a list of the numbers at another address of the server through the SDK"
)]
async fn given_list_opened_elsewhere(world: &mut SdkCallWorld) {
    let port = world
        .address
        .expect("a Given started the lane's server")
        .port();
    let list = open_numbers_at(world, &format!("http://localhost:{port}")).await;
    world.walk_span = list.span();
    world.list = Some(Arc::new(list));
}

#[given("the caller has opened a list of the numbers through the SDK")]
async fn given_list_opened(world: &mut SdkCallWorld) {
    let list = open_numbers(world).await;
    world.walk_span = list.span();
    world.list = Some(Arc::new(list));
}

#[given("the caller has opened a list of the numbers without fetching ahead through the SDK")]
async fn given_list_opened_without_prefetch(world: &mut SdkCallWorld) {
    let url = base_url(world);
    let list = open_numbers_ahead(world, &url, Some(0)).await;
    world.walk_span = list.span();
    world.list = Some(Arc::new(list));
}

/// The list's own choice to fetch ahead replaces what the call chose: the
/// call said none, the list then asks for one page ahead.
#[given(
    "the caller has opened a list of the numbers without fetching ahead and then asked it to fetch ahead through the SDK"
)]
async fn given_list_opened_then_asked_ahead(world: &mut SdkCallWorld) {
    let url = base_url(world);
    let opened = open_numbers_ahead(world, &url, Some(0)).await;
    let list = opened.with_prefetch(1);
    world.walk_span = list.span();
    world.list = Some(Arc::new(list));
}

/// Reads the pages of the opened list until it runs out or a read is refused,
/// keeping each page's numbers.
async fn walk_opened_list(world: &mut SdkCallWorld) -> Option<Error> {
    loop {
        match world
            .list
            .as_ref()
            .expect("a Given opened the list")
            .next()
            .await
        {
            Ok(Some(page)) => world
                .pages_read
                .push(page.items.iter().map(|number| number.value).collect()),
            Ok(None) => return None,
            Err(error) => return Some(error),
        }
    }
}

#[given("the caller has walked the opened list by pages to its end")]
async fn given_walked_to_end(world: &mut SdkCallWorld) {
    let refusal = walk_opened_list(world).await;
    assert!(refusal.is_none(), "{refusal:?}");
}

#[given("the caller's walk of the opened list by pages has been refused")]
async fn given_walk_refused(world: &mut SdkCallWorld) {
    let refusal = walk_opened_list(world).await;
    assert!(refusal.is_some(), "the walk was not refused");
}

#[given(expr = "the caller has resumed the opened list at the cursor {string}")]
async fn given_list_resumed_at(world: &mut SdkCallWorld, cursor: String) {
    let list = world.list.as_ref().expect("a Given opened the list");
    list.set_resume_at(cursor);
}

#[when("the caller reads the first page of the opened list")]
async fn when_first_page_of_opened_list(world: &mut SdkCallWorld) {
    let list = world.list.clone().expect("a Given opened the list");
    match list.first_page().await {
        Ok(page) => world.first_page = Some(page),
        Err(error) => world.refusal = Some(error),
    }
}

/// The list's own choice to fetch nothing ahead replaces what the call chose.
#[given(
    "the caller has opened a list of the numbers fetching ahead and then asked it not to fetch ahead through the SDK"
)]
async fn given_list_opened_ahead_then_asked_not(world: &mut SdkCallWorld) {
    let url = base_url(world);
    let opened = open_numbers_ahead(world, &url, Some(1)).await;
    let list = opened.with_prefetch(0);
    world.walk_span = list.span();
    world.list = Some(Arc::new(list));
}

/// A caller leaves an item walk of a Rust list by cancelling it once the items
/// it wanted were read.
#[given(expr = "the caller has walked the opened list by items and left after {int} item\\(s\\)")]
async fn given_left_by_items(world: &mut SdkCallWorld, limit: usize) {
    read_opened_items(world, limit).await;
    cancel_list(world);
}

/// Reads pages of the opened list until `limit` items are kept.
async fn read_opened_items(world: &mut SdkCallWorld, limit: usize) {
    while world.items_read.len() < limit {
        let page = world
            .list
            .as_ref()
            .expect("a Given opened the list")
            .next()
            .await
            .expect("a page of the walk")
            .expect("the list ran out before the caller left");
        let room = limit - world.items_read.len();
        world
            .items_read
            .extend(page.items.iter().take(room).map(|number| number.value));
    }
}

#[given("the caller has opened a list of the numbers inside that trace through the SDK")]
async fn given_list_opened_in_trace(world: &mut SdkCallWorld) {
    let traceparent = world
        .trace
        .clone()
        .expect("a Given put the caller in a trace");
    let url = base_url(world);
    let ctx = CallCtx {
        traceparent: Some(traceparent),
        ..CallCtx::current()
    };
    let list = CallCtx::scope(ctx, async {
        api_bones_test_service_l2::NumbersClient::new(&url, call_env(world))
            .expect("the lane's server address is a URI")
            .list(None)
    })
    .await;
    world.walk_span = list.span();
    world.list = Some(Arc::new(list));
}

#[given("the caller has opened a list of the numbers inside that baggage through the SDK")]
async fn given_list_opened_in_baggage(world: &mut SdkCallWorld) {
    let baggage = world.baggage.clone();
    assert!(baggage.is_some(), "a Given gave the caller baggage");
    let url = base_url(world);
    let list = in_baggage(baggage, async {
        api_bones_test_service_l2::NumbersClient::new(&url, call_env(world))
            .expect("the lane's server address is a URI")
            .list(None)
    })
    .await;
    world.list = Some(Arc::new(list));
}

#[when("the caller walks the opened list by pages outside that baggage")]
async fn when_walk_opened_outside_baggage(world: &mut SdkCallWorld) {
    world.refusal = walk_opened_list(world).await;
}

#[when("the caller walks the opened list by pages outside that trace")]
async fn when_walk_opened_outside_trace(world: &mut SdkCallWorld) {
    world.refusal = walk_opened_list(world).await;
}

#[when(expr = "the caller waits {int} ms")]
async fn when_caller_waits(_world: &mut SdkCallWorld, millis: u64) {
    tokio::time::sleep(Duration::from_millis(millis)).await;
}

/// Returns once a window of `millis` has passed with no new request.
#[when(expr = "the server has been quiet for {int} ms")]
async fn when_server_quiet(world: &mut SdkCallWorld, millis: u64) {
    loop {
        let before = lock(&world.shared.seen).len();
        tokio::time::sleep(Duration::from_millis(millis)).await;
        if lock(&world.shared.seen).len() == before {
            break;
        }
    }
}

/// Starts a read of the next page of the list that the caller does not wait
/// for, and returns once the numbers server has the request: the list is then
/// busy with that read.
#[given("a read of the next page of the list is pending")]
async fn given_read_pending(world: &mut SdkCallWorld) {
    let list = world.list.clone().expect("a Given opened the list");
    world.pending = Some(tokio::spawn(async move { list.next().await }));
    for _ in 0..500 {
        if !world.seen().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the pending read never reached the numbers server");
}

/// The same read, once the server has its request: `requests` counts the pages
/// read before it too.
#[given(expr = "a read of the next page of the list has reached the server as request {int}")]
async fn given_read_reached_server(world: &mut SdkCallWorld, requests: usize) {
    let list = world.list.clone().expect("a Given opened the list");
    world.pending = Some(tokio::spawn(async move { list.as_ref().next().await }));
    await_requests(world, requests).await;
}

/// Starts a widget call the caller does not wait for, which the server does
/// not answer within the scenario, and returns once the server has it.
async fn given_call_reached_server(world: &mut SdkCallWorld, id: String, requests: usize) {
    world.shared.widget_delay_ms.store(10_000, Ordering::SeqCst);
    let client = api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    world.pending_call = Some(tokio::spawn(async move { client.get_widget(id).await }));
    await_requests(world, requests).await;
}

#[when(
    expr = "the caller calls the widget {string} and abandons the call once it has reached the server as request {int}"
)]
async fn when_calls_and_abandons(world: &mut SdkCallWorld, id: String, requests: usize) {
    given_call_reached_server(world, id, requests).await;
    world
        .pending_call
        .as_ref()
        .expect("a Given left a call pending")
        .abort();
}

#[then("the pending call ends abandoned")]
async fn then_call_abandoned(world: &mut SdkCallWorld) {
    let ended = world
        .pending_call
        .as_mut()
        .expect("a Given left a call pending")
        .await;
    assert!(
        ended
            .as_ref()
            .is_err_and(tokio::task::JoinError::is_cancelled),
        "the pending call was not abandoned: {ended:?}"
    );
}

#[then(expr = "the server saw the call to {string} aborted before it answered")]
async fn then_call_aborted(world: &mut SdkCallWorld, method: String) {
    for _ in 0..400 {
        if lock(&world.shared.calls_aborted).contains(&method) {
            assert!(
                !lock(&world.shared.calls_answered).contains(&method),
                "the server answered the aborted call"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the server never saw the call to {method} aborted");
}

/// Returns once the server has had `requests` requests.
async fn await_requests(world: &SdkCallWorld, requests: usize) {
    for _ in 0..500 {
        if world.seen().len() >= requests {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the server never had request {requests}");
}

#[then(expr = "the server saw the request for cursor {string} aborted before it answered")]
async fn then_request_aborted(world: &mut SdkCallWorld, cursor: String) {
    for _ in 0..400 {
        if lock(&world.shared.pages_aborted).contains(&cursor) {
            assert!(
                !lock(&world.shared.pages_answered).contains(&cursor),
                "the server answered the aborted request"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the server never saw cursor {cursor} aborted");
}

/// Cancels the list; shared by the Given and the When that name it.
fn cancel_list(world: &SdkCallWorld) {
    world
        .list
        .as_ref()
        .expect("a Given opened the list")
        .cancel();
}

#[given("the caller has cancelled the list")]
fn given_list_cancelled(world: &mut SdkCallWorld) {
    cancel_list(world);
}

#[when("the caller cancels the list")]
async fn when_list_cancelled(world: &mut SdkCallWorld) {
    cancel_list(world);
    settle_pending_read(world).await;
}

/// A dropped list is cancelled: the pending read holds the handle until it
/// ends.
#[when(
    expr = "the caller reads the next page of the list and drops the list once that read has reached the server as request {int}"
)]
async fn when_list_dropped(world: &mut SdkCallWorld, requests: usize) {
    given_read_reached_server(world, requests).await;
    cancel_list(world);
    world.list = None;
    settle_pending_read(world).await;
}

/// Waits for the read the caller left pending, if one was, and keeps what it
/// returned.
async fn settle_pending_read(world: &mut SdkCallWorld) {
    world.pending_read = match world.pending.as_mut() {
        Some(pending) => Some(pending.await.expect("the pending read ran to its end")),
        None => world.pending_read.take(),
    };
    world.pending = None;
}

#[given("the caller has read the first page of the list")]
async fn given_first_page_read(world: &mut SdkCallWorld) {
    when_next_page(world).await;
}

#[given("the caller has read the next page of the list")]
async fn given_next_page_read(world: &mut SdkCallWorld) {
    when_next_page(world).await;
}

#[when("the caller reads the next page of the list")]
async fn when_next_page(world: &mut SdkCallWorld) {
    match world
        .list
        .as_ref()
        .expect("a Given opened the list")
        .next()
        .await
    {
        Ok(Some(page)) => {
            world.pages_cached.push(page.from_cache);
            world
                .pages_read
                .push(page.items.iter().map(|number| number.value).collect());
        }
        Ok(None) => world.walk_over = true,
        Err(error) => world.refusal = Some(error),
    }
    settle_pending_read(world).await;
}

/// The page after the one read is fetched ahead while the caller still reads
/// the first: the step waits until the call helper has ended the client spans
/// of both pages, which it does once each page's answer has arrived.
#[given("the page after it has been fetched ahead")]
async fn when_page_fetched_ahead(world: &mut SdkCallWorld) {
    for _ in 0..500 {
        if lock(&world.shared.ends).len() >= 2 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the page after the first was never fetched ahead");
}

#[then(expr = "the response is the widget {string} named {string}")]
fn then_widget(world: &mut SdkCallWorld, id: String, name: String) {
    let widget = world.widget.as_ref().expect("the call succeeded");
    assert_eq!(widget.id, id);
    assert_eq!(widget.name, name);
}

#[then(expr = "every concurrent call answered its own widget out of {string} named {string}")]
fn then_every_concurrent_own_widget(world: &mut SdkCallWorld, ids: String, name: String) {
    let ids: Vec<&str> = ids.split(',').collect();
    assert_eq!(world.concurrent.len(), ids.len(), "one call per widget");
    for (id, outcome) in ids.iter().zip(&world.concurrent) {
        let widget = outcome.as_ref().expect("the call succeeded");
        assert_eq!(widget.id, *id);
        assert_eq!(widget.name, name);
    }
}

#[then(expr = "the batch delivered the widgets {string} in request order")]
fn then_batch(world: &mut SdkCallWorld, expected: String) {
    let delivered: Vec<String> = world
        .batch
        .iter()
        .map(|result| {
            let widget = result.as_ref().expect("the widget was delivered");
            format!("{}={}", widget.id, widget.name)
        })
        .collect();
    assert_eq!(delivered.join(","), expected);
}

#[then(expr = "the caller received the pages {string}")]
fn then_pages(world: &mut SdkCallWorld, expected: String) {
    let received: Vec<String> = world
        .pages_read
        .iter()
        .map(|page| join_numbers(page))
        .collect();
    assert_eq!(received.join("|"), expected);
}

#[then(expr = "the caller received the part pages {string}")]
fn then_part_pages(world: &mut SdkCallWorld, expected: String) {
    let received: Vec<String> = world.part_pages.iter().map(|page| page.join(",")).collect();
    assert_eq!(received.join("|"), expected);
}

#[then("every page the caller received came from the revision cache")]
fn then_pages_cached(world: &mut SdkCallWorld) {
    assert!(
        !world.pages_cached.is_empty(),
        "the caller received no page"
    );
    assert!(
        world.pages_cached.iter().all(|cached| *cached),
        "pages from the cache: {:?}",
        world.pages_cached
    );
}

#[then("no page the caller received came from the revision cache")]
fn then_no_page_cached(world: &mut SdkCallWorld) {
    assert!(
        !world.pages_cached.is_empty(),
        "the caller received no page"
    );
    assert!(
        world.pages_cached.iter().all(|cached| !*cached),
        "pages from the cache: {:?}",
        world.pages_cached
    );
}

#[then("the walk is over")]
fn then_walk_over(world: &mut SdkCallWorld) {
    assert!(world.walk_over, "the walk gave more after it ended");
}

#[then(expr = "the tracer recorded {int} client spans named {string} under the span of the walk")]
fn then_client_spans(world: &mut SdkCallWorld, count: usize, name: String) {
    let walk = world
        .walk_span
        .as_deref()
        .and_then(Traceparent::parse)
        .expect("the walk has a recorded span");
    let starts = lock(&world.shared.starts).clone();
    let clients: Vec<&SpanStart> = starts
        .iter()
        .filter(|span| span.kind == SpanKind::Client && span.name == name)
        .collect();
    assert_eq!(clients.len(), count, "client spans: {starts:?}");
    for span in clients {
        let parent = span.parent.as_deref().and_then(Traceparent::parse);
        assert_eq!(
            parent,
            Some(walk),
            "the span {span:?} is not under the walk"
        );
    }
}

#[then("every span the tracer recorded ended")]
fn then_spans_ended(world: &mut SdkCallWorld) {
    let started = lock(&world.shared.starts).len();
    let ended = lock(&world.shared.ends).len();
    assert!(started > 0, "the tracer recorded no span");
    assert_eq!(ended, started);
}

#[then(expr = "the call is refused with the code {string}")]
fn then_refused(world: &mut SdkCallWorld, code: String) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert_eq!(error.code, code);
}

#[then(expr = "the call is refused with the platform code {string}")]
fn then_refused_with_platform(world: &mut SdkCallWorld, platform: String) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert_eq!(error.platform, platform, "refused with {error:?}");
}

#[then(expr = "the refusal names a wait of {int} ms")]
fn then_refusal_names_wait(world: &mut SdkCallWorld, millis: u64) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert_eq!(
        error.retry_after(),
        Some(Duration::from_millis(millis)),
        "refused with {error:?}"
    );
}

#[then("the refusal may be retried")]
fn then_refusal_may_be_retried(world: &mut SdkCallWorld) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert!(error.retryable(), "refused with {error:?}");
}

#[then("the call is refused as unauthenticated")]
fn then_refused_unauthenticated(world: &mut SdkCallWorld) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert_eq!(error.platform, "UNAUTHORIZED", "refused with {error:?}");
}

/// What the read the caller left pending returned, once a When waited for it.
fn finished_read(world: &SdkCallWorld) -> &Result<Option<Page<Number>>, Error> {
    world
        .pending_read
        .as_ref()
        .expect("a When waited for the pending read")
}

#[then(expr = "the pending read is refused with the code {string}")]
fn then_pending_refused(world: &mut SdkCallWorld, code: String) {
    let error = world
        .pending_read
        .as_ref()
        .expect("a When waited for the pending read")
        .as_ref()
        .expect_err("the pending read was not refused");
    assert_eq!(error.code, code);
}

#[then(expr = "the pending read completes with the page {string}")]
fn then_pending_completes(world: &mut SdkCallWorld, expected: String) {
    let page = finished_read(world)
        .as_ref()
        .expect("the pending read was refused")
        .as_ref()
        .expect("the list had a page");
    let numbers: Vec<u32> = page.items.iter().map(|number| number.value).collect();
    assert_eq!(join_numbers(&numbers), expected);
}

#[then(expr = "the span of the walk ended once with the status {string}")]
fn then_walk_span_status(world: &mut SdkCallWorld, status: String) {
    let walk = world
        .walk_span
        .as_deref()
        .expect("the walk has a recorded span");
    let ends = lock(&world.shared.ends).clone();
    let walk_ends: Vec<&SpanEnd> = ends.iter().filter(|end| end.traceparent == walk).collect();
    assert_eq!(walk_ends.len(), 1, "spans ended: {ends:?}");
    assert_eq!(status_name(walk_ends[0].status), status);
}

#[then(
    expr = "the host was told {int} time\\(s\\) that a server refused the caller as unauthenticated"
)]
fn then_host_told(world: &mut SdkCallWorld, times: usize) {
    assert_eq!(world.shared.told.load(Ordering::SeqCst), times);
}

#[then("the revision cache still holds the numbers list of the other caller")]
async fn then_cache_kept(world: &mut SdkCallWorld) {
    let owner = world
        .cache_owners
        .first()
        .expect("a Given filled the revision cache")
        .clone();
    lock(&world.shared.credential).identity = owner;
    let list = open_numbers(world).await;
    let first = list
        .next()
        .await
        .expect("the first page of the other caller's list")
        .expect("the list had a page");
    assert!(
        first.from_cache,
        "the refusal emptied the other caller's cache"
    );
}

#[then("the revision cache no longer holds the numbers list of the caller who was replaying")]
async fn then_replaying_cache_gone(world: &mut SdkCallWorld) {
    let owner = world
        .cache_owners
        .last()
        .expect("a Given filled the revision cache")
        .clone();
    lock(&world.shared.credential).identity = owner;
    let list = open_numbers(world).await;
    let first = list
        .next()
        .await
        .expect("the first page of the replaying caller's list")
        .expect("the list had a page");
    assert!(
        !first.from_cache,
        "the cache kept a chain of the caller whose walk was refused"
    );
}

/// The caller's next list of the numbers starts from the server: its first
/// page is not replayed from the cache, and the cache holds no chain. The
/// probe's spans and requests are forgotten before the assertions run.
#[then("the caller's revision cache is empty")]
async fn then_cache_empty(world: &mut SdkCallWorld) {
    let (seen, starts, ends) = (
        lock(&world.shared.seen).len(),
        lock(&world.shared.starts).len(),
        lock(&world.shared.ends).len(),
    );
    let url = base_url(world);
    let list = open_numbers_ahead(world, &url, Some(0)).await;
    world.probe = Some(list.next().await);
    drop(list);
    lock(&world.shared.seen).truncate(seen);
    lock(&world.shared.starts).truncate(starts);
    lock(&world.shared.ends).truncate(ends);
    let first = world
        .probe
        .as_ref()
        .expect("the caller listed the numbers")
        .as_ref()
        .expect("the caller's list was refused")
        .as_ref()
        .expect("the list had a page");
    assert!(!first.from_cache, "the cache kept a chain");
    assert!(
        world.shared.revisions.0.is_empty(),
        "the cache kept a chain"
    );
}

#[then(expr = "the credential source was asked to refresh {int} time\\(s\\)")]
fn then_refreshed(world: &mut SdkCallWorld, times: usize) {
    assert_eq!(world.shared.refreshes.load(Ordering::SeqCst), times);
}

#[then("the revision cache still holds the numbers list")]
async fn then_cache_holds_numbers(world: &mut SdkCallWorld) {
    let list = open_numbers(world).await;
    let first = list
        .next()
        .await
        .expect("the first page of the caller's list")
        .expect("the list had a page");
    assert!(
        first.from_cache,
        "the revision cache lost the caller's chain"
    );
}

/// A call under a known identity opens a span of its own, internal to the
/// client, and sends under a client span that is its child.
#[then(expr = "the tracer started 1 call span and 1 client span named {string}")]
fn then_call_and_client_span_started(world: &mut SdkCallWorld, name: String) {
    let starts = lock(&world.shared.starts).clone();
    assert_eq!(starts.len(), 2, "spans started: {starts:?}");
    let calls: Vec<&SpanStart> = starts
        .iter()
        .filter(|span| span.kind == SpanKind::Internal)
        .collect();
    let clients: Vec<&SpanStart> = starts
        .iter()
        .filter(|span| span.kind == SpanKind::Client)
        .collect();
    assert_eq!(calls.len(), 1, "call spans: {starts:?}");
    assert_eq!(clients.len(), 1, "client spans: {starts:?}");
    assert_eq!(clients[0].name, name);
    let parent = clients[0]
        .parent
        .as_deref()
        .expect("the client span has a parent");
    let ends = lock(&world.shared.ends).clone();
    assert_eq!(ends.len(), 2, "spans ended: {ends:?}");
    assert!(
        ends.iter().any(|end| end.traceparent == parent),
        "the client span is not under the span of the call: {starts:?} {ends:?}"
    );
    assert_ne!(
        calls[0].parent.as_deref(),
        Some(parent),
        "the call span is under the client span: {starts:?}"
    );
}

/// Neither a key nor a value of the baggage appears anywhere in a span.
#[then(expr = "no span the tracer started names the baggage {string}")]
fn then_spans_omit_baggage(world: &mut SdkCallWorld, baggage: String) {
    let starts = lock(&world.shared.starts).clone();
    assert!(!starts.is_empty(), "the tracer started no span");
    let ends = lock(&world.shared.ends).clone();
    let recorded = format!("{starts:?}{ends:?}");
    for part in baggage.split([',', '=', ';']) {
        assert!(!recorded.contains(part), "{part:?} is in {recorded}");
    }
}

#[then(expr = "the tracer ended every span it started with the status {string}")]
fn then_span_status(world: &mut SdkCallWorld, status: String) {
    let started = lock(&world.shared.starts).len();
    let ends = lock(&world.shared.ends).clone();
    assert!(started > 0, "the tracer started no span");
    assert_eq!(ends.len(), started, "spans ended: {ends:?}");
    for end in &ends {
        assert_eq!(status_name(end.status), status, "span: {end:?}");
    }
}

#[then("every request the server saw carried the traceparent of a span the tracer ended")]
fn then_request_carried_span(world: &mut SdkCallWorld) {
    let seen = world.seen();
    assert!(!seen.is_empty(), "the server saw no request");
    let ends = lock(&world.shared.ends).clone();
    for request in seen {
        assert!(
            ends.iter()
                .any(|end| end.traceparent == request.traceparent),
            "no ended span is {:?}: {ends:?}",
            request.traceparent
        );
    }
}

#[then(expr = "the server saw {int} request\\(s\\)")]
fn then_count(world: &mut SdkCallWorld, count: usize) {
    assert_eq!(world.seen().len(), count);
}

#[then(expr = "every request the server saw asked for the page size {int}")]
fn then_page_size(world: &mut SdkCallWorld, size: u32) {
    let asked: Vec<u32> = world.seen().iter().map(|seen| seen.page_size).collect();
    assert!(!asked.is_empty(), "the server saw no request");
    assert_eq!(asked, vec![size; asked.len()]);
    // A caller that read only the first page also holds it: it has the size
    // the server was asked for.
    if let Some(page) = world.first_page.as_ref() {
        assert_eq!(page.items.len(), size as usize);
    }
}

#[then(expr = "every request the server saw asked for the part page size {int}")]
fn then_part_page_size(world: &mut SdkCallWorld, size: u32) {
    let asked: Vec<u32> = world.seen().iter().map(|seen| seen.page_size).collect();
    assert!(!asked.is_empty(), "the server saw no request");
    assert_eq!(asked, vec![size; asked.len()]);
}

#[then(expr = "every request the server saw carried the baggage {string}")]
fn then_baggage(world: &mut SdkCallWorld, expected: String) {
    let seen = world.seen();
    assert!(!seen.is_empty(), "the server saw no request");
    for request in seen {
        assert_eq!(request.baggage.as_deref(), Some(expected.as_str()));
    }
}

#[then("every request the server saw carried no baggage")]
fn then_no_baggage(world: &mut SdkCallWorld) {
    let seen = world.seen();
    assert!(!seen.is_empty(), "the server saw no request");
    for request in seen {
        assert_eq!(request.baggage, None);
    }
}

#[then("every request the server saw carried a valid traceparent")]
fn then_valid_traceparent(world: &mut SdkCallWorld) {
    let seen = world.seen();
    assert!(!seen.is_empty(), "the server saw no request");
    for request in seen {
        assert!(
            Traceparent::parse(&request.traceparent).is_some(),
            "not a traceparent: {:?}",
            request.traceparent
        );
    }
}

/// The `authorization` value of each request the server saw, in arrival order.
fn authorizations(world: &SdkCallWorld) -> Vec<String> {
    let seen = world.seen();
    assert!(!seen.is_empty(), "the server saw no request");
    seen.into_iter()
        .map(|request| request.authorization)
        .collect()
}

#[then("every request the server saw carried the caller's credential")]
fn then_request_carried_credential(world: &mut SdkCallWorld) {
    let credential = lock(&world.shared.credential).clone();
    let (_, expected) = credential
        .headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .expect("the caller has an authorization header");
    let expected = String::from_utf8_lossy(expected);
    for authorization in authorizations(world) {
        assert_eq!(authorization, expected);
    }
}

#[then(expr = "the requests the server saw carried the credentials {string} in order")]
fn then_credentials_in_order(world: &mut SdkCallWorld, expected: String) {
    assert_eq!(authorizations(world).join(","), expected);
}

#[then("no request the server saw carried a credential")]
fn then_no_credential(world: &mut SdkCallWorld) {
    for authorization in authorizations(world) {
        assert_eq!(authorization, "", "the request carried a credential");
    }
}

#[then(
    expr = "every request the server saw carried a traceparent in the trace {string} under a span other than {string}"
)]
fn then_child_traceparent(world: &mut SdkCallWorld, trace: String, span: String) {
    let seen = world.seen();
    assert!(!seen.is_empty(), "the server saw no request");
    for request in seen {
        let parts: Vec<&str> = request.traceparent.split('-').collect();
        assert!(
            Traceparent::parse(&request.traceparent).is_some(),
            "not a traceparent: {:?}",
            request.traceparent
        );
        assert_eq!(parts[1], trace);
        assert_ne!(parts[2], span);
    }
}

#[then(
    expr = "every request the server saw stated a call budget above {int} ms and at most {int} ms"
)]
fn then_budget(world: &mut SdkCallWorld, above: u64, at_most: u64) {
    let seen = world.seen();
    assert!(!seen.is_empty(), "the server saw no request");
    for request in seen {
        assert!(
            request.timeout_ms > above && request.timeout_ms <= at_most,
            "connect-timeout-ms was {}",
            request.timeout_ms
        );
    }
}

#[then("the request the server saw stated no call budget")]
fn then_no_budget(world: &mut SdkCallWorld) {
    let seen = world.seen();
    assert_eq!(seen.len(), 1, "the server saw {} requests", seen.len());
    assert_eq!(
        seen[0].timeout_ms, 0,
        "connect-timeout-ms was {}",
        seen[0].timeout_ms
    );
}

#[then("the call budget the server saw shrank from each request to the next")]
fn then_budget_shrank(world: &mut SdkCallWorld) {
    let seen = world.seen();
    assert!(seen.len() > 1, "the call was not retried");
    // A retry waits at least 50 ms, so the time left strictly drops.
    for pair in seen.windows(2) {
        assert!(
            pair[1].timeout_ms < pair[0].timeout_ms,
            "the budget did not shrink from {} to {}",
            pair[0].timeout_ms,
            pair[1].timeout_ms
        );
    }
}

#[given(expr = "the numbers server refuses the cursor of page {int} as expired")]
fn given_cursor_expired(world: &mut SdkCallWorld, page: usize) {
    *lock(&world.shared.expire_at_page) = Some(page - 1);
}

#[given(expr = "the widgets server refuses the cursor of part page {int} as expired")]
fn given_part_cursor_expired(world: &mut SdkCallWorld, page: usize) {
    *lock(&world.shared.expire_at_page) = Some(page - 1);
}

#[given("the numbers server answers pages that cannot be decoded")]
async fn given_undecodable(world: &mut SdkCallWorld) {
    world.shared.garble.store(true, Ordering::SeqCst);
    serve(world).await;
}

#[given("the tracer does not record")]
fn given_tracer_silent(world: &mut SdkCallWorld) {
    world.shared.silent.store(true, Ordering::SeqCst);
}

/// Walks the numbers list the way a Rust caller does, page by page, taking the
/// items of each page in order; leaves it, as a caller who stops reading does,
/// once `leave_after` items were taken.
async fn walk_numbers(world: &mut SdkCallWorld, leave_after: Option<usize>) {
    let list = open_numbers(world).await;
    loop {
        match list.next().await {
            Ok(Some(page)) => {
                let numbers: Vec<u32> = page.items.iter().map(|number| number.value).collect();
                let Some(limit) = leave_after else {
                    world.items_read.extend(&numbers);
                    world.pages_read.push(numbers);
                    continue;
                };
                let room = limit - world.items_read.len();
                world.items_read.extend(numbers.iter().take(room));
                if world.items_read.len() == limit {
                    list.cancel();
                    break;
                }
            }
            Ok(None) => {
                world.walk_over = true;
                break;
            }
            Err(error) => {
                world.refusal = Some(error);
                break;
            }
        }
    }
    world.list = Some(Arc::new(list));
}

#[when(expr = "the caller lists the numbers with the page size {int} through the SDK")]
async fn when_list_numbers_sized(world: &mut SdkCallWorld, size: u32) {
    let url = base_url(world);
    let client = api_bones_test_service_l2::NumbersClient::new(&url, call_env(world))
        .expect("the lane's server address is a URI");
    list_and_read(world, &client, Some(size)).await;
}

/// The read of the first page starts and waits for the caller's credential,
/// which has not been answered: nothing has reached the server.
#[given("a read of the first page of the list is waiting for the caller's credential")]
async fn given_read_awaits_credential(world: &mut SdkCallWorld) {
    let list = world.list.clone().expect("a Given opened the list");
    world.pending = Some(tokio::spawn(async move { list.next().await }));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        world.seen().is_empty(),
        "a request reached the server before the credential was answered"
    );
}

#[when("the caller walks the numbers list by pages through the SDK")]
async fn when_walk_pages(world: &mut SdkCallWorld) {
    in_baggage(world.baggage.clone(), walk_numbers(world, None)).await;
}

#[when("the caller walks the numbers list by items through the SDK")]
async fn when_walk_items(world: &mut SdkCallWorld) {
    walk_numbers(world, None).await;
}

#[when(expr = "the caller walks the numbers list by items and leaves after {int} items")]
async fn when_walk_items_and_leave(world: &mut SdkCallWorld, items: usize) {
    walk_numbers(world, Some(items)).await;
}

#[when("the caller reads the first page of the numbers list through the SDK")]
async fn when_first_page(world: &mut SdkCallWorld) {
    read_first_page_alone(world, None).await;
}

async fn read_first_page_alone(world: &mut SdkCallWorld, prefetch: Option<u8>) {
    let ctx = CallCtx {
        prefetch,
        ..CallCtx::current()
    };
    let url = base_url(world);
    let list = CallCtx::scope(ctx, async {
        api_bones_test_service_l2::NumbersClient::new(&url, call_env(world))
            .expect("the lane's server address is a URI")
            .with_default_page_size(world.default_page_size)
            .list(None)
    })
    .await;
    world.first_page = Some(list.first_page().await.expect("the first page of the list"));
    world.list = Some(Arc::new(list));
}

/// Reading one page alone wins over a choice to fetch ahead.
#[when(
    "the caller reads the first page of the numbers list through the SDK having asked to fetch ahead"
)]
async fn when_first_page_asked_ahead(world: &mut SdkCallWorld) {
    read_first_page_alone(world, Some(1)).await;
}

#[then("the list ends after its first page")]
async fn then_list_ends_after_first(world: &mut SdkCallWorld) {
    let list = world.list.clone().expect("a Given opened the list");
    assert!(matches!(list.next().await, Ok(None)));
}

#[then(expr = "the caller received the items {string}")]
fn then_items(world: &mut SdkCallWorld, expected: String) {
    assert_eq!(join_numbers(&world.items_read), expected);
}

#[then("the walk ended without refusal")]
fn then_walk_clean(world: &mut SdkCallWorld) {
    assert!(
        world.refusal.is_none(),
        "the walk was refused: {:?}",
        world.refusal
    );
    assert!(world.walk_over, "the walk gave more after it ended");
}

#[then("the list gives nothing after the caller left")]
async fn then_list_left(world: &mut SdkCallWorld) {
    let next = world
        .list
        .as_ref()
        .expect("the caller walked the list")
        .next()
        .await;
    assert!(
        matches!(next, Ok(None)),
        "the list gave more after the caller left"
    );
}

#[then("the walk is refused")]
fn then_walk_refused(world: &mut SdkCallWorld) {
    assert!(world.refusal.is_some(), "the walk was not refused");
}

#[then(
    expr = "the walk is refused with a PageError of kind {string} after {int} pages and {int} items"
)]
fn then_walk_page_error(world: &mut SdkCallWorld, kind: String, pages: u32, items: u64) {
    let error = world.refusal.as_ref().expect("the walk was refused");
    let detail = error
        .page()
        .unwrap_or_else(|| panic!("the refusal names no page failure: {error:?}"));
    assert_eq!(page_kind_name(detail.kind), kind);
    assert_eq!(detail.delivered_pages, pages);
    assert_eq!(detail.delivered_items, items);
}

#[then(expr = "the first page holds the numbers {string}")]
fn then_first_page_numbers(world: &mut SdkCallWorld, expected: String) {
    let page = world
        .first_page
        .as_ref()
        .expect("a When read the first page");
    let numbers: Vec<u32> = page.items.iter().map(|number| number.value).collect();
    assert_eq!(join_numbers(&numbers), expected);
}

#[then("the first page says a next page follows")]
fn then_first_page_has_next(world: &mut SdkCallWorld) {
    let page = world
        .first_page
        .as_ref()
        .expect("a When read the first page");
    assert!(page.has_next);
}

#[then("the first page says no next page follows")]
fn then_first_page_has_no_next(world: &mut SdkCallWorld) {
    let page = world
        .first_page
        .as_ref()
        .expect("a When read the first page");
    assert!(!page.has_next);
}

/// The span of the open list: the `traceparent` of a span the tracer started
/// and has not ended, under which the list's pages are read.
#[then("the numbers list exposes the span of its walk")]
fn then_list_span(world: &mut SdkCallWorld) {
    let walk = world
        .list
        .as_ref()
        .expect("a Given opened the list")
        .span()
        .expect("the open list exposes no span");
    let ends = lock(&world.shared.ends).clone();
    assert!(
        ends.iter().all(|end| end.traceparent != walk),
        "the span of the walk already ended: {ends:?}"
    );
    let walk = Traceparent::parse(&walk).expect("the span of the walk is a traceparent");
    let starts = lock(&world.shared.starts).clone();
    assert!(
        starts
            .iter()
            .any(|span| span.parent.as_deref().and_then(Traceparent::parse) == Some(walk)),
        "no span the tracer started is under the span of the walk: {starts:?}"
    );
}

#[then("the numbers list exposes no span")]
fn then_list_no_span(world: &mut SdkCallWorld) {
    let span = world.list.as_ref().expect("a Given opened the list").span();
    assert_eq!(span, None);
}

#[when(expr = "the caller clamps {int} between {int} and {int} through the SDK")]
fn when_clamp(world: &mut SdkCallWorld, value: u32, low: u32, high: u32) {
    world.static_answer = Some(api_bones_test_service_l2::NumbersClient::clamp(
        value, low, high,
    ));
}

#[when(expr = "the caller doubles {int} through the SDK module")]
fn when_doubles(world: &mut SdkCallWorld, value: u32) {
    match api_bones_test_service_l2::digits::doubled(value) {
        Ok(answer) => world.static_answer = Some(answer),
        Err(refusal) => world.refusal = Some(refusal),
    }
}

#[when("the caller asks whether the static store rack is empty")]
fn when_asks_rack_empty(world: &mut SdkCallWorld) {
    world.rack_empty = Some(api_bones_test_service_opener::StoreRack::is_empty(
        &api_bones_test_service_opener::STORE_RACK,
    ));
}

#[then("the static rack is empty")]
fn then_rack_is_empty(world: &mut SdkCallWorld) {
    assert_eq!(world.rack_empty, Some(true));
}

/// Rust links the export itself: the answer a package loader must match is this one.
#[then("a CommonJS caller that requires the packed package is answered the same")]
fn then_commonjs_is_answered_the_same(world: &mut SdkCallWorld) {
    assert_eq!(
        world.rack_empty,
        Some(api_bones_test_service_opener::StoreRack::is_empty(
            &api_bones_test_service_opener::STORE_RACK
        ))
    );
}

#[given(expr = "the empty store of the static rack was given {string}")]
fn given_rack_store(_world: &mut SdkCallWorld, value: String) {
    let store = api_bones_test_service_opener::STORE_RACK.store;
    api_bones_test_service_opener::EmptyStore::set(&store, Some(value));
}

#[when("the caller reads the empty store of the static rack")]
fn when_reads_rack_store(world: &mut SdkCallWorld) {
    let store = api_bones_test_service_opener::STORE_RACK.store;
    world.rack_store_held = Some(api_bones_test_service_opener::EmptyStore::get(&store));
}

#[then("the empty store of the static rack holds nothing")]
fn then_rack_store_holds_nothing(world: &mut SdkCallWorld) {
    let held = world
        .rack_store_held
        .as_ref()
        .expect("the store was read back");
    assert_eq!(held, &None, "the rack's store kept what it was given");
}

#[when("the caller asks the package a question that takes its env")]
fn when_asks_with_env(world: &mut SdkCallWorld) {
    world.static_answer = Some(api_bones_test_service_opener::fixtures::env_answer(
        api_bones_sdk::call::CallEnv::anonymous(),
    ));
}

#[when(
    expr = "the caller asks the package a question that takes its env over a cookie jar of the page origin {string}"
)]
fn when_asks_with_env_over_a_jar(world: &mut SdkCallWorld, origin: String) {
    let jar = api_bones_sdk::call::CookieJar::new(&origin).expect("the origin takes a jar");
    world.static_answer = Some(api_bones_test_service_opener::fixtures::env_answer(
        CallEnv::anonymous().with_cookie_jar(Some(jar)),
    ));
}

#[when(
    expr = "{string} asks through the opener package to open a session over a jar of the page origin {string}"
)]
async fn when_asks_the_opener_off_the_jars_origin(
    world: &mut SdkCallWorld,
    _name: String,
    origin: String,
) {
    let base_url = world.jar.base_url().await;
    world.refusal = api_bones_test_service_opener::fixtures::open_session_over(
        base_url,
        jar::env_over_a_jar(&origin),
    )
    .await
    .err();
}

#[when(
    expr = "{string} asks through the opener package to open a session over a jar of the page origin of the server"
)]
async fn when_asks_the_opener_on_the_jars_origin(world: &mut SdkCallWorld, _name: String) {
    let base_url = world.jar.base_url().await;
    let env = jar::env_over_a_jar(&jar::origin_of(&base_url));
    let opened = api_bones_test_service_opener::fixtures::open_session_over(base_url, env).await;
    world.opener_session = Some(opened.expect("a session"));
}

#[then(expr = "{string} is answered the opener session")]
fn is_answered_the_opener_session(world: &mut SdkCallWorld, _name: String) {
    let opened = world.opener_session.as_ref().expect("a session was opened");
    assert!(!opened.is_empty());
}

#[then("the server behind the opener session was named the SDK of this language")]
async fn the_openers_server_was_named(world: &mut SdkCallWorld) {
    let opened = world.opener_session.as_ref().expect("a session was opened");
    assert!(!opened.is_empty());
    let seen = world.jar.seen().await;
    let named = seen.last().and_then(|last| last["client_sdk"].as_str());
    assert_eq!(named, Some(client_header::identity_of_this_sdk().as_str()));
}

#[then(expr = "{string} is refused the opener session as invalid_argument")]
fn is_refused_the_opener_session(world: &mut SdkCallWorld, _name: String) {
    let refused = world.refusal.as_ref().expect("the client is refused");
    assert_eq!(refused.connect_code, ConnectCode::InvalidArgument);
}

#[then(expr = "the refused opener session of {string} names the page origin {string}")]
fn the_refused_opener_session_names_the_page_origin(
    world: &mut SdkCallWorld,
    _name: String,
    origin: String,
) {
    let message = &world.refusal.as_ref().expect("a refusal").message;
    assert!(message.contains(&origin), "{message}");
}

#[then(expr = "no request reached the server behind the refused opener session")]
async fn no_request_reached_the_openers_server(world: &mut SdkCallWorld) {
    assert_eq!(world.jar.seen().await, Vec::<Value>::new());
}

#[when(expr = "the caller halves {int} through the SDK entry")]
fn when_halves(world: &mut SdkCallWorld, value: u32) {
    world.static_answer = Some(api_bones_test_service_l2::entry_digits::halved(value));
}

#[when("the caller reads the largest page size through the SDK")]
fn when_read_largest_page_size(world: &mut SdkCallWorld) {
    // The constant is read through the SDK's clamp, with the widest bounds, so
    // the answer is the constant itself.
    let largest = api_bones_test_service_l2::NumbersClient::clamp(
        api_bones_test_service_l2::NumbersClient::MAX_PAGE_SIZE,
        0,
        u32::MAX,
    );
    world.static_answer = Some(largest);
}

#[when("the caller echoes eight fields through the SDK")]
fn when_echo_eight_fields(world: &mut SdkCallWorld) {
    world.echoed = Some(api_bones_test_service_l2::NumbersClient::echo_fields(
        api_bones_test_service_l2::EightFields {
            name: "ada".to_owned(),
            quantity: 7,
            active: true,
            ratio: 2.5,
            offset: -42,
            note: "kept".to_owned(),
            limit: -3,
            serial: 9_007_199_254_740_993,
            ..Default::default()
        },
    ));
}

#[then("the echoed fields are the eight the caller sent")]
fn then_echoed_eight_fields(world: &mut SdkCallWorld) {
    let echoed = world.echoed.as_ref().expect("a When echoed the fields");
    assert_eq!(echoed.name, "ada");
    assert_eq!(echoed.quantity, 7);
    assert!(echoed.active);
    assert!((echoed.ratio - 2.5).abs() < f64::EPSILON);
    assert_eq!(echoed.offset, -42);
    assert_eq!(echoed.note, "kept");
    assert_eq!(echoed.limit, -3);
    assert_eq!(echoed.serial, 9_007_199_254_740_993);
    // `note` is declared `debug_redact`: it reads as sent and `Debug` keeps it out.
    let shown = format!("{echoed:?}");
    assert!(
        shown.contains("[REDACTED]") && shown.contains("ada") && !shown.contains("kept"),
        "{shown}"
    );
}

#[then(expr = "the static answer is {int}")]
fn then_static_answer(world: &mut SdkCallWorld, expected: u32) {
    assert_eq!(world.static_answer, Some(expected));
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The ffi backend: runs the ops of a program through the uniffi exports of
//! the test service's Layer 2 (`<Svc>ClientFfi`, `api_bones_<svc>client_<method>`,
//! [`FfiListCall`], [`FfiHandle`]) with hand-encoded argument bytes, behind a
//! host the `host.*` ops drive. Every failure crosses as `CallError` bytes and
//! is projected from them; an op the exports cannot run is refused as
//! `UNSUPPORTED`, never skipped.

mod args;
mod host;
mod refusal;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use api_bones_sdk::__private::{decode_batch_chunk, decode_page, decode_wrapped};
use api_bones_sdk::Error;
use api_bones_sdk_ffi::{FfiCallCtx, FfiError, FfiHandle, FfiHost, FfiListCall};
use api_bones_test_service_l2 as l2;
use async_trait::async_trait;
use buffa::Message as _;
use serde_json::{Value, json};

use super::outcome::{Outcome, PageOut, Refusal};
use super::{Backend, HostSeen, SpanRecord};
use crate::program::{Base, Client, NUMBER_ITEM, Op, OpId, SyncFn, WIDGET_PART_ITEM};
use host::SharedHost;
use refusal::{refusal, refusal_of_error};

/// Every export this backend calls; a surface member must be one of them.
const EXPORTS: [&str; 8] = [
    "api_bones__EventsClient__watch",
    "api_bones__NumbersClient__MAX_PAGE_SIZE",
    "api_bones__NumbersClient__clamp",
    "api_bones__NumbersClient__echo_fields",
    "api_bones__NumbersClient__list",
    "api_bones__WidgetsClient__batch_get_widgets",
    "api_bones__WidgetsClient__get_widget",
    "api_bones__WidgetsClient__list_widget_parts",
];

/// The methods of the surface under test, by export.
const SURFACE: &str = include_str!("../../../../api-bones-test-service-sdk-ts/l2-methods.json");

/// The clients one `open` makes.
#[derive(Clone)]
struct Sdk {
    numbers: Arc<l2::NumbersClientFfi>,
    widgets: Arc<l2::WidgetsClientFfi>,
    events: Arc<l2::EventsClientFfi>,
}

/// What a list's pages hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Number,
    WidgetPart,
}

impl Item {
    fn value(self, bytes: &[u8]) -> Result<Value, Error> {
        let value = match self {
            Self::Number => l2::Number::decode_from_slice(bytes)
                .map(|n| NUMBER_ITEM.judged(&json!({"value": n.value})))
                .map_err(|e| e.to_string()),
            Self::WidgetPart => l2::WidgetPart::decode_from_slice(bytes)
                .map(|part| WIDGET_PART_ITEM.judged(&json!({"name": part.name})))
                .map_err(|e| e.to_string()),
        };
        value.map_err(|error| Error::invalid_argument(format!("an item does not decode: {error}")))
    }
}

/// What an op opened and a later op reads.
#[derive(Clone)]
enum Held {
    List(Arc<FfiListCall>, Item),
    Items(Arc<FfiHandle>),
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A refusal the backend itself makes: the op cannot run.
fn local(code: &str, message: impl Into<String>) -> Refusal {
    Refusal {
        class: "call".to_owned(),
        code: code.to_owned(),
        platform: String::new(),
        connect: "failed_precondition".to_owned(),
        page_kind: None,
        delivered_pages: None,
        delivered_items: None,
        retryable: false,
        wait_ms: None,
        message: message.into(),
        formatted: Value::Null,
    }
}

fn refused(refusal: Refusal) -> Outcome {
    Outcome::Refused { refusal }
}

fn unsupported(what: impl std::fmt::Display) -> Outcome {
    refused(local(
        "UNSUPPORTED",
        format!("the ffi backend cannot run {what}"),
    ))
}

/// The refusal an export failed with.
fn failed(error: FfiError) -> Refusal {
    let FfiError::Call { bytes } = error;
    refusal(&bytes)
}

fn page_out(bytes: &[u8], item: Item) -> Result<PageOut, Box<Refusal>> {
    let page = decode_page(bytes, |bytes| item.value(bytes))
        .map_err(|error| Box::new(refusal_of_error(&error)))?;
    Ok(PageOut {
        items: page.items.iter().cloned().collect(),
        has_next: page.has_next,
        from_cache: page.from_cache,
        revision: !page.revision.is_empty(),
    })
}

fn widget_value(widget: &l2::Widget) -> Outcome {
    Outcome::Value {
        message: "contract.v1.Widget".to_owned(),
        fields: json!({"id": widget.id, "name": widget.name, "kind": widget.kind}),
    }
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The ffi backend: the SDKs a program opened, the lists, batches and
/// watches it holds, and the host they call back into.
pub struct FfiBackend {
    server: String,
    alt: String,
    host: Arc<SharedHost>,
    sdks: Mutex<BTreeMap<OpId, Sdk>>,
    held: Mutex<BTreeMap<OpId, Held>>,
}

impl FfiBackend {
    /// A backend whose SDKs open against `server_url` or `alt_url`, with the
    /// process-wide revision cache emptied. Emptying ends the walks of every
    /// other ffi list in the process as unauthenticated: a caller that shares
    /// its process with such walks holds the cache exclusively first.
    #[must_use]
    pub fn new(server_url: &str, alt_url: &str) -> Self {
        api_bones_sdk_ffi::__testkit::clear();
        Self {
            server: server_url.to_owned(),
            alt: alt_url.to_owned(),
            host: SharedHost::new(),
            sdks: Mutex::default(),
            held: Mutex::default(),
        }
    }

    fn sdk(&self, id: &str) -> Result<Sdk, Box<Outcome>> {
        locked(&self.sdks).get(id).cloned().ok_or_else(|| {
            Box::new(refused(local(
                "NOT_OPEN",
                format!("`{id}` is not an open SDK"),
            )))
        })
    }

    fn held(&self, id: &str) -> Result<Held, Box<Outcome>> {
        locked(&self.held).get(id).cloned().ok_or_else(|| {
            Box::new(refused(local(
                "NOT_OPEN",
                format!("`{id}` holds nothing open"),
            )))
        })
    }

    fn list(&self, id: &str) -> Result<(Arc<FfiListCall>, Item), Box<Outcome>> {
        match self.held(id)? {
            Held::List(list, item) => Ok((list, item)),
            Held::Items(_) => Err(Box::new(refused(local(
                "NOT_A_LIST",
                format!("`{id}` is not a list"),
            )))),
        }
    }

    fn items(&self, id: &str) -> Result<Arc<FfiHandle>, Box<Outcome>> {
        match self.held(id)? {
            Held::Items(items) => Ok(items),
            Held::List(..) => Err(Box::new(refused(local(
                "NOT_A_STREAM",
                format!("`{id}` is not a batch or a watch"),
            )))),
        }
    }

    fn keep(&self, id: &str, held: Held) -> Outcome {
        locked(&self.held).insert(id.to_owned(), held);
        Outcome::Opened
    }

    fn open(&self, id: &str, base: Base, default_page_size: Option<u32>) -> Outcome {
        let url = match base {
            Base::Server => Some(self.server.clone()),
            Base::Alt => Some(self.alt.clone()),
            Base::None => None,
        };
        let host: Arc<dyn FfiHost> = self.host.clone();
        let opened = (|| {
            Ok::<_, FfiError>(Sdk {
                numbers: l2::NumbersClientFfi::new(
                    url.clone(),
                    host.clone(),
                    args::numbers_options(default_page_size),
                )?,
                widgets: l2::WidgetsClientFfi::new(url.clone(), host.clone(), Vec::new())?,
                events: l2::EventsClientFfi::new(url.clone(), host.clone(), Vec::new())?,
            })
        })();
        match opened {
            Ok(sdk) => {
                locked(&self.sdks).insert(id.to_owned(), sdk);
                Outcome::Opened
            }
            Err(error) => refused(failed(error)),
        }
    }

    async fn call(
        &self,
        sdk: &str,
        client: Client,
        method: &str,
        args: &Value,
        trace: Option<&str>,
    ) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        match (client, method) {
            (Client::Widgets, "get_widget") => {
                Box::pin(get_widget(
                    sdk.widgets,
                    args::get_widget(args),
                    ctx(trace.map(str::to_owned), None),
                ))
                .await
            }
            _ => unsupported(format!("the call {client:?}.{method}")),
        }
    }

    async fn call_concurrent(
        &self,
        sdk: &str,
        client: Client,
        method: &str,
        args: &Value,
        n: u32,
    ) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        if (client, method) != (Client::Widgets, "get_widget") {
            return unsupported(format!("the concurrent call {client:?}.{method}"));
        }
        let tasks: Vec<_> = (0..n)
            .map(|_| {
                tokio::spawn(get_widget(
                    sdk.widgets.clone(),
                    args::get_widget(args),
                    FfiCallCtx::default(),
                ))
            })
            .collect();
        let mut of = Vec::new();
        for task in tasks {
            of.push(match task.await {
                Ok(outcome) => outcome,
                Err(error) => refused(local(
                    "CRASHED",
                    format!("a concurrent call crashed: {error}"),
                )),
            });
        }
        Outcome::Values { of }
    }

    fn sync(function: SyncFn, args: &Value) -> Outcome {
        let answered = match function {
            SyncFn::Clamp => l2::api_bones_numbersclient_clamp(args::clamp(args)),
            SyncFn::MaxPageSize => Ok(l2::api_bones_numbersclient_max_page_size()),
            SyncFn::EchoFields => {
                return match l2::api_bones_numbersclient_echo_fields(args::eight_fields(args)) {
                    Ok(bytes) => match l2::EightFields::decode_from_slice(&bytes) {
                        Ok(fields) => Outcome::Value {
                            message: "contract.sdk.v1.EightFields".to_owned(),
                            fields: args::eight_fields_json(&fields),
                        },
                        Err(error) => refused(local("UNDECODABLE", error.to_string())),
                    },
                    Err(error) => refused(failed(error)),
                };
            }
        };
        match answered.map(|bytes| decode_wrapped::<u32>(&bytes)) {
            Ok(Ok(n)) => Outcome::Static { value: json!(n) },
            Ok(Err(error)) => refused(refusal_of_error(&error)),
            Err(error) => refused(failed(error)),
        }
    }

    fn list_open(&self, op: &Op) -> Outcome {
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
            return unsupported(format!("{op:?} as a list"));
        };
        let (client, page_size) = (*client, *page_size);
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        let ctx = ctx(trace.clone(), *prefetch);
        let (opened, item) = match (client, method.as_str()) {
            (Client::Numbers, "list") => (
                l2::api_bones_numbersclient_list(sdk.numbers, args::list_numbers(page_size), ctx),
                Item::Number,
            ),
            (Client::Widgets, "list_widget_parts") => (
                l2::api_bones_widgetsclient_list_widget_parts(
                    sdk.widgets,
                    args::list_widget_parts(args, page_size),
                    ctx,
                ),
                Item::WidgetPart,
            ),
            _ => return unsupported(format!("the list {client:?}.{method}")),
        };
        match opened {
            Ok(list) => self.keep(id, Held::List(list, item)),
            Err(error) => refused(failed(error)),
        }
    }

    async fn list_next(&self, of: &str) -> Outcome {
        let (list, item) = match self.list(of) {
            Ok(held) => held,
            Err(outcome) => return *outcome,
        };
        match list.next().await {
            Ok(Some(bytes)) => page_or_refusal(&bytes, item),
            Ok(None) => Outcome::End,
            Err(error) => refused(failed(error)),
        }
    }

    async fn list_first_page(&self, of: &str) -> Outcome {
        let (list, item) = match self.list(of) {
            Ok(held) => held,
            Err(outcome) => return *outcome,
        };
        match list.first_page().await {
            Ok(bytes) => page_or_refusal(&bytes, item),
            Err(error) => refused(failed(error)),
        }
    }

    /// Reads the list to its end; with `leave_after`, takes that many items
    /// and cancels. Every page whose items were all taken is recorded, as on
    /// the direct lane; a page cut short by the limit is not.
    async fn walk(&self, of: &str, leave_after: Option<u32>) -> Outcome {
        let started = Instant::now();
        let (list, item) = match self.list(of) {
            Ok(held) => held,
            Err(outcome) => return *outcome,
        };
        let limit = leave_after.map(|n| usize::try_from(n).unwrap_or(usize::MAX));
        let (mut pages, mut items, mut over, mut failure) = (Vec::new(), Vec::new(), false, None);
        while limit.is_none_or(|limit| items.len() < limit) {
            match list.next().await {
                Ok(Some(bytes)) => {
                    let page = match page_out(&bytes, item) {
                        Ok(page) => page,
                        Err(refusal) => {
                            failure = Some(*refusal);
                            break;
                        }
                    };
                    let room = limit.map_or(page.items.len(), |limit| limit - items.len());
                    items.extend(page.items.iter().take(room).cloned());
                    if page.items.len() <= room {
                        pages.push(page);
                    }
                }
                Ok(None) => {
                    over = true;
                    break;
                }
                Err(error) => {
                    failure = Some(failed(error));
                    break;
                }
            }
        }
        if limit.is_some() {
            list.cancel();
        }
        Outcome::Walk {
            pages,
            items,
            over,
            refusal: failure,
            elapsed_ms: elapsed_ms(started),
        }
    }

    fn batch_open(&self, id: &str, sdk: &str, ids: &[String]) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        match l2::api_bones_widgetsclient_batch_get_widgets(
            sdk.widgets,
            args::batch_get_widgets(ids),
            FfiCallCtx::default(),
        ) {
            Ok(handle) => self.keep(id, Held::Items(handle)),
            Err(error) => refused(failed(error)),
        }
    }

    async fn batch_read(&self, of: &str) -> Outcome {
        let handle = match self.items(of) {
            Ok(handle) => handle,
            Err(outcome) => return *outcome,
        };
        let mut answers = Vec::new();
        loop {
            match handle.next().await {
                Ok(Some(chunk)) => {
                    let decoded = decode_batch_chunk(&chunk, |bytes| {
                        l2::Widget::decode_from_slice(bytes).map_err(|error| {
                            Error::invalid_argument(format!("a widget does not decode: {error}"))
                        })
                    });
                    match decoded {
                        Ok(results) => answers.extend(results.iter().map(|result| match result {
                            Ok(widget) => widget_value(widget),
                            Err(error) => refused(refusal_of_error(error)),
                        })),
                        Err(error) => return refused(refusal_of_error(&error)),
                    }
                }
                Ok(None) => return Outcome::Values { of: answers },
                Err(error) => return refused(failed(error)),
            }
        }
    }

    async fn watch_open(&self, id: &str, sdk: &str, ticks: u32) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        match Box::pin(l2::api_bones_eventsclient_watch(
            sdk.events,
            args::watch(ticks),
            FfiCallCtx::default(),
        ))
        .await
        {
            Ok(handle) => self.keep(id, Held::Items(handle)),
            Err(error) => refused(failed(error)),
        }
    }

    async fn watch_next(&self, of: &str) -> Outcome {
        let handle = match self.items(of) {
            Ok(handle) => handle,
            Err(outcome) => return *outcome,
        };
        match handle
            .next()
            .await
            .map(|tick| tick.map(|bytes| tick_of(&bytes)))
        {
            Ok(Some(Ok(tick))) => Outcome::Static { value: tick },
            Ok(Some(Err(error))) => refused(*error),
            Ok(None) => Outcome::End,
            Err(error) => refused(failed(error)),
        }
    }

    async fn watch_collect(&self, of: &str, leave_after: Option<u32>) -> Outcome {
        let started = Instant::now();
        let handle = match self.items(of) {
            Ok(handle) => handle,
            Err(outcome) => return *outcome,
        };
        let limit = leave_after.map(|n| usize::try_from(n).unwrap_or(usize::MAX));
        let (mut ticks, mut failure) = (Vec::new(), None);
        if limit == Some(0) {
            handle.cancel();
        }
        while limit != Some(0) {
            match handle.next().await {
                Ok(Some(bytes)) => match tick_of(&bytes) {
                    Ok(tick) => ticks.push(tick),
                    Err(refusal) => {
                        failure = Some(*refusal);
                        break;
                    }
                },
                Ok(None) => break,
                Err(error) => {
                    failure = Some(failed(error));
                    break;
                }
            }
            if limit == Some(ticks.len()) {
                handle.cancel();
                break;
            }
        }
        Outcome::Ticks {
            ticks,
            refusal: failure,
            elapsed_ms: elapsed_ms(started),
        }
    }

    fn span(&self, of: &str) -> Outcome {
        match self.held(of) {
            Ok(Held::List(list, _)) => Outcome::Span {
                traceparent: list.span(),
            },
            Ok(Held::Items(items)) => Outcome::Span {
                traceparent: items.span(),
            },
            Err(outcome) => *outcome,
        }
    }

    /// Runs the ops that act on the host.
    fn host_op(&self, op: &Op) -> Outcome {
        match op {
            Op::HostCaller {
                subject,
                org,
                bearer,
            } => {
                self.host.caller(
                    crate::program::Identity {
                        subject: subject.clone(),
                        org: org.clone(),
                    },
                    bearer.as_deref(),
                );
            }
            Op::HostAnonymous => self.host.anonymous_caller(),
            Op::HostSource { mode } => self.host.source(mode),
            Op::HostTracer { records } => self.host.tracer(*records),
            Op::HostForget => self.host.forget(),
            _ => {}
        }
        Outcome::Unit
    }
}

/// The context of a call: the caller's trace and the fetch-ahead of a list.
fn ctx(traceparent: Option<String>, prefetch: Option<u8>) -> FfiCallCtx {
    FfiCallCtx {
        traceparent,
        prefetch,
        ..FfiCallCtx::default()
    }
}

fn page_or_refusal(bytes: &[u8], item: Item) -> Outcome {
    match page_out(bytes, item) {
        Ok(page) => Outcome::Page { page },
        Err(refusal) => refused(*refusal),
    }
}

fn tick_of(bytes: &[u8]) -> Result<Value, Box<Refusal>> {
    l2::Tick::decode_from_slice(bytes)
        .map(|tick| json!(tick.sequence))
        .map_err(|error| {
            Box::new(local(
                "UNDECODABLE",
                format!("a tick does not decode: {error}"),
            ))
        })
}

async fn get_widget(client: Arc<l2::WidgetsClientFfi>, args: Vec<u8>, ctx: FfiCallCtx) -> Outcome {
    match Box::pin(l2::api_bones_widgetsclient_get_widget(client, args, ctx)).await {
        Ok(bytes) => match l2::Widget::decode_from_slice(&bytes) {
            Ok(widget) => widget_value(&widget),
            Err(error) => refused(local(
                "UNDECODABLE",
                format!("a widget does not decode: {error}"),
            )),
        },
        Err(error) => refused(failed(error)),
    }
}

#[async_trait]
impl Backend for FfiBackend {
    fn name(&self) -> &'static str {
        "ffi"
    }

    async fn run(&self, op: &Op) -> Outcome {
        match op {
            Op::Open {
                id,
                base,
                default_page_size,
            } => self.open(id, *base, *default_page_size),
            Op::Call {
                sdk,
                client,
                method,
                args,
                trace,
                ..
            } => Box::pin(self.call(sdk, *client, method, args, trace.as_deref())).await,
            Op::CallConcurrent {
                sdk,
                client,
                method,
                args,
                n,
                ..
            } => Box::pin(self.call_concurrent(sdk, *client, method, args, *n)).await,
            Op::Sync { function, args, .. } => Self::sync(*function, args),
            Op::ListOpen { .. } => self.list_open(op),
            Op::ListNext { of, .. } => self.list_next(of).await,
            Op::ListFirstPage { of, .. } => self.list_first_page(of).await,
            Op::ListWithPrefetch { of, pages } => match self.list(of) {
                Ok((list, _)) => {
                    list.with_prefetch(*pages);
                    Outcome::Unit
                }
                Err(outcome) => *outcome,
            },
            Op::ListCancel { of } => match self.held(of) {
                Ok(Held::List(list, _)) => {
                    list.cancel();
                    Outcome::Unit
                }
                Ok(Held::Items(items)) => {
                    items.cancel();
                    Outcome::Unit
                }
                Err(outcome) => *outcome,
            },
            Op::ListSpan { of, .. } => self.span(of),
            Op::Walk {
                of, leave_after, ..
            } => self.walk(of, *leave_after).await,
            Op::BatchOpen { id, sdk, ids } => self.batch_open(id, sdk, ids),
            Op::BatchRead { of, .. } => self.batch_read(of).await,
            Op::WatchOpen { id, sdk, ticks } => Box::pin(self.watch_open(id, sdk, *ticks)).await,
            Op::WatchNext { of, .. } => self.watch_next(of).await,
            Op::WatchCollect {
                of, leave_after, ..
            } => self.watch_collect(of, *leave_after).await,
            Op::Release { .. } => {
                locked(&self.held).clear();
                Outcome::Unit
            }
            Op::HostCaller { .. }
            | Op::HostAnonymous
            | Op::HostSource { .. }
            | Op::HostTracer { .. }
            | Op::HostForget => self.host_op(op),
            // The trace a caller is inside travels in each op's own `trace`.
            Op::HostTrace { .. } => Outcome::Unit,
            other => unsupported(format!("{other:?}")),
        }
    }

    async fn host_seen(&self) -> HostSeen {
        self.host.seen()
    }

    async fn spans(&self) -> Vec<SpanRecord> {
        self.host.spans()
    }

    async fn surface(&self, member: &str, kind: &str) -> Result<(), String> {
        surface_has(SURFACE, member, kind)
    }
}

/// Whether `methods` (the `l2-methods.json` of the service) lists `member` as
/// a method of `kind` that this backend has an export for.
fn surface_has(methods: &str, member: &str, kind: &str) -> Result<(), String> {
    let methods: Value = serde_json::from_str(methods)
        .map_err(|error| format!("the surface does not parse: {error}"))?;
    let found = methods["methods"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|method| {
            method["rust"].as_str() == Some(member) && method["kind"].as_str() == Some(kind)
        });
    let Some(found) = found else {
        return Err(format!("`{member}` is not a `{kind}` of the surface"));
    };
    let export = found["export"].as_str().unwrap_or_default();
    if EXPORTS.contains(&export) {
        Ok(())
    } else {
        Err(format!(
            "`{member}` is exported as `{export}`, which the ffi backend does not call"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_export_of_the_surface_has_a_call_here() {
        let methods: Value = serde_json::from_str(SURFACE).expect("parses");
        let mut exports: Vec<&str> = methods["methods"]
            .as_array()
            .expect("methods")
            .iter()
            .filter_map(|method| method["export"].as_str())
            .collect();
        exports.sort_unstable();
        assert_eq!(exports, EXPORTS);
    }

    #[test]
    fn the_surface_names_a_member_by_its_rust_name_and_kind() {
        assert_eq!(surface_has(SURFACE, "list", "list"), Ok(()));
        assert_eq!(surface_has(SURFACE, "watch", "stream"), Ok(()));
        assert!(surface_has(SURFACE, "list", "stream").is_err());
        assert!(surface_has(SURFACE, "nope", "list").is_err());
        assert!(surface_has("{", "list", "list").is_err());
    }

    #[test]
    fn a_member_with_no_export_here_is_refused() {
        let methods = r#"{"methods":[{"export":"api_bones__X__y","rust":"y","kind":"sync"}]}"#;
        let refused = surface_has(methods, "y", "sync").expect_err("no call");
        assert!(refused.contains("api_bones__X__y"));
    }

    #[test]
    fn an_op_the_exports_cannot_run_is_refused_as_unsupported() {
        let outcome = unsupported("a fault");
        let refusal = outcome.refusal().expect("a refusal");
        assert_eq!(
            (refusal.class.as_str(), refusal.code.as_str()),
            ("call", "UNSUPPORTED")
        );
    }

    #[test]
    fn a_page_is_projected_with_its_items_and_flags() {
        use api_bones_page::Page;
        use api_bones_sdk::__private::encode_page;
        let page = Page {
            from_cache: true,
            has_next: true,
            items: vec![l2::Number {
                value: 7,
                ..l2::Number::default()
            }]
            .into(),
            revision: "r".to_owned(),
            total: None,
        };
        let bytes = encode_page(&page, buffa::Message::encode_to_vec);
        let out = page_out(&bytes, Item::Number).expect("a page");
        assert_eq!(
            out,
            PageOut {
                items: vec![json!(7)],
                has_next: true,
                from_cache: true,
                revision: true
            }
        );
        assert_eq!(
            page_out(&[0xff], Item::Number)
                .expect_err("garbage")
                .connect,
            "invalid_argument"
        );
    }

    #[test]
    fn an_item_is_its_number_or_its_part_name_and_garbage_decodes_to_neither() {
        let number = l2::Number {
            value: 7,
            ..l2::Number::default()
        }
        .encode_to_vec();
        assert_eq!(Item::Number.value(&number).ok(), Some(json!(7)));
        let part = l2::WidgetPart {
            name: "gear".to_owned(),
            ..l2::WidgetPart::default()
        }
        .encode_to_vec();
        assert_eq!(Item::WidgetPart.value(&part).ok(), Some(json!("gear")));
        assert!(Item::Number.value(&[0xff]).is_err());
        assert!(Item::WidgetPart.value(&[0xff]).is_err());
    }

    #[test]
    fn a_tick_is_its_sequence_and_garbage_is_undecodable() {
        let tick = l2::Tick {
            sequence: 3,
            ..l2::Tick::default()
        }
        .encode_to_vec();
        assert_eq!(tick_of(&tick), Ok(json!(3)));
        assert_eq!(tick_of(&[0xff]).expect_err("garbage").code, "UNDECODABLE");
    }

    #[test]
    fn a_widget_is_a_value_of_its_three_fields() {
        let widget = l2::Widget {
            id: "i".to_owned(),
            name: "n".to_owned(),
            kind: "k".to_owned(),
            ..l2::Widget::default()
        };
        assert_eq!(
            widget_value(&widget),
            Outcome::Value {
                message: "contract.v1.Widget".to_owned(),
                fields: json!({"id": "i", "name": "n", "kind": "k"})
            }
        );
    }

    #[test]
    fn the_static_exports_answer_without_a_server() {
        assert_eq!(
            FfiBackend::sync(SyncFn::Clamp, &json!({"value": 9, "low": 1, "high": 5})),
            Outcome::Static { value: json!(5) }
        );
        assert_eq!(
            FfiBackend::sync(SyncFn::MaxPageSize, &json!({})),
            Outcome::Static { value: json!(1000) }
        );
        let echoed = FfiBackend::sync(
            SyncFn::EchoFields,
            &json!({"name": "n", "offset": "-1", "serial": "2"}),
        );
        let Outcome::Value { message, fields } = echoed else {
            panic!("not a value: {echoed:?}")
        };
        assert_eq!(message, "contract.sdk.v1.EightFields");
        assert_eq!(fields["offset"], json!("-1"));
        assert_eq!(fields["serial"], json!("2"));
        assert_eq!(fields["quantity"], json!(0));
    }
}

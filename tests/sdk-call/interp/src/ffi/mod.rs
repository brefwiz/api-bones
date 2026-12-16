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
use crate::formatted::{formatted_in, rendering};
use api_bones_sdk_testkit::program::{
    Base, Client, FLEET_HTTP, FLEET_HTTPS, NUMBER_ITEM, Op, OpId, SyncFn, WIDGET_PART_ITEM,
};
use host::SharedHost;
use refusal::{refusal, refusal_of_error};

/// Every export this backend calls; a surface member must be one of them.
const EXPORTS: [&str; 21] = [
    "api_bones__EventsClient__watch",
    "api_bones__Label__text",
    "api_bones__NumbersClient__MAX_PAGE_SIZE",
    "api_bones__NumbersClient__clamp",
    "api_bones__NumbersClient__echo_fields",
    "api_bones__NumbersClient__list",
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

/// The exports of the surface this backend never calls: the session pair and
/// the browser-host members run only in the browser lane; the credential
/// objects, held or pinned, and the host interface surfaces are not carried over
/// the FFI, the SQL session runs only over the Node transport, as does the
/// background watch, a client opened over another client runs in the
/// client-constructor lanes with its own steps, and a root member is
/// a member of the TypeScript entry that the FFI does not export.
#[cfg(test)]
const UNCALLED: [&str; 25] = [
    "api_bones__DeskClient__over_lobby",
    "api_bones__DeskClient__session_in_hand",
    "api_bones__EventsClient__background_watch",
    "api_bones__HeldCredential__subject",
    "api_bones__LabelWatch__read",
    "api_bones__LabelWatch__read_card",
    "api_bones__LabelWatch__read_within",
    "api_bones__LobbyClient__enter",
    "api_bones__PinnedCredential__repin",
    "api_bones__SessionClient__hold_credential",
    "api_bones__SessionClient__hold_pinned_credential",
    "api_bones__SessionClient__open_session",
    "api_bones__SessionClient__who_am_i",
    "api_bones__SqlSession__connect_sql",
    "api_bones__SqlSession__end_sql",
    "api_bones__SqlSession__query_sql",
    "api_bones__WidgetsClient__claim_widget",
    "api_bones__WidgetsClient__draft",
    "api_bones__WidgetsClient__move_page_to",
    "api_bones__WidgetsClient__recalled_widget_name",
    "api_bones__WidgetsClient__remember_draft",
    "api_bones__WidgetsClient__unclaim_widget",
    "api_bones__WidgetsClient__watch_labels",
    "api_bones__entry_digits__halved",
    "api_bones__sql_fixtures__sql_session",
];

/// The methods of the surface under test, by export.
const SURFACE: &str = include_str!("../../../../../api-bones-test-service-sdk-ts/l2-methods.json");

/// The clients one `open` makes.
#[derive(Clone)]
struct Sdk {
    numbers: Option<Arc<l2::NumbersClientFfi>>,
    widgets: Option<Arc<l2::WidgetsClientFfi>>,
    events: Option<Arc<l2::EventsClientFfi>>,
}

impl Sdk {
    fn numbers(&self) -> Result<Arc<l2::NumbersClientFfi>, Box<Outcome>> {
        self.numbers.clone().ok_or_else(|| unopened("numbers"))
    }

    fn widgets(&self) -> Result<Arc<l2::WidgetsClientFfi>, Box<Outcome>> {
        self.widgets.clone().ok_or_else(|| unopened("widgets"))
    }

    fn events(&self) -> Result<Arc<l2::EventsClientFfi>, Box<Outcome>> {
        self.events.clone().ok_or_else(|| unopened("events"))
    }
}

/// The refusal of a call to a client that was not opened.
fn unopened(client: &str) -> Box<Outcome> {
    Box::new(refused(local(
        "NOT_OPEN",
        format!("the {client} client was not opened"),
    )))
}

/// The export an op names and what it is called with.
struct Export<'a> {
    client: Client,
    method: &'a str,
    args: &'a Value,
    trace: Option<&'a str>,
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
    /// A view, as the object a host holds one strong reference to.
    View(Arc<l2::WidgetViewFfi>),
    /// The caption of a view.
    Label(Arc<l2::LabelFfi>),
    /// An open the constructor refused. The refusal is the outcome of the
    /// first call on that SDK, where the contract names it.
    Refused(Box<Refusal>),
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
        emitter: String::new(),
        page_kind: None,
        delivered_pages: None,
        delivered_items: None,
        violations: Vec::new(),
        retryable: false,
        wait_ms: None,
        message: message.into(),
        formatted: Value::Null,
    }
}

fn refused(refusal: Refusal) -> Outcome {
    Outcome::Refused { refusal }
}

/// The `ticks` argument of a watch.
fn ticks_of(args: &Value) -> Option<u32> {
    args.get("ticks")
        .and_then(Value::as_u64)
        .and_then(|ticks| u32::try_from(ticks).ok())
}

fn unsupported(what: impl std::fmt::Display) -> Outcome {
    refused(local(
        "UNSUPPORTED",
        format!("the ffi backend cannot run {what}"),
    ))
}

/// A scalar answer as the value a program judges it by.
fn as_text(bytes: &[u8]) -> Result<Value, Error> {
    decode_wrapped::<String>(bytes).map(Value::String)
}

fn as_flag(bytes: &[u8]) -> Result<Value, Error> {
    decode_wrapped::<bool>(bytes).map(Value::Bool)
}

fn as_count(bytes: &[u8]) -> Result<Value, Error> {
    decode_wrapped::<u32>(bytes).map(|count| json!(count))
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
    /// The `CallError` bytes each call was refused with, by call id, so a
    /// later op can render the refusal.
    refusals: Mutex<BTreeMap<OpId, Vec<u8>>>,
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
            refusals: Mutex::default(),
        }
    }

    fn sdk(&self, id: &str) -> Result<Sdk, Box<Outcome>> {
        if let Some(Held::Refused(refusal)) = locked(&self.held).get(id) {
            return Err(Box::new(refused((**refusal).clone())));
        }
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
            Held::Refused(refusal) => Err(Box::new(refused(*refusal))),
            Held::Items(_) | Held::View(_) | Held::Label(_) => Err(Box::new(refused(local(
                "NOT_A_LIST",
                format!("`{id}` is not a list"),
            )))),
        }
    }

    fn items(&self, id: &str) -> Result<Arc<FfiHandle>, Box<Outcome>> {
        match self.held(id)? {
            Held::Items(items) => Ok(items),
            Held::Refused(refusal) => Err(Box::new(refused(*refusal))),
            Held::List(..) | Held::View(_) | Held::Label(_) => Err(Box::new(refused(local(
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
        let url = self.url_of(base);
        let host: Arc<dyn FfiHost> = self.host.clone();
        let opened = (|| {
            Ok::<_, FfiError>(Sdk {
                numbers: Some(l2::NumbersClientFfi::new(
                    url.clone(),
                    host.clone(),
                    args::numbers_options(default_page_size),
                )?),
                widgets: Some(l2::WidgetsClientFfi::new(
                    url.clone(),
                    host.clone(),
                    Vec::new(),
                )?),
                events: Some(l2::EventsClientFfi::new(
                    url.clone(),
                    host.clone(),
                    Vec::new(),
                )?),
            })
        })();
        self.hold_opened(id, url.is_none(), opened)
    }

    /// Opens the one client `client` at `base` and holds it as the SDK `id`.
    fn open_client(&self, id: &str, base: Base, client: Client) -> Outcome {
        let url = self.url_of(base);
        let host: Arc<dyn FfiHost> = self.host.clone();
        let opened = (|| {
            let mut sdk = Sdk {
                numbers: None,
                widgets: None,
                events: None,
            };
            match client {
                Client::Numbers => {
                    sdk.numbers = Some(l2::NumbersClientFfi::new(
                        url.clone(),
                        host,
                        args::numbers_options(None),
                    )?);
                }
                Client::Widgets => {
                    sdk.widgets = Some(l2::WidgetsClientFfi::new(url.clone(), host, Vec::new())?);
                }
                Client::Events => {
                    sdk.events = Some(l2::EventsClientFfi::new(url.clone(), host, Vec::new())?);
                }
            }
            Ok::<_, FfiError>(sdk)
        })();
        self.hold_opened(id, url.is_none(), opened)
    }

    fn url_of(&self, base: Base) -> Option<String> {
        match base {
            Base::Server => Some(self.server.clone()),
            Base::Alt => Some(self.alt.clone()),
            Base::FleetHttp => Some(FLEET_HTTP.to_owned()),
            Base::FleetHttps => Some(FLEET_HTTPS.to_owned()),
            Base::None => None,
        }
    }

    /// Keeps the SDK `id`, or the refusal its calls answer.
    fn hold_opened(&self, id: &str, no_base: bool, opened: Result<Sdk, FfiError>) -> Outcome {
        match opened {
            Ok(sdk) => {
                locked(&self.held).remove(id);
                locked(&self.sdks).insert(id.to_owned(), sdk);
                Outcome::Opened
            }
            // A native caller has no page origin: a missing base address is
            // refused at open, as the direct lane refuses it, and the id
            // keeps what it held before.
            Err(error) if no_base => refused(failed(error)),
            Err(error) => {
                locked(&self.sdks).remove(id);
                locked(&self.held).insert(id.to_owned(), Held::Refused(Box::new(failed(error))));
                Outcome::Opened
            }
        }
    }

    async fn call(
        &self,
        id: &str,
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
                let (outcome, refused_with) = Box::pin(get_widget_kept(
                    match sdk.widgets() {
                        Ok(client) => client,
                        Err(outcome) => return *outcome,
                    },
                    args::get_widget(args),
                    ctx(&self.host, trace.map(str::to_owned), None),
                ))
                .await;
                if let Some(bytes) = refused_with {
                    locked(&self.refusals).insert(id.to_owned(), bytes);
                }
                outcome
            }
            _ => unsupported(format!("the call {client:?}.{method}")),
        }
    }

    /// `remember_widget`: the export asks its call environment for the host's
    /// store, which this backend's host does not supply, so it is refused
    /// before anything is sent.
    async fn remember(&self, id: &str, sdk: &str, widget: &str) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        let args = args::get_widget(&json!({"id": widget}));
        match Box::pin(l2::api_bones_widgetsclient_remember_widget(
            match sdk.widgets() {
                Ok(client) => client,
                Err(outcome) => return *outcome,
            },
            args,
            ctx(&self.host, None, None),
        ))
        .await
        {
            Ok(bytes) => match l2::Widget::decode_from_slice(&bytes) {
                Ok(widget) => widget_value(&widget),
                Err(error) => refused(local(
                    "UNDECODABLE",
                    format!("a widget does not decode: {error}"),
                )),
            },
            Err(error) => {
                let FfiError::Call { bytes } = error;
                locked(&self.refusals).insert(id.to_owned(), bytes.clone());
                refused(refusal(&bytes))
            }
        }
    }

    /// One concurrent call per entry of `each`, answered in the order of the entries.
    async fn call_each<'a>(
        &self,
        sdk: &str,
        client: Client,
        method: &str,
        each: impl IntoIterator<Item = &'a Value>,
    ) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        if (client, method) != (Client::Widgets, "get_widget") {
            return unsupported(format!("the concurrent call {client:?}.{method}"));
        }
        let widgets = match sdk.widgets() {
            Ok(client) => client,
            Err(outcome) => return *outcome,
        };
        let tasks: Vec<_> = each
            .into_iter()
            .map(|args| {
                tokio::spawn(get_widget(
                    widgets.clone(),
                    args::get_widget(args),
                    ctx(&self.host, None, None),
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

    /// The refusal `of` rendered through the core formatter.
    fn render(&self, of: &str, locale: &str, time_zone: Option<&str>) -> Outcome {
        let Some(bytes) = locked(&self.refusals).get(of).cloned() else {
            return unsupported(format!("rendering `{of}`, which is no refused call"));
        };
        rendering(&formatted_in(bytes, locale, time_zone))
    }

    fn sync(function: SyncFn, args: &Value) -> Outcome {
        let answered = match function {
            SyncFn::Clamp => l2::api_bones_numbersclient_clamp(args::clamp(args)),
            SyncFn::MaxPageSize => Ok(l2::api_bones_numbersclient_max_page_size()),
            SyncFn::Doubled => l2::api_bones_digits_doubled(args::doubled(args)),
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
        let ctx = ctx(&self.host, trace.clone(), *prefetch);
        let (opened, item) = match (client, method.as_str()) {
            (Client::Numbers, "list") => (
                l2::api_bones_numbersclient_list(
                    match sdk.numbers() {
                        Ok(client) => client,
                        Err(outcome) => return *outcome,
                    },
                    args::list_numbers(page_size),
                    ctx,
                ),
                Item::Number,
            ),
            (Client::Widgets, "list_widget_parts") => (
                l2::api_bones_widgetsclient_list_widget_parts(
                    match sdk.widgets() {
                        Ok(client) => client,
                        Err(outcome) => return *outcome,
                    },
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
            match sdk.widgets() {
                Ok(client) => client,
                Err(outcome) => return *outcome,
            },
            args::batch_get_widgets(ids),
            ctx(&self.host, None, None),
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
            match sdk.events() {
                Ok(client) => client,
                Err(outcome) => return *outcome,
            },
            args::watch(ticks),
            ctx(&self.host, None, None),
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
            Ok(Held::Refused(refusal)) => refused(*refusal),
            Ok(Held::View(_) | Held::Label(_)) => unsupported("the span of an object"),
            Err(outcome) => *outcome,
        }
    }

    /// The object `id` names. An object released or never issued is refused
    /// as a released handle.
    fn object(&self, id: &str) -> Result<Held, Box<Outcome>> {
        match locked(&self.held).get(id) {
            Some(held @ (Held::View(_) | Held::Label(_))) => Ok(held.clone()),
            Some(_) => Err(Box::new(refused(local(
                "NOT_AN_OBJECT",
                format!("`{id}` is not an object"),
            )))),
            None => Err(Box::new(refused(refusal_of_error(
                &Error::handle_released(),
            )))),
        }
    }

    /// The refusal an export failed with, kept under `id` so a later op can
    /// render it.
    fn failed_call(&self, id: &str, error: FfiError) -> Outcome {
        let FfiError::Call { bytes } = error;
        let outcome = refused(refusal(&bytes));
        locked(&self.refusals).insert(id.to_owned(), bytes);
        outcome
    }

    /// The outcome of an export that answers a scalar.
    fn scalar(
        &self,
        id: &str,
        answered: Result<Vec<u8>, FfiError>,
        decode: fn(&[u8]) -> Result<Value, Error>,
    ) -> Outcome {
        match answered {
            Ok(bytes) => match decode(&bytes) {
                Ok(value) => Outcome::Static { value },
                Err(error) => refused(refusal_of_error(&error)),
            },
            Err(error) => self.failed_call(id, error),
        }
    }

    /// The outcome of an export that answers an object: it is held under `id`.
    fn kept<T>(
        &self,
        id: &str,
        answered: Result<Arc<T>, FfiError>,
        held: fn(Arc<T>) -> Held,
    ) -> Outcome {
        match answered {
            Ok(object) => self.keep(id, held(object)),
            Err(error) => self.failed_call(id, error),
        }
    }

    /// An object op: opens, calls, derives from or releases an object through
    /// the exports of the uniffi surface.
    async fn object_op(&self, op: &Op) -> Outcome {
        match op {
            Op::ObjectOpen {
                id,
                sdk,
                client,
                method,
                args,
                trace,
            } => {
                let export = Export {
                    client: *client,
                    method,
                    args,
                    trace: trace.as_deref(),
                };
                self.object_open(id, sdk, &export).await
            }
            Op::ObjectSub { id, of, method } => self.object_sub(id, of, method),
            Op::ObjectPass {
                id,
                sdk,
                client,
                method,
                of,
            } => self.object_pass(id, sdk, *client, method, of),
            Op::ObjectRelease { of } => {
                // Releasing twice, or an object never issued, is a no-op.
                locked(&self.held).remove(of);
                Outcome::Unit
            }
            Op::ObjectCollect => {
                // The host drops what it let go of without releasing, then
                // collects its garbage.
                locked(&self.held)
                    .retain(|_, held| !matches!(held, Held::View(_) | Held::Label(_)));
                Outcome::Unit
            }
            other => route_object_method!(
                self,
                other,
                unsupported(format!("{other:?}, which is no object op"))
            ),
        }
    }

    /// Opens an object through an export of a client.
    async fn object_open(&self, id: &str, sdk: &str, export: &Export<'_>) -> Outcome {
        let Export {
            client,
            method,
            args,
            trace,
        } = *export;
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        if (client, method) != (Client::Widgets, "open_view") {
            return unsupported(format!("`{method}` of {client:?}, which opens no object"));
        }
        let opened = Box::pin(l2::api_bones_widgetsclient_open_view(
            match sdk.widgets() {
                Ok(client) => client,
                Err(outcome) => return *outcome,
            },
            args::open_view(args),
            ctx(&self.host, trace.map(str::to_owned), None),
        ))
        .await;
        self.kept(id, opened, Held::View)
    }

    /// Calls a method of an SDK or of a held object.
    async fn object_call(&self, id: &str, of: &str, method: &str, args: &Value) -> Outcome {
        let widgets = locked(&self.sdks)
            .get(of)
            .and_then(|sdk| sdk.widgets.clone());
        if let Some(widgets) = widgets {
            return match method {
                "live_views" => self.scalar(
                    id,
                    l2::api_bones_widgetsclient_live_views(widgets, Vec::new()),
                    as_count,
                ),
                _ => unsupported(format!("`{method}` of the SDK `{of}`")),
            };
        }
        let held = match self.object(of) {
            Ok(held) => held,
            Err(outcome) => return *outcome,
        };
        match (held, method) {
            (Held::View(view), "name") => {
                self.scalar(id, l2::api_bones_widgetview_name(view, Vec::new()), as_text)
            }
            (Held::View(view), "kind_is") => self.scalar(
                id,
                l2::api_bones_widgetview_kind_is(view, args::kind_is(args)),
                as_flag,
            ),
            (Held::View(view), "reload") => {
                let reloaded = Box::pin(l2::api_bones_widgetview_reload(
                    view,
                    Vec::new(),
                    ctx(&self.host, None, None),
                ))
                .await;
                self.kept(id, reloaded, Held::View)
            }
            (Held::View(view), "close_watches") => {
                match l2::api_bones_widgetview_close_watches(view, Vec::new()) {
                    Ok(_) => Outcome::Unit,
                    Err(error) => self.failed_call(id, error),
                }
            }
            (Held::Label(label), "text") => {
                self.scalar(id, l2::api_bones_label_text(label, Vec::new()), as_text)
            }
            _ => unsupported(format!("`{method}` of the object `{of}`")),
        }
    }

    /// Opens a stream through a method of a held object.
    async fn object_stream(&self, id: &str, of: &str, method: &str, args: &Value) -> Outcome {
        let held = match self.object(of) {
            Ok(held) => held,
            Err(outcome) => return *outcome,
        };
        let (Held::View(view), "watch") = (held, method) else {
            return unsupported(format!("`{method}` is no stream of `{of}`"));
        };
        let Some(ticks) = ticks_of(args) else {
            return unsupported(format!("a watch of `{of}` with no `ticks`"));
        };
        match Box::pin(l2::api_bones_widgetview_watch(
            view,
            args::watch(ticks),
            ctx(&self.host, None, None),
        ))
        .await
        {
            Ok(handle) => self.keep(id, Held::Items(handle)),
            Err(error) => self.failed_call(id, error),
        }
    }

    /// Opens a stream through the widgets client export accepting a held view.
    async fn pass_stream(
        &self,
        id: &str,
        sdk: &str,
        objects: &[OpId],
        method: &str,
        args: &Value,
    ) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        let [object] = objects else {
            return unsupported("a stream of other than one object");
        };
        let held = match self.object(object) {
            Ok(held) => held,
            Err(outcome) => return *outcome,
        };
        let (Held::View(view), "watch_view") = (held, method) else {
            return unsupported(format!("`{method}` is no stream taking `{object}`"));
        };
        let Some(ticks) = ticks_of(args) else {
            return unsupported(format!("a watch taking `{object}` with no `ticks`"));
        };
        match Box::pin(l2::api_bones_widgetsclient_watch_view(
            match sdk.widgets() {
                Ok(client) => client,
                Err(outcome) => return *outcome,
            },
            args::watch(ticks),
            ctx(&self.host, None, None),
            view,
        ))
        .await
        {
            Ok(handle) => self.keep(id, Held::Items(handle)),
            Err(error) => self.failed_call(id, error),
        }
    }

    /// Calls a method of a held object that returns a sub-object.
    fn object_sub(&self, id: &str, of: &str, method: &str) -> Outcome {
        let held = match self.object(of) {
            Ok(held) => held,
            Err(outcome) => return *outcome,
        };
        match (held, method) {
            (Held::View(view), "label") => self.kept(
                id,
                l2::api_bones_widgetview_label(view, Vec::new()),
                Held::Label,
            ),
            _ => unsupported(format!("`{method}` is no sub-object of `{of}`")),
        }
    }

    /// Calls an export of a client that receives held objects as arguments.
    fn object_pass(
        &self,
        id: &str,
        sdk: &str,
        client: Client,
        method: &str,
        of: &[OpId],
    ) -> Outcome {
        let sdk = match self.sdk(sdk) {
            Ok(sdk) => sdk,
            Err(outcome) => return *outcome,
        };
        let [first, second] = of else {
            return unsupported("a pass of other than two objects");
        };
        let (first, second) = match (self.object(first), self.object(second)) {
            (Ok(first), Ok(second)) => (first, second),
            (Err(outcome), _) | (_, Err(outcome)) => return *outcome,
        };
        match (client, method, first, second) {
            (Client::Widgets, "same_widget", Held::View(a), Held::View(b)) => self.scalar(
                id,
                l2::api_bones_widgetsclient_same_widget(
                    match sdk.widgets() {
                        Ok(client) => client,
                        Err(outcome) => return *outcome,
                    },
                    Vec::new(),
                    a,
                    b,
                ),
                as_flag,
            ),
            _ => unsupported(format!(
                "`{method}` of {client:?}, which does not take these objects"
            )),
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
                    api_bones_sdk_testkit::program::Identity {
                        subject: subject.clone(),
                        org: org.clone(),
                    },
                    bearer.as_deref(),
                );
            }
            Op::HostAnonymous => self.host.anonymous_caller(),
            Op::HostSource { mode } => self.host.source(mode),
            Op::HostBaggage { text } => self.host.set_baggage(text.as_deref()),
            Op::HostTracer { records } => self.host.tracer(*records),
            Op::HostForget => self.host.forget(),
            _ => {}
        }
        Outcome::Unit
    }
}

/// The context of a call: the caller's trace and baggage, and the fetch-ahead
/// of a list.
fn ctx(host: &host::SharedHost, traceparent: Option<String>, prefetch: Option<u8>) -> FfiCallCtx {
    FfiCallCtx {
        traceparent,
        baggage: host.baggage(),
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
    get_widget_kept(client, args, ctx).await.0
}

/// The outcome of `get_widget`, and the `CallError` bytes it was refused with.
async fn get_widget_kept(
    client: Arc<l2::WidgetsClientFfi>,
    args: Vec<u8>,
    ctx: FfiCallCtx,
) -> (Outcome, Option<Vec<u8>>) {
    match Box::pin(l2::api_bones_widgetsclient_get_widget(client, args, ctx)).await {
        Ok(bytes) => match l2::Widget::decode_from_slice(&bytes) {
            Ok(widget) => (widget_value(&widget), None),
            Err(error) => (
                refused(local(
                    "UNDECODABLE",
                    format!("a widget does not decode: {error}"),
                )),
                None,
            ),
        },
        Err(error) => {
            let FfiError::Call { bytes } = error;
            (refused(refusal(&bytes)), Some(bytes))
        }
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
            Op::OpenClient { id, base, client } => self.open_client(id, *base, *client),
            Op::Call {
                id,
                sdk,
                client,
                method,
                args,
                trace,
            } => Box::pin(self.call(id, sdk, *client, method, args, trace.as_deref())).await,
            Op::CallConcurrent { .. } | Op::CallEach { .. } => match op.fan_out() {
                Some((sdk, client, method, each)) => {
                    Box::pin(self.call_each(sdk, client, method, each)).await
                }
                None => unsupported(format!("{op:?}")),
            },
            Op::Sync { function, args, .. } => Self::sync(*function, args),
            Op::HostRemember { id, sdk, widget } => self.remember(id, sdk, widget).await,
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
            Op::ListResumeAt { of, cursor } => match self.list(of) {
                Ok((list, _)) => {
                    list.resume_at(cursor.clone());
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
                Ok(Held::Refused(refusal)) => refused(*refusal),
                Ok(Held::View(_) | Held::Label(_)) => unsupported("cancelling an object"),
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
                // A pending read holds its list, so dropping the entry alone
                // would not end it.
                let dropped = std::mem::take(&mut *locked(&self.held));
                for held in dropped.into_values() {
                    if let Held::List(list, _) = held {
                        list.cancel();
                    }
                }
                Outcome::Unit
            }
            Op::CatalogRender {
                of,
                locale,
                time_zone,
                ..
            } => self.render(of, locale, time_zone.as_deref()),
            // The native core embeds every locale: nothing is left to load.
            // The trace a caller is inside travels in each op's own `trace`.
            Op::CatalogLoad { .. } | Op::HostTrace { .. } => Outcome::Unit,
            Op::HostCaller { .. }
            | Op::HostAnonymous
            | Op::FleetBare
            | Op::HostBare
            | Op::HostSource { .. }
            | Op::HostBaggage { .. }
            | Op::HostTracer { .. }
            | Op::HostForget => self.host_op(op),
            object_ops!() => Box::pin(self.object_op(op)).await,
            other => unsupported(format!("{other:?}")),
        }
    }

    async fn host_seen(&self) -> HostSeen {
        self.host.seen()
    }

    async fn spans(&self) -> Vec<SpanRecord> {
        self.host.spans()
    }

    async fn span_texts(&self) -> Vec<String> {
        self.host.span_texts()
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
            .filter(|export| !UNCALLED.contains(export))
            .collect();
        exports.sort_unstable();
        assert_eq!(exports, EXPORTS);
    }

    #[test]
    fn every_uncalled_export_is_on_the_surface_and_refused() {
        let methods: Value = serde_json::from_str(SURFACE).expect("parses");
        let methods = methods["methods"].as_array().expect("methods");
        for export in UNCALLED {
            assert!(!EXPORTS.contains(&export), "`{export}` is also called");
            let method = methods
                .iter()
                .find(|method| method["export"].as_str() == Some(export))
                .unwrap_or_else(|| panic!("`{export}` is no longer on the surface"));
            let (rust, kind) = (method["rust"].as_str(), method["kind"].as_str());
            let refused = surface_has(SURFACE, rust.expect("rust"), kind.expect("kind"))
                .expect_err("an uncalled export is refused");
            assert!(
                refused.contains("which the ffi backend does not call"),
                "`{export}`: {refused}"
            );
        }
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

    fn backend() -> FfiBackend {
        FfiBackend::new("http://127.0.0.1:1", "http://127.0.0.1:2")
    }

    async fn opened() -> FfiBackend {
        let backend = backend();
        let open = Op::Open {
            id: "sdk".to_owned(),
            base: Base::Server,
            default_page_size: None,
        };
        assert_eq!(backend.run(&open).await, Outcome::Opened);
        backend
    }

    fn object_call(of: &str, method: &str) -> Op {
        Op::ObjectCall {
            id: "o".to_owned(),
            of: of.to_owned(),
            method: method.to_owned(),
            args: json!({}),
        }
    }

    fn object_pass(sdk: &str, method: &str, of: &[&str]) -> Op {
        Op::ObjectPass {
            id: "p".to_owned(),
            sdk: sdk.to_owned(),
            client: Client::Widgets,
            method: method.to_owned(),
            of: of.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    fn object_open(sdk: &str, method: &str) -> Op {
        Op::ObjectOpen {
            id: "v".to_owned(),
            sdk: sdk.to_owned(),
            client: Client::Widgets,
            method: method.to_owned(),
            args: json!({"id": "w1"}),
            trace: None,
        }
    }

    fn assert_refused(outcome: &Outcome, code: &str) {
        let refusal = outcome.refusal().expect("a refusal");
        assert_eq!(refusal.code, code, "{refusal:?}");
    }

    fn assert_released(outcome: &Outcome) {
        assert_refused(outcome, "HANDLE_RELEASED");
        let refusal = outcome.refusal().expect("a refusal");
        assert_eq!(refusal.connect, "failed_precondition");
        assert_eq!(refusal.platform, "GONE");
    }

    #[tokio::test]
    async fn an_object_never_issued_or_released_refuses_every_use_as_released() {
        let backend = opened().await;
        assert_released(&backend.run(&object_call("gone", "name")).await);
        assert_released(&backend.run(&object_call("gone", "reload")).await);
        let sub = Op::ObjectSub {
            id: "l".to_owned(),
            of: "gone".to_owned(),
            method: "label".to_owned(),
        };
        assert_released(&backend.run(&sub).await);
        let pass = object_pass("sdk", "same_widget", &["gone", "gone"]);
        assert_released(&backend.run(&pass).await);
    }

    #[tokio::test]
    async fn a_pass_needs_an_open_sdk_two_objects_and_a_known_method() {
        let backend = opened().await;
        assert_refused(
            &backend
                .run(&object_pass("nowhere", "same_widget", &["a", "b"]))
                .await,
            "NOT_OPEN",
        );
        assert_refused(
            &backend
                .run(&object_pass("sdk", "same_widget", &["a"]))
                .await,
            "UNSUPPORTED",
        );
    }

    #[tokio::test]
    async fn an_object_is_opened_only_through_an_open_sdk_and_an_exported_open() {
        let backend = opened().await;
        assert_refused(
            &backend.run(&object_open("nowhere", "open_view")).await,
            "NOT_OPEN",
        );
        let refused = backend.run(&object_open("sdk", "get_widget")).await;
        assert_refused(&refused, "UNSUPPORTED");
        assert!(
            refused
                .refusal()
                .expect("a refusal")
                .message
                .contains("opens no object"),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn an_object_call_of_an_sdk_is_the_live_view_count_and_nothing_else() {
        let backend = opened().await;
        assert_eq!(
            backend.run(&object_call("sdk", "live_views")).await,
            Outcome::Static { value: json!(0) }
        );
        assert_refused(
            &backend.run(&object_call("sdk", "nope")).await,
            "UNSUPPORTED",
        );
    }

    #[tokio::test]
    async fn a_held_value_that_is_no_object_is_refused_as_one_and_survives_a_collection() {
        let backend = backend();
        let refusal = local("OPEN", "refused at open");
        locked(&backend.held).insert("x".to_owned(), Held::Refused(Box::new(refusal)));
        assert_refused(
            &backend.run(&object_call("x", "name")).await,
            "NOT_AN_OBJECT",
        );
        assert_eq!(backend.run(&Op::ObjectCollect).await, Outcome::Unit);
        assert!(locked(&backend.held).contains_key("x"));
        let release = Op::ObjectRelease { of: "x".to_owned() };
        assert_eq!(backend.run(&release).await, Outcome::Unit);
        assert!(!locked(&backend.held).contains_key("x"));
        assert_eq!(backend.run(&release).await, Outcome::Unit);
    }

    #[tokio::test]
    async fn an_op_that_is_no_object_op_is_refused_by_the_object_runner() {
        let refused = backend().object_op(&Op::HostAnonymous).await;
        assert_refused(&refused, "UNSUPPORTED");
        assert!(
            refused
                .refusal()
                .expect("a refusal")
                .message
                .contains("no object op")
        );
    }

    #[test]
    fn a_scalar_answer_is_the_value_its_wrapper_carries() {
        use api_bones_sdk::__private::encode_wrapped;
        let text = as_text(&encode_wrapped(&"w".to_owned())).expect("a text");
        assert_eq!(text, json!("w"));
        assert_eq!(
            as_flag(&encode_wrapped(&true)).expect("a flag"),
            json!(true)
        );
        assert_eq!(
            as_count(&encode_wrapped(&3_u32)).expect("a count"),
            json!(3)
        );
        assert!(as_text(&[0xff]).is_err());
        assert!(as_flag(&[0xff]).is_err());
        assert!(as_count(&[0xff]).is_err());
    }

    #[test]
    fn a_scalar_is_a_static_value_a_refusal_of_the_export_or_an_undecodable_answer() {
        use api_bones_sdk::__private::encode_wrapped;
        let backend = backend();
        assert_eq!(
            backend.scalar("s", Ok(encode_wrapped(&true)), as_flag),
            Outcome::Static { value: json!(true) }
        );
        let undecodable = backend.scalar("s", Ok(vec![0xff]), as_flag);
        assert_eq!(
            undecodable.refusal().expect("a refusal").connect,
            "invalid_argument"
        );
        let failed = backend.scalar("s", Err(FfiError::Call { bytes: vec![0xff] }), as_flag);
        assert_refused(&failed, "UNDECODABLE");
        assert_eq!(locked(&backend.refusals).get("s"), Some(&vec![0xff]));
    }

    #[test]
    fn an_object_an_export_answers_is_held_and_a_failed_export_is_refused() {
        let backend = backend();
        let failed = backend.kept::<()>("k", Err(FfiError::Call { bytes: vec![0xff] }), |_| {
            Held::Refused(Box::new(local("X", "x")))
        });
        assert_refused(&failed, "UNDECODABLE");
        assert!(locked(&backend.refusals).contains_key("k"));
        let kept = backend.kept("k", Ok(Arc::new(())), |_| {
            Held::Refused(Box::new(local("X", "x")))
        });
        assert_eq!(kept, Outcome::Opened);
        assert!(locked(&backend.held).contains_key("k"));
    }

    #[test]
    fn the_surface_has_a_call_for_every_object_export_but_the_browser_host_ones() {
        for export in [
            "api_bones__WidgetView__reload",
            "api_bones__WidgetView__name",
            "api_bones__WidgetView__label",
            "api_bones__WidgetView__kind_is",
            "api_bones__Label__text",
            "api_bones__WidgetsClient__open_view",
            "api_bones__WidgetsClient__same_widget",
            "api_bones__WidgetsClient__live_views",
            "api_bones__WidgetView__watch",
            "api_bones__WidgetView__close_watches",
            "api_bones__WidgetsClient__watch_view",
        ] {
            assert!(EXPORTS.contains(&export), "`{export}` has no call");
            assert!(!UNCALLED.contains(&export), "`{export}` is also uncalled");
        }
        for export in [
            "api_bones__WidgetsClient__recalled_widget_name",
            "api_bones__WidgetsClient__remember_draft",
            "api_bones__WidgetsClient__draft",
        ] {
            assert!(UNCALLED.contains(&export), "`{export}` is called");
        }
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
        assert_eq!(
            FfiBackend::sync(SyncFn::Doubled, &json!({"value": 21})),
            Outcome::Static { value: json!(42) }
        );
        let refused = FfiBackend::sync(SyncFn::Doubled, &json!({"value": 3_000_000_000_u32}));
        assert!(matches!(refused, Outcome::Refused { .. }), "{refused:?}");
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

    fn remember(sdk: &str) -> Op {
        Op::HostRemember {
            id: "r".to_owned(),
            sdk: sdk.to_owned(),
            widget: "w1".to_owned(),
        }
    }

    #[tokio::test]
    async fn a_remembered_widget_on_an_sdk_never_opened_is_refused() {
        let backend = FfiBackend::new("http://127.0.0.1:1", "http://127.0.0.1:2");
        let refused = backend.run(&remember("nowhere")).await;
        assert_eq!(refused.refusal().expect("a refusal").code, "NOT_OPEN");
    }

    #[tokio::test]
    async fn a_remembered_widget_on_a_host_with_no_store_is_refused_and_can_be_rendered() {
        let backend = FfiBackend::new("http://127.0.0.1:1", "http://127.0.0.1:2");
        let open = Op::Open {
            id: "sdk".to_owned(),
            base: Base::Server,
            default_page_size: None,
        };
        assert_eq!(backend.run(&open).await, Outcome::Opened);
        assert_eq!(backend.run(&Op::HostBare).await, Outcome::Unit);
        let refused = backend.run(&remember("sdk")).await;
        let refusal = refused.refusal().expect("a refusal");
        assert_eq!(refusal.code, "HOST_CAPABILITY_UNAVAILABLE");
        assert_eq!(refusal.connect, "failed_precondition");
        assert!(refusal.message.contains("storage"), "{}", refusal.message);
        let render = Op::CatalogRender {
            id: "text".to_owned(),
            of: "r".to_owned(),
            locale: "en".to_owned(),
            time_zone: None,
        };
        assert!(matches!(backend.run(&render).await, Outcome::Value { .. }));
    }
}

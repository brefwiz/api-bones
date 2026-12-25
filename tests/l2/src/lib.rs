// SPDX-License-Identifier: MIT
//! The api-bones test service's Rust Layer 2.
//!
//! Every method goes through the SDK call helper, so the call budget, the
//! trace context and the identity checks are decided once in the helper and
//! never here. This crate only builds the generated Layer 1 request, makes the
//! one RPC with the [`Attempt`] it is handed, and hands the answer back as the
//! generated message the SDK macros export it as. The messages the exports take
//! and return are declared in the protos under `proto/`, and the macros read
//! them by their full path.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use api_bones::connect::Idempotency;
use api_bones_batch::{Credential, CredentialAsk, CredentialFuture, CredentialSource, Identity};
use api_bones_page::{CanonicalPagedRequest, PageInfo, PageOptions, PagedRequest, PagedResponse};
use api_bones_rt::{BoxFuture, MaybeSend};
use api_bones_sdk::call::{Attempt, CallEnv, ListResponse, PageSend, StoreScope, not_modified};
use api_bones_sdk::{
    Attributes, Batch, CallCtx, Error, Handle, HostUnavailable, ListCall, SpanKind, Stream, Tracer,
};
use api_bones_sdk_macros::{client, error, l2};
use api_bones_transport::HttpTransport;
use connectrpc::client::ClientConfig;
use connectrpc::{ConnectError, ErrorCode};
use futures_util::future::{AbortHandle, Abortable};
use futures_util::{StreamExt as _, stream};

/// The service's own error catalogs as `(emitter, locale, json)` rows, from
/// `catalogs/errors`; wasm32 builds carry the `en` row only.
pub const ERROR_CATALOGS: &[(&str, &str, &str)] =
    include!(concat!(env!("OUT_DIR"), "/error_catalog_table.rs"));

l2! { error_catalogs = ERROR_CATALOGS }

// The readers of the arguments of the contract's error enums.
include!(concat!(env!("OUT_DIR"), "/error_readers.rs"));

/// The transport of the target: the host's `fetch` in the browser.
#[cfg(target_arch = "wasm32")]
fn transport(config: &ClientConfig) -> HttpTransport {
    api_bones_sdk::shared_transport(config.base_uri()).unwrap_or_else(|_| HttpTransport::fetch())
}

/// The transport of the target: the connections the SDK core shares to the base
/// URI's origin. The URI was checked when the client was opened; a refusal here
/// falls back to TLS, so a refused URI never travels in the clear.
#[cfg(not(target_arch = "wasm32"))]
fn transport(config: &ClientConfig) -> HttpTransport {
    api_bones_sdk::shared_transport(config.base_uri())
        .unwrap_or_else(|_| HttpTransport::tls(api_bones::connect::client_tls_config()))
}

// The uniffi scaffolding of this crate's exports, generated once.
#[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
uniffi::setup_scaffolding!("api_bones_test_service_l2");

/// Layer 1: generated at build time from the contract protos.
#[expect(
    clippy::elidable_lifetime_names,
    clippy::missing_fields_in_debug,
    clippy::pub_underscore_fields,
    reason = "connectrpc and buffa generate this module; a fix here dies at the next codegen run"
)]
mod generated {
    connectrpc::include_generated!();
}

use generated::contract::v1::widget_result::Outcome;
use generated::contract::v1::{
    BatchGetWidgetsRequest, EventsServiceClient as EventsRpc, GetWidgetRequest,
    ListNoSideEffectsRequest, ListNoSideEffectsResponse, ListWidgetPartsRequest,
    ListWidgetPartsResponse, NumbersServiceClient as NumbersRpc, OpenSessionRequest,
    SessionServiceClient as SessionRpc, UpdateWidgetPartsRequest, WatchRequest, WatchResponse,
    WhoAmIRequest, WidgetsServiceClient as WidgetsRpc,
};

/// One tick of the `Events` stream.
pub type Tick = generated::contract::v1::Tick;

/// One number of the `Numbers` list.
pub type Number = generated::contract::sdk::v1::Number;

/// The eight-field request of `NumbersClient::echo_fields`.
pub type EightFields = generated::contract::sdk::v1::EightFields;

/// The options message of `NumbersClient`: what a lane hands its client.
pub type NumbersOptions = generated::contract::sdk::v1::NumbersOptions;

/// One widget of the `Widgets` service.
pub type Widget = generated::contract::v1::Widget;

/// One part of a widget.
pub type WidgetPart = generated::contract::sdk::v1::WidgetPart;

pub const NUMBERS: &str = "contract.v1.NumbersService";
pub const WIDGETS: &str = "contract.v1.WidgetsService";
pub const EVENTS: &str = "contract.v1.EventsService";
pub const SESSION: &str = "contract.v1.SessionService";

/// The contract's compiled descriptor set. The SDK reads each method's
/// declared idempotency from it, so the calls that share one in-flight read
/// are the ones the contract declares `NO_SIDE_EFFECTS`.
pub const DESCRIPTOR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/l2.fds"));

/// The refusals of the test service its catalogs word.
#[error(emitter = "api-bones-test-service")]
#[derive(Debug)]
pub enum WidgetError {
    /// Another caller holds the widget.
    #[error(code = "WIDGET_LOCKED", platform = "CONFLICT")]
    Locked { holder: String },
    /// The widget is not released yet.
    #[error(code = "WIDGET_EMBARGOED", platform = "PRECONDITION_FAILED")]
    Embargoed { until: SystemTime },
}

/// The Layer 2 surface the test service's clients store under. It names the
/// storage partition, not the `sdk_surfaces` an export belongs to.
const SURFACE: &str = "sdk-call";

/// The server's client configuration and the env a client's calls run in.
#[derive(Clone)]
struct Conn {
    config: ClientConfig,
    env: CallEnv,
    /// The views alive from this connection and its clones: counted when one
    /// is made and when it is dropped.
    live_views: Arc<AtomicU32>,
}

impl Conn {
    fn at(base_url: &str, env: CallEnv) -> Result<Self, Error> {
        let (config, env) = env.at(base_url)?;
        Ok(Self {
            config,
            env: env.with_surface(SURFACE),
            live_views: Arc::new(AtomicU32::new(0)),
        })
    }

    /// One `GetWidget` call for the widget `id`, under this connection's env.
    /// Identical reads in flight at once share one request.
    async fn widget(&self, id: String) -> Result<Widget, Error> {
        let config = self.config.clone();
        let request = GetWidgetRequest {
            id: id.clone(),
            ..Default::default()
        };
        self.env
            .call(WIDGETS, "GetWidget")
            .unary_shared(
                Idempotency::NoSideEffects,
                DESCRIPTOR,
                &request,
                move |attempt| get_widget_send(config.clone(), id.clone(), attempt),
            )
            .await
    }

    /// One `WhoAmI` call: the session the server reads from the request.
    /// Identical reads in flight at once share one request.
    async fn who_am_i(&self) -> Result<String, Error> {
        let config = self.config.clone();
        self.env
            .call(SESSION, "WhoAmI")
            .unary_shared(
                Idempotency::NoSideEffects,
                DESCRIPTOR,
                &WhoAmIRequest::default(),
                move |attempt| who_am_i_send(config.clone(), attempt),
            )
            .await
    }

    /// The key a remembered widget's name is kept under.
    fn widget_key(id: &str) -> String {
        format!("widget/{id}")
    }
}

/// Every client of the test service, opened from one caller's env.
#[derive(Clone)]
pub struct ApiBonesSdk {
    /// The `Numbers` service.
    pub numbers_client: NumbersClient,
    /// The `Widgets` service.
    pub widgets_client: WidgetsClient,
    /// The `Events` service.
    pub events_client: EventsClient,
    /// The `Session` service.
    pub session_client: SessionClient,
}

impl ApiBonesSdk {
    /// Opens every client of the service as `env` says, all against the server
    /// at `base_url`. A native process has no page whose origin could stand in,
    /// so a missing `base_url` is refused.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is missing or is not a URI.
    pub fn open(env: &CallEnv, base_url: Option<&str>) -> Result<Self, Error> {
        Ok(Self {
            numbers_client: NumbersClient::open(env, base_url)?,
            widgets_client: WidgetsClient::open(env, base_url)?,
            events_client: EventsClient::open(env, base_url)?,
            session_client: SessionClient::open(env, base_url)?,
        })
    }
}

/// Gives a client its `open`: that client alone, opened as [`ApiBonesSdk::open`]
/// opens it.
macro_rules! open_alone {
    ($name:ident) => {
        impl $name {
            /// This client alone, opened from `env` at `base_url`.
            ///
            /// # Errors
            /// `invalid_argument` when `base_url` is missing or is not a URI.
            pub fn open(env: &CallEnv, base_url: Option<&str>) -> Result<Self, Error> {
                let base_url = base_url
                    .ok_or_else(|| Error::invalid_argument("no page origin; pass baseUrl"))?;
                Self::new(base_url, env.clone())
            }
        }
    };
}

/// The wasm constructor of a client: the host says how to authenticate and
/// where to report spans.
macro_rules! from_host {
    ($name:ident) => {
        #[cfg(all(feature = "wasm", target_arch = "wasm32"))]
        impl $name {
            /// # Errors
            /// `invalid_argument` when `base_url` is not a URI.
            pub fn from_host(
                base_url: String,
                host: api_bones_sdk::__private::wasm_bindgen::JsValue,
            ) -> Result<Self, Error> {
                Self::new(&base_url, CallEnv::from_host(host))
            }
        }
    };
}

/// The native constructor of a client: the host says how to authenticate and
/// where to report spans.
macro_rules! from_ffi_host {
    ($name:ident) => {
        #[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
        impl $name {
            /// # Errors
            /// `invalid_argument` when `base_url` is not a URI.
            pub fn from_ffi_host(
                base_url: String,
                host: std::sync::Arc<dyn api_bones_sdk_ffi::FfiHost>,
            ) -> Result<Self, Error> {
                Self::new(&base_url, api_bones_sdk_ffi::call_env(host))
            }
        }
    };
}

/// A page request that walks a list: a request message whose cursor and page
/// size the walk sets.
macro_rules! page_request {
    ($name:ident, $request:ty, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Default)]
        pub struct $name(pub $request);

        impl PagedRequest for $name {
            fn set_page(&mut self, cursor: &str, page_size: Option<u32>) {
                let mut page = self.0.page.take().unwrap_or_default();
                cursor.clone_into(&mut page.cursor);
                page.page_size = page_size.unwrap_or_default();
                self.0.page = page.into();
            }
        }

        impl CanonicalPagedRequest for $name {
            fn encode(&self) -> Vec<u8> {
                buffa::Message::encode_to_vec(&self.0)
            }
        }
    };
}

/// A stream that fails with `error` on its first `next()`: what a stream that
/// could not open hands its caller, so the failure arrives through the handle.
fn refused<T: MaybeSend + 'static>(error: Error) -> Stream<T> {
    let Ok(span) = Tracer::default().start(
        &format!("{EVENTS}/Watch"),
        SpanKind::Internal,
        &CallCtx::default(),
        Attributes::new(),
    ) else {
        return Handle::refused(error);
    };
    Handle::new(Box::pin(stream::once(std::future::ready(Err(error)))), span)
}

page_request!(
    NumbersPageRequest,
    ListNoSideEffectsRequest,
    "The page request the list call walks."
);

/// The page the list call delivers: the numbers of a `ListNoSideEffectsResponse`.
pub struct NumbersPage(ListNoSideEffectsResponse);

impl PagedResponse for NumbersPage {
    type Item = Number;

    fn encoded_len(item: &Number) -> usize {
        buffa::types::uint32_encoded_len(item.value)
    }

    fn split(self) -> (Vec<Number>, PageInfo) {
        let page = self.0.page.into_option().unwrap_or_default();
        let items = self
            .0
            .items
            .into_iter()
            .map(|value| Number {
                value,
                ..Default::default()
            })
            .collect();
        // The test service never opts in to a collection total.
        let info = PageInfo {
            next_cursor: page.next_cursor,
            revision: page.revision,
            total: None,
        };
        (items, info)
    }
}

page_request!(
    WidgetPartsPageRequest,
    ListWidgetPartsRequest,
    "The page request of the parts of one widget."
);

/// The page the parts list delivers.
pub struct WidgetPartsPage(ListWidgetPartsResponse);

impl PagedResponse for WidgetPartsPage {
    type Item = WidgetPart;

    fn encoded_len(item: &WidgetPart) -> usize {
        buffa::types::string_encoded_len(&item.name)
    }

    fn split(self) -> (Vec<WidgetPart>, PageInfo) {
        let page = self.0.page.into_option().unwrap_or_default();
        let items = self
            .0
            .items
            .into_iter()
            .map(|name| WidgetPart {
                name,
                ..Default::default()
            })
            .collect();
        let info = PageInfo {
            next_cursor: page.next_cursor,
            revision: page.revision,
            total: None,
        };
        (items, info)
    }
}

/// The send of the `ListWidgetParts` list: one page per attempt, over
/// `config`.
pub fn widget_parts_send(
    config: ClientConfig,
) -> PageSend<WidgetPartsPageRequest, WidgetPartsPage> {
    Arc::new(
        move |(request, attempt): (WidgetPartsPageRequest, Attempt)|
              -> BoxFuture<'static, Result<ListResponse<WidgetPartsPage>, ConnectError>> {
            let config = config.clone();
            Box::pin(async move {
                let rpc = WidgetsRpc::new(attempt.transport(transport(&config)), config);
                let response = rpc
                    .list_widget_parts_with_options(request.0, attempt.options()?)
                    .await?;
                let confirmed = not_modified(response.headers());
                Ok(ListResponse {
                    body: WidgetPartsPage(response.into_owned()),
                    not_modified: confirmed,
                })
            })
        },
    )
}

/// The send of the `Numbers` list: one page per attempt, over `config`. The
/// answer carries whether the server confirmed the revision the attempt asked
/// about.
pub fn list_send(config: ClientConfig) -> PageSend<NumbersPageRequest, NumbersPage> {
    Arc::new(
        move |(request, attempt): (NumbersPageRequest, Attempt)|
              -> BoxFuture<'static, Result<ListResponse<NumbersPage>, ConnectError>> {
            let config = config.clone();
            Box::pin(async move {
                let rpc = NumbersRpc::new(attempt.transport(transport(&config)), config);
                let response = rpc
                    .list_no_side_effects_with_options(request.0, attempt.options()?)
                    .await?;
                let confirmed = not_modified(response.headers());
                Ok(ListResponse {
                    body: NumbersPage(response.into_owned()),
                    not_modified: confirmed,
                })
            })
        },
    )
}

/// The `Numbers` service.
#[derive(Clone)]
pub struct NumbersClient {
    conn: Conn,
    default_page_size: Option<u32>,
}

impl NumbersClient {
    /// A client of the server at `base_url`, calling as `env` says.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    pub fn new(base_url: &str, env: CallEnv) -> Result<Self, Error> {
        Ok(Self {
            conn: Conn::at(base_url, env)?,
            default_page_size: None,
        })
    }

    /// The same client asking for pages of `size` when a call names none;
    /// `None` leaves the page size to the server.
    #[must_use]
    pub fn with_default_page_size(mut self, size: Option<u32>) -> Self {
        self.default_page_size = size;
        self
    }
}

open_alone!(NumbersClient);

#[client(surface = "sdk-call", proto = generated::contract::sdk::v1)]
impl NumbersClient {
    /// The wasm constructor: the host says how to authenticate and where to
    /// report spans, and the options message may set the page size a list asks
    /// for by default.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    #[cfg(all(feature = "wasm", target_arch = "wasm32"))]
    pub fn from_host(
        base_url: String,
        host: api_bones_sdk::__private::wasm_bindgen::JsValue,
        options: generated::contract::sdk::v1::NumbersOptions,
    ) -> Result<Self, Error> {
        let client = Self::new(&base_url, CallEnv::from_host(host))?;
        Ok(Self {
            default_page_size: options.default_page_size,
            ..client
        })
    }

    /// The native constructor: the host says how to authenticate and where to
    /// report spans, and the options message may set the page size a list asks
    /// for by default.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    #[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
    pub fn from_ffi_host(
        base_url: String,
        host: std::sync::Arc<dyn api_bones_sdk_ffi::FfiHost>,
        options: generated::contract::sdk::v1::NumbersOptions,
    ) -> Result<Self, Error> {
        let client = Self::new(&base_url, api_bones_sdk_ffi::call_env(host))?;
        Ok(Self {
            default_page_size: options.default_page_size,
            ..client
        })
    }

    /// The numbers, one page per `next()`.
    #[export(args = generated::contract::sdk::v1::ListNumbersArgs)]
    pub fn list(&self, page_size: Option<u32>) -> ListCall<generated::contract::sdk::v1::Number> {
        let send = list_send(self.conn.config.clone());
        let options = PageOptions {
            page_size: page_size.or(self.default_page_size),
            ..PageOptions::default()
        };
        self.conn.env.call(NUMBERS, "ListNoSideEffects").list(
            Idempotency::NoSideEffects,
            NumbersPageRequest(ListNoSideEffectsRequest::default()),
            send,
            options,
        )
    }

    /// The largest page size the test service's clients ask for. A constant
    /// export: the TypeScript package reads it through a function that takes
    /// nothing.
    #[export(sync)]
    pub const MAX_PAGE_SIZE: u32 = 1000;

    /// `value` held within `low..=high`; `low` wins when the bounds cross. A
    /// static export: it needs no client, so it runs without a server.
    #[export(sync)]
    #[must_use]
    pub fn clamp(value: u32, low: u32, high: u32) -> u32 {
        value.min(high).max(low)
    }

    /// The page size a test seeds. Built into the test-only entry alone.
    #[cfg(feature = "test-seed")]
    #[export(sync, test_only)]
    #[must_use]
    pub fn seeded_page_size() -> u32 {
        7
    }

    /// The request, answered as it came. The export takes its arguments
    /// message whole, so the eight fields arrive as one value.
    #[export(sync, args = generated::contract::sdk::v1::EightFields)]
    #[must_use]
    pub fn echo_fields(
        request: generated::contract::sdk::v1::EightFields,
    ) -> generated::contract::sdk::v1::EightFields {
        request
    }
}

/// The attempt of the `GetWidget` call: one widget by `id`.
pub async fn get_widget_send(
    config: ClientConfig,
    id: String,
    attempt: Attempt,
) -> Result<Widget, ConnectError> {
    let request = GetWidgetRequest {
        id,
        ..Default::default()
    };
    let rpc = WidgetsRpc::new(attempt.transport(transport(&config)), config);
    let response = rpc
        .get_widget_with_options(request, attempt.options()?)
        .await?;
    Ok(response
        .into_owned()
        .widget
        .into_option()
        .unwrap_or_default())
}

/// The attempt of the `BatchGetWidgets` call: the per-id results of `ids`, in
/// request order.
pub async fn batch_get_widgets_send(
    config: ClientConfig,
    ids: Vec<String>,
    attempt: Attempt,
) -> Result<Vec<Result<Widget, ConnectError>>, ConnectError> {
    let request = BatchGetWidgetsRequest {
        ids,
        ..Default::default()
    };
    let rpc = WidgetsRpc::new(attempt.transport(transport(&config)), config);
    let response = rpc
        .batch_get_widgets_with_options(request, attempt.options()?)
        .await?
        .into_owned();
    Ok(response
        .results
        .into_iter()
        .map(|result| match result.outcome {
            Some(Outcome::Item(item)) => Ok(item.widget.into_option().unwrap_or_default()),
            Some(Outcome::Error(error)) => Err(ConnectError::new(
                error.code.parse().unwrap_or(ErrorCode::Unknown),
                error.message,
            )),
            None => Err(ConnectError::internal("a result carried no outcome")),
        })
        .collect())
}

/// The widget claims the caller's own program keeps.
#[client(host, proto = generated::contract::sdk::v1)]
pub trait WidgetClaims {
    /// Claims widget `widget_id` at `at_unix`; whether the claim was taken.
    #[export(sync)]
    fn claim(&self, widget_id: &str, at_unix: i64) -> bool;

    /// Releases the claim of widget `widget_id`; whether it was released.
    #[export(sync)]
    fn unclaim(&self, widget_id: &str) -> Result<bool, HostUnavailable>;
}

/// The widget labels the caller's own program keeps. An export may retain it.
#[client(host, proto = generated::contract::sdk::v1)]
pub trait WidgetLabels: api_bones_sdk::MaybeSend + api_bones_sdk::MaybeSync {
    /// The label of widget `widget_id`.
    #[export(sync)]
    fn label(&self, widget_id: &str) -> api_bones_sdk::HostBytes<'_>;

    /// The card of widget `widget_id`.
    #[export(sync)]
    fn card(
        &self,
        widget_id: &str,
    ) -> api_bones_sdk::HostMessage<'_, generated::contract::v1::Widget>;
}

/// The time every widget claim is made at, in milliseconds since the epoch.
const CLAIMED_AT_UNIX: i64 = 1_900_000_000_123;

/// The `Widgets` service.
#[derive(Clone)]
pub struct WidgetsClient(Conn);

impl WidgetsClient {
    /// A client of the server at `base_url`, calling as `env` says.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    pub fn new(base_url: &str, env: CallEnv) -> Result<Self, Error> {
        Conn::at(base_url, env).map(Self)
    }
}

open_alone!(WidgetsClient);

from_host!(WidgetsClient);
from_ffi_host!(WidgetsClient);

#[client(surface = "sdk-call", proto = generated::contract::sdk::v1)]
impl WidgetsClient {
    /// One widget by id.
    #[export]
    pub async fn get_widget(&self, id: String) -> Result<generated::contract::v1::Widget, Error> {
        self.0.widget(id).await
    }

    /// One widget by id, whose name the durable store then keeps. The store is
    /// asked for first, so a host that supplies none is refused before
    /// anything is sent.
    #[export(surface = "sdk-host-capability")]
    pub async fn remember_widget(
        &self,
        id: String,
    ) -> Result<generated::contract::v1::Widget, Error> {
        let store = self.0.env.store(StoreScope::Durable)?;
        let widget = self.0.widget(id.clone()).await?;
        store.put(&Conn::widget_key(&id), &widget.name)?;
        Ok(widget)
    }

    /// The name the durable store keeps for widget `id`, or `""` when it keeps
    /// none. Nothing is sent.
    #[export(sync, surface = "sdk-browser-host")]
    pub fn recalled_widget_name(&self, id: String) -> Result<String, Error> {
        let store = self.0.env.store(StoreScope::Durable)?;
        Ok(store.get(&Conn::widget_key(&id))?.unwrap_or_default())
    }

    /// Keeps `text` in the tab store as the draft.
    #[export(sync, surface = "sdk-browser-host")]
    pub fn remember_draft(&self, text: String) -> Result<(), Error> {
        self.0.env.store(StoreScope::Tab)?.put(DRAFT_KEY, &text)
    }

    /// The draft the tab store keeps, or `""` when it keeps none.
    #[export(sync, surface = "sdk-browser-host")]
    pub fn draft(&self) -> Result<String, Error> {
        let store = self.0.env.store(StoreScope::Tab)?;
        Ok(store.get(DRAFT_KEY)?.unwrap_or_default())
    }

    /// Takes the host's page to `href`, as an export that sends the caller
    /// away to sign in does. Nothing is sent.
    #[export(sync, surface = "sdk-host-navigation", ffi = false)]
    pub fn move_page_to(&self, href: String) -> Result<(), Error> {
        self.0.env.navigate(&href)
    }

    /// Whether `claims` takes the claim of widget `widget_id`. Nothing is
    /// sent.
    #[export(sync, surface = "sdk-host-interface")]
    pub fn claim_widget(
        &self,
        claims: &dyn WidgetClaims,
        widget_id: String,
    ) -> Result<bool, Error> {
        Ok(claims.claim(&widget_id, CLAIMED_AT_UNIX))
    }

    /// Whether `claims` releases the claim of widget `widget_id`; claims that
    /// cannot answer refuse it. Nothing is sent.
    #[export(sync, surface = "sdk-host-interface")]
    pub fn unclaim_widget(
        &self,
        claims: &dyn WidgetClaims,
        widget_id: String,
    ) -> Result<bool, Error> {
        Ok(claims.unclaim(&widget_id)?)
    }

    /// A watch over the labels `labels` keeps. Nothing is asked until it is
    /// read, and nothing is sent.
    #[export(sync, surface = "sdk-host-interface")]
    #[must_use]
    pub fn watch_labels(&self, labels: Arc<dyn WidgetLabels>) -> LabelWatch {
        LabelWatch { labels }
    }

    /// The view of one widget: the widget as the server answered once, kept by
    /// the view and read without another call.
    #[export(surface = "sdk-object")]
    pub async fn open_view(&self, id: String) -> Result<WidgetView, Error> {
        let widget = self.0.widget(id).await?;
        Ok(WidgetView::new(self.0.clone(), widget))
    }

    /// Whether two views show the same widget.
    #[export(sync, surface = "sdk-object")]
    #[must_use]
    pub fn same_widget(&self, a: &WidgetView, b: &WidgetView) -> bool {
        a.widget.id == b.widget.id
    }

    /// `ticks` ticks through this client, one per `next()`, until `view` closes
    /// its watches. The generated binding keeps `view` alive while the stream
    /// lives.
    #[export(surface = "sdk-object-hold", args = generated::contract::sdk::v1::WatchArgs)]
    pub async fn watch_view(
        &self,
        view: &WidgetView,
        ticks: u32,
    ) -> Stream<generated::contract::v1::Tick> {
        watch_feed(&self.0, Arc::clone(&view.feed), ticks).await
    }

    /// How many views are alive from this client.
    #[export(sync, surface = "sdk-object")]
    #[must_use]
    pub fn live_views(&self) -> u32 {
        self.0.live_views.load(Ordering::SeqCst)
    }

    /// The parts of one widget, one page per `next()`.
    #[export]
    pub fn list_widget_parts(
        &self,
        widget_id: String,
        page_size: Option<u32>,
    ) -> ListCall<generated::contract::sdk::v1::WidgetPart> {
        let send = widget_parts_send(self.0.config.clone());
        let options = PageOptions {
            page_size,
            ..PageOptions::default()
        };
        let request = ListWidgetPartsRequest {
            widget_id,
            ..Default::default()
        };
        self.0.env.call(WIDGETS, "ListWidgetParts").list(
            Idempotency::NoSideEffects,
            WidgetPartsPageRequest(request),
            send,
            options,
        )
    }

    /// Several widgets by id, delivered as one chunk of per-id results in
    /// request order.
    #[export]
    pub fn batch_get_widgets(&self, ids: Vec<String>) -> Batch<generated::contract::v1::Widget> {
        let config = self.0.config.clone();
        self.0
            .env
            .call(WIDGETS, "BatchGetWidgets")
            .batch(Idempotency::NoSideEffects, move |attempt| {
                batch_get_widgets_send(config.clone(), ids.clone(), attempt)
            })
    }
}

impl WidgetsClient {
    /// A write that changes the parts of widget `id`: an `UNSPECIFIED`
    /// idempotency call, which no read ever shares. Not exported: it exists
    /// so a caller can show a write is never folded into a read in flight.
    ///
    /// # Errors
    /// The server's refusal, or the call helper's.
    pub async fn write_widget(&self, id: String) -> Result<(), Error> {
        let config = self.0.config.clone();
        self.0
            .env
            .call(WIDGETS, "UpdateWidgetParts")
            .unary(Idempotency::Unspecified, move |attempt| {
                update_widget_parts_send(config.clone(), id.clone(), attempt)
            })
            .await
    }
}

/// The attempt of the `UpdateWidgetParts` call: the parts of widget `id`
/// replaced by none.
async fn update_widget_parts_send(
    config: ClientConfig,
    id: String,
    attempt: Attempt,
) -> Result<(), ConnectError> {
    let request = UpdateWidgetPartsRequest {
        widget_id: id,
        ..Default::default()
    };
    let rpc = WidgetsRpc::new(attempt.transport(transport(&config)), config);
    rpc.update_widget_parts_with_options(request, attempt.options()?)
        .await
        .map(drop)
}

/// The key of the draft in the tab store.
const DRAFT_KEY: &str = "draft";

/// One widget as a client's call answered it. The view keeps the call
/// environment of the client that opened it, so its own calls run under the
/// same budget, trace and identity checks. It counts as live until it is
/// dropped.
#[client(object)]
pub struct WidgetView {
    conn: Conn,
    widget: Widget,
    feed: Arc<Feed>,
}

/// The close of a view's watches, shared by the view and its streams. A stream
/// holds the feed and never the view.
#[derive(Default)]
struct Feed(Mutex<Watches>);

#[derive(Default)]
struct Watches {
    closed: bool,
    open: Vec<AbortHandle>,
}

impl Feed {
    /// A future that ends once the feed has closed, at once when it already
    /// has.
    fn closed(&self) -> impl Future<Output = ()> + use<> {
        let (cut, registration) = AbortHandle::new_pair();
        let mut watches = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if watches.closed {
            cut.abort();
        } else {
            watches.open.push(cut);
        }
        let waiting = Abortable::new(std::future::pending::<()>(), registration);
        async move {
            let _aborted = waiting.await;
        }
    }

    fn close(&self) {
        let mut watches = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        watches.closed = true;
        watches.open.drain(..).for_each(|cut| cut.abort());
    }
}

/// `ticks` ticks over `conn`, one per `next()`, until `feed` closes. The stream
/// holds no view: what keeps a watched view alive is the hold the generated
/// binding takes of the object.
async fn watch_feed(conn: &Conn, feed: Arc<Feed>, ticks: u32) -> Stream<Tick> {
    let config = conn.config.clone();
    let opened = conn
        .env
        .call(EVENTS, "Watch")
        .stream(Idempotency::NoSideEffects, move |attempt| {
            let upstream = watch_open(config.clone(), ticks, attempt);
            let closed = feed.closed();
            async move { Ok::<_, ConnectError>(upstream.await?.take_until(closed)) }
        })
        .await;
    opened.unwrap_or_else(refused)
}

impl WidgetView {
    fn new(conn: Conn, widget: Widget) -> Self {
        conn.live_views.fetch_add(1, Ordering::SeqCst);
        Self {
            conn,
            widget,
            feed: Arc::default(),
        }
    }
}

impl Drop for WidgetView {
    fn drop(&mut self) {
        self.conn.live_views.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The caption of a view.
#[client(object)]
pub struct Label {
    text: String,
}

/// Labels retained by the object that reads them.
#[client(object)]
pub struct LabelWatch {
    labels: Arc<dyn WidgetLabels>,
}

#[client(object, surface = "sdk-host-interface", proto = generated::contract::sdk::v1)]
impl LabelWatch {
    /// The label of widget `widget_id`, asked of the retained labels each
    /// time; labels that cannot answer refuse it. Nothing is sent.
    #[export(local)]
    pub async fn read(&self, widget_id: String) -> Result<Vec<u8>, Error> {
        Ok(self.labels.label(&widget_id).await?)
    }

    /// As [`LabelWatch::read`], giving up after `millis` milliseconds: the ask
    /// is dropped and the read refused `DEADLINE_EXCEEDED`.
    #[export(local)]
    pub async fn read_within(&self, widget_id: String, millis: u32) -> Result<Vec<u8>, Error> {
        let bound = std::time::Duration::from_millis(millis.into());
        let answered = api_bones_rt::timeout(bound, self.labels.label(&widget_id))
            .await
            .map_err(|_| {
                ConnectError::new(
                    ErrorCode::DeadlineExceeded,
                    "the labels did not answer in time",
                )
            })?;
        Ok(answered?)
    }

    /// The card of widget `widget_id`, asked of the retained labels each
    /// time; labels that cannot answer refuse it. Nothing is sent.
    #[export(local)]
    pub async fn read_card(
        &self,
        widget_id: String,
    ) -> Result<generated::contract::v1::Widget, Error> {
        Ok(self.labels.card(&widget_id).await?)
    }
}

#[client(object, surface = "sdk-object", proto = generated::contract::sdk::v1)]
impl WidgetView {
    /// The widget's name.
    #[export(sync)]
    #[must_use]
    pub fn name(&self) -> String {
        self.widget.name.clone()
    }

    /// The caption of the widget: its name and kind.
    #[export(sync)]
    #[must_use]
    pub fn label(&self) -> Label {
        Label {
            text: format!("{} ({})", self.widget.name, self.widget.kind),
        }
    }

    /// Whether the widget is of `kind`.
    #[export(sync)]
    #[must_use]
    pub fn kind_is(&self, kind: String) -> bool {
        self.widget.kind == kind
    }

    /// The widget asked for again, as a new view.
    #[export]
    pub async fn reload(&self) -> Result<WidgetView, Error> {
        let widget = self.conn.widget(self.widget.id.clone()).await?;
        Ok(WidgetView::new(self.conn.clone(), widget))
    }

    /// `ticks` ticks, one per `next()`, until the view closes its watches. The
    /// generated binding keeps the view alive while the stream lives.
    #[export(args = generated::contract::sdk::v1::WatchArgs)]
    pub async fn watch(&self, ticks: u32) -> Stream<generated::contract::v1::Tick> {
        watch_feed(&self.conn, Arc::clone(&self.feed), ticks).await
    }

    /// Ends every watch of the view, and every watch opened from it later.
    #[export(sync)]
    pub fn close_watches(&self) {
        self.feed.close();
    }
}

#[client(object, surface = "sdk-object")]
impl Label {
    /// The caption.
    #[export(sync)]
    #[must_use]
    pub fn text(&self) -> String {
        self.text.clone()
    }
}

/// The open of the `Watch` call: `ticks` ticks, one per item.
pub async fn watch_open(
    config: ClientConfig,
    ticks: u32,
    attempt: Attempt,
) -> Result<impl stream::Stream<Item = Result<Tick, ConnectError>>, ConnectError> {
    let rpc = EventsRpc::new(attempt.transport(transport(&config)), config);
    let upstream = rpc
        .watch_with_options(
            WatchRequest {
                count: Some(ticks),
                ..Default::default()
            },
            attempt.options()?,
        )
        .await?;
    Ok(stream::unfold(upstream, |mut upstream| async move {
        match upstream.message::<WatchResponse>().await {
            Ok(Some(response)) => {
                let tick = response.to_owned_message().tick.into_option();
                Some((Ok(tick.unwrap_or_default()), upstream))
            }
            Ok(None) => None,
            Err(error) => Some((Err(error), upstream)),
        }
    }))
}

/// The `Events` service.
#[derive(Clone)]
pub struct EventsClient(Conn);

impl EventsClient {
    /// A client of the server at `base_url`, calling as `env` says.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    pub fn new(base_url: &str, env: CallEnv) -> Result<Self, Error> {
        Conn::at(base_url, env).map(Self)
    }
}

open_alone!(EventsClient);

from_host!(EventsClient);
from_ffi_host!(EventsClient);

#[client(surface = "sdk-call", proto = generated::contract::sdk::v1)]
impl EventsClient {
    /// `ticks` ticks, one per `next()`. A stream that cannot open fails its
    /// first `next()`.
    #[export(args = generated::contract::sdk::v1::WatchArgs)]
    pub async fn watch(&self, ticks: u32) -> Stream<generated::contract::v1::Tick> {
        let config = self.0.config.clone();
        let opened = self
            .0
            .env
            .call(EVENTS, "Watch")
            .stream(Idempotency::NoSideEffects, move |attempt| {
                watch_open(config.clone(), ticks, attempt)
            })
            .await;
        opened.unwrap_or_else(refused)
    }

    /// [`watch`](Self::watch) as a call nobody waits for: under Node its
    /// connection does not keep the process alive.
    #[export(surface = "sdk-node-transport", args = generated::contract::sdk::v1::WatchArgs)]
    pub async fn background_watch(&self, ticks: u32) -> Stream<generated::contract::v1::Tick> {
        let config = self.0.config.clone();
        let opened = self
            .0
            .env
            .call(EVENTS, "Watch")
            .in_background()
            .stream(Idempotency::NoSideEffects, move |attempt| {
                watch_open(config.clone(), ticks, attempt)
            })
            .await;
        opened.unwrap_or_else(refused)
    }
}

/// A credential the core asks before each send: a bearer token of one caller,
/// tagged with the number of times it was renewed.
#[client(object, credential)]
pub struct HeldCredential {
    subject: String,
    org: String,
    renewals: AtomicU32,
}

#[client(object, surface = "sdk-object-credential")]
impl HeldCredential {
    /// Who the credential speaks for.
    #[export(sync)]
    #[must_use]
    pub fn subject(&self) -> String {
        self.subject.clone()
    }
}

/// The bearer `subject` holds in `org` at renewal `tag`.
fn bearer_credential(subject: &str, org: &str, tag: u32) -> CredentialFuture<'static> {
    let token = format!("Bearer bones:{subject}:{org}:{tag}");
    let credential = Credential {
        identity: Identity {
            subject: subject.to_owned(),
            org: org.to_owned(),
        },
        headers: vec![("authorization".to_owned(), token.into_bytes())],
    };
    Box::pin(std::future::ready(Ok(credential)))
}

impl CredentialSource for HeldCredential {
    fn current(&self, ask: CredentialAsk) -> CredentialFuture<'_> {
        let step = u32::from(ask.refresh);
        let tag = self.renewals.fetch_add(step, Ordering::SeqCst) + step;
        bearer_credential(&self.subject, &self.org, tag)
    }
}

/// What a pinned credential of `subject` writes in `org`. A subject
/// `<own>+<other>` writes the bearer of `<own>` and relays the token of `<other>`,
/// which carries no scheme; `+<other>` relays it beside no `authorization`.
fn relaying_credential(subject: &str, org: &str) -> CredentialFuture<'static> {
    let (own, other) = match subject.split_once('+') {
        Some((own, other)) => (own, Some(other)),
        None => (subject, None),
    };
    let token = |who: &str| format!("bones:{who}:{org}:0");
    let mut headers = Vec::new();
    if !own.is_empty() {
        let bearer = format!("Bearer {}", token(own));
        headers.push(("authorization".to_owned(), bearer.into_bytes()));
    }
    if let Some(other) = other {
        headers.push((
            "brefwiz-relayed-credential".to_owned(),
            token(other).into_bytes(),
        ));
    }
    let credential = Credential {
        identity: Identity {
            subject: subject.to_owned(),
            org: org.to_owned(),
        },
        headers,
    };
    Box::pin(std::future::ready(Ok(credential)))
}

/// A credential that names the SPIFFE IDs a server it is sent to must present
/// one of. Clones share one set.
#[client(object, credential, ffi = false)]
#[derive(Clone)]
pub struct PinnedCredential {
    subject: String,
    org: String,
    peers: Arc<Mutex<BTreeSet<String>>>,
}

#[client(
    object,
    surface = "sdk-credential-peers",
    proto = generated::contract::sdk::v1,
    ffi = false
)]
impl PinnedCredential {
    /// Names `peers` in place of the set named so far.
    #[export(sync)]
    pub fn repin(&self, peers: Vec<String>) {
        *self.peers.lock().unwrap_or_else(PoisonError::into_inner) = peers.into_iter().collect();
    }
}

impl CredentialSource for PinnedCredential {
    fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
        relaying_credential(&self.subject, &self.org)
    }

    fn peers(&self) -> Option<BTreeSet<String>> {
        Some(
            self.peers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        )
    }
}

/// The attempt of the `OpenSession` call: the id of the session the server
/// opened.
pub async fn open_session_send(
    config: ClientConfig,
    attempt: Attempt,
) -> Result<String, ConnectError> {
    let rpc = SessionRpc::new(attempt.transport(transport(&config)), config);
    let response = rpc
        .open_session_with_options(OpenSessionRequest::default(), attempt.options()?)
        .await?;
    Ok(response.into_owned().session)
}

/// The attempt of the `WhoAmI` call: the session the server read from the
/// request.
pub async fn who_am_i_send(config: ClientConfig, attempt: Attempt) -> Result<String, ConnectError> {
    let rpc = SessionRpc::new(attempt.transport(transport(&config)), config);
    let response = rpc
        .who_am_i_with_options(WhoAmIRequest::default(), attempt.options()?)
        .await?;
    Ok(response.into_owned().session)
}

/// The `Session` service.
#[derive(Clone)]
pub struct SessionClient(Conn);

impl SessionClient {
    /// A client of the server at `base_url`, calling as `env` says.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    pub fn new(base_url: &str, env: CallEnv) -> Result<Self, Error> {
        Conn::at(base_url, env).map(Self)
    }
}

open_alone!(SessionClient);

from_host!(SessionClient);
from_ffi_host!(SessionClient);

#[client(surface = "sdk-browser-host", proto = generated::contract::sdk::v1)]
impl SessionClient {
    /// A credential of `subject` in `org`, to authenticate another session
    /// with.
    #[export(sync, surface = "sdk-object-credential")]
    #[must_use]
    pub fn hold_credential(&self, subject: String, org: String) -> HeldCredential {
        HeldCredential {
            subject,
            org,
            renewals: AtomicU32::new(0),
        }
    }

    /// A credential of `subject` in `org` that is sent only to a server
    /// presenting one of `peers`.
    #[export(sync, surface = "sdk-credential-peers", ffi = false)]
    #[must_use]
    pub fn hold_pinned_credential(
        &self,
        subject: String,
        org: String,
        peers: Vec<String>,
    ) -> PinnedCredential {
        PinnedCredential {
            subject,
            org,
            peers: Arc::new(Mutex::new(peers.into_iter().collect())),
        }
    }

    /// Opens a session: the server answers the id of the session and sets its
    /// cookie, which the host keeps.
    #[export]
    pub async fn open_session(&self) -> Result<String, Error> {
        let config = self.0.config.clone();
        self.0
            .env
            .call(SESSION, "OpenSession")
            .unary(Idempotency::Unspecified, move |attempt| {
                open_session_send(config.clone(), attempt)
            })
            .await
    }

    /// The session the server reads from the request, or `""` when it reads
    /// none.
    #[export]
    pub async fn who_am_i(&self) -> Result<String, Error> {
        self.0.who_am_i().await
    }
}

/// The `Session` service through the client a desk is opened over.
#[derive(Clone)]
pub struct LobbyClient(Conn);

impl LobbyClient {
    /// A client of the server at `base_url`, calling as `env` says.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    pub fn new(base_url: &str, env: CallEnv) -> Result<Self, Error> {
        Conn::at(base_url, env).map(Self)
    }
}

open_alone!(LobbyClient);

from_host!(LobbyClient);
from_ffi_host!(LobbyClient);

#[client(surface = "sdk-client-constructor", proto = generated::contract::sdk::v1, shared)]
impl LobbyClient {
    /// Enters the lobby: the server opens a session, answers its id and sets
    /// its cookie, which the connection keeps.
    #[export]
    pub async fn enter(&self) -> Result<String, Error> {
        let config = self.0.config.clone();
        self.0
            .env
            .call(SESSION, "OpenSession")
            .unary(Idempotency::Unspecified, move |attempt| {
                open_session_send(config.clone(), attempt)
            })
            .await
    }
}

/// The `Session` service through the connection of the lobby it is opened
/// over.
#[derive(Clone)]
pub struct DeskClient(Conn);

impl DeskClient {
    /// A client of the server at `base_url`, calling as `env` says.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI.
    pub fn new(base_url: &str, env: CallEnv) -> Result<Self, Error> {
        Conn::at(base_url, env).map(Self)
    }
}

open_alone!(DeskClient);

from_host!(DeskClient);
from_ffi_host!(DeskClient);

#[client(surface = "sdk-client-constructor", proto = generated::contract::sdk::v1)]
impl DeskClient {
    /// A desk over `lobby`: it shares the lobby's connection, so the session
    /// the lobby entered is the session the desk reads.
    #[export(sync, constructor, ffi = false)]
    #[must_use]
    pub fn over_lobby(lobby: &LobbyClient) -> Self {
        Self(lobby.0.clone())
    }

    /// The session the server reads from the request, or `""` when it reads
    /// none.
    #[export]
    pub async fn session_in_hand(&self) -> Result<String, Error> {
        self.0.who_am_i().await
    }
}

/// The client core's end of a Postgres connection, which only a wasm core
/// opens through its host.
#[cfg(target_arch = "wasm32")]
mod sql_link {
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use api_bones_transport::host::{SqlConn, SqlError, SqlOpts, SqlRows, sql_connect};

    use super::generated::contract::sdk::v1::{SqlCell, SqlCells, SqlOutcome};

    #[derive(Default)]
    pub(super) struct SqlLink(Mutex<Option<Arc<SqlConn>>>);

    impl SqlLink {
        fn held(&self) -> Option<Arc<SqlConn>> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        fn replace(&self, conn: Option<SqlConn>) -> Option<Arc<SqlConn>> {
            let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *held, conn.map(Arc::new))
        }
    }

    pub(super) async fn connect(link: &SqlLink, url: &str, label: &str) -> SqlOutcome {
        let opts = SqlOpts {
            application_name: Some("sdk-runtime-contract".to_owned()),
            connect_timeout: Some(Duration::from_secs(5)),
            label: label.to_owned(),
        };
        match sql_connect(url, &opts).await {
            Ok(conn) => {
                link.replace(Some(conn));
                SqlOutcome::default()
            }
            Err(error) => refused(error),
        }
    }

    pub(super) async fn query(
        link: &SqlLink,
        sql: &str,
        params: &SqlCells,
        within: Duration,
    ) -> SqlOutcome {
        let Some(conn) = link.held() else {
            return refused(SqlError::Io("no connection was opened".to_owned()));
        };
        let params: Vec<Option<&str>> = params
            .cells
            .iter()
            .map(|cell| cell.text.as_deref())
            .collect();
        match conn.query(sql, &params, within).await {
            Ok(rows) => answered(rows),
            Err(error) => refused(error),
        }
    }

    pub(super) async fn end(link: &SqlLink) -> SqlOutcome {
        let Some(conn) = link.replace(None).and_then(Arc::into_inner) else {
            return refused(SqlError::Io("no idle connection to end".to_owned()));
        };
        SqlOutcome {
            lost: conn.end().await,
            ..Default::default()
        }
    }

    fn answered(answer: SqlRows) -> SqlOutcome {
        let row = |cells: Vec<Option<String>>| SqlCells {
            cells: cells
                .into_iter()
                .map(|text| SqlCell {
                    text,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        SqlOutcome {
            columns: answer.columns,
            rows: answer.rows.into_iter().map(row).collect(),
            affected: answer.affected,
            ..Default::default()
        }
    }

    fn refused(error: SqlError) -> SqlOutcome {
        let (failure, detail) = match error {
            SqlError::Server { sqlstate, message } => (sqlstate, message),
            SqlError::Connect(cause) => ("CONNECT".to_owned(), cause),
            SqlError::Closed(cause) => ("CLOSED".to_owned(), cause),
            SqlError::Timeout => ("TIMEOUT".to_owned(), String::new()),
            SqlError::Io(cause) => ("IO".to_owned(), cause),
            SqlError::Unavailable => ("UNAVAILABLE".to_owned(), String::new()),
        };
        SqlOutcome {
            failure,
            detail,
            ..Default::default()
        }
    }
}

/// A native process brings its own Postgres client, so every call is refused
/// `UNAVAILABLE`.
#[cfg(not(target_arch = "wasm32"))]
mod sql_link {
    use std::future::{Ready, ready};
    use std::time::Duration;

    use super::generated::contract::sdk::v1::{SqlCells, SqlOutcome};

    #[derive(Default)]
    pub(super) struct SqlLink;

    pub(super) fn connect(_link: &SqlLink, _url: &str, _label: &str) -> Ready<SqlOutcome> {
        unavailable()
    }

    pub(super) fn query(
        _link: &SqlLink,
        _sql: &str,
        _params: &SqlCells,
        _within: Duration,
    ) -> Ready<SqlOutcome> {
        unavailable()
    }

    pub(super) fn end(_link: &SqlLink) -> Ready<SqlOutcome> {
        unavailable()
    }

    fn unavailable() -> Ready<SqlOutcome> {
        ready(SqlOutcome {
            failure: "UNAVAILABLE".to_owned(),
            ..Default::default()
        })
    }
}

/// One Postgres connection of the client core, held across calls.
#[client(object, ffi = false)]
#[derive(Default)]
pub struct SqlSession {
    link: sql_link::SqlLink,
}

#[client(object, surface = "sdk-runtime-sql", proto = generated::contract::sdk::v1, ffi = false)]
impl SqlSession {
    /// Opens the connection to the server at `url`, named `label` in the
    /// host's loss reports.
    #[export(local)]
    pub async fn connect_sql(
        &self,
        url: String,
        label: String,
    ) -> Result<generated::contract::sdk::v1::SqlOutcome, Error> {
        Ok(sql_link::connect(&self.link, &url, &label).await)
    }

    /// Runs one statement, giving up after `within_ms` milliseconds.
    #[export(local)]
    pub async fn query_sql(
        &self,
        sql: String,
        params: &generated::contract::sdk::v1::SqlCells,
        within_ms: u32,
    ) -> Result<generated::contract::sdk::v1::SqlOutcome, Error> {
        let within = std::time::Duration::from_millis(within_ms.into());
        Ok(sql_link::query(&self.link, &sql, params, within).await)
    }

    /// Ends the connection and answers why it was lost, when it was.
    #[export(local)]
    pub async fn end_sql(&self) -> Result<generated::contract::sdk::v1::SqlOutcome, Error> {
        Ok(sql_link::end(&self.link).await)
    }
}

/// The door to [`SqlSession`]: a module of functions.
#[client(surface = "sdk-runtime-sql", proto = generated::contract::sdk::v1)]
pub mod sql_fixtures {
    use super::SqlSession;

    /// A session holding no connection yet. Nothing is sent.
    #[export(sync, ffi = false)]
    #[must_use]
    pub fn sql_session() -> SqlSession {
        SqlSession::default()
    }
}

/// Arithmetic that needs no client: a module of functions.
#[client(surface = "sdk-client-module", proto = generated::contract::sdk::v1)]
pub mod digits {
    use api_bones_sdk::Error;

    /// Twice `value`.
    ///
    /// # Errors
    /// `invalid_argument` when twice `value` does not fit a `u32`.
    #[export(sync)]
    pub fn doubled(value: u32) -> Result<u32, Error> {
        value
            .checked_mul(2)
            .ok_or_else(|| Error::invalid_argument(format!("twice {value} does not fit a u32")))
    }
}

/// Arithmetic the package answers from its entry's result.
#[client(surface = "sdk-root-members", proto = generated::contract::sdk::v1, root)]
pub mod entry_digits {
    /// Half of `value`, rounded down.
    #[export(sync, args = generated::contract::sdk::v1::DoubledArgs, ffi = false)]
    #[must_use]
    pub fn halved(value: u32) -> u32 {
        value / 2
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use api_bones_sdk::call::{HostStore, StoreFault};
    use futures_util::FutureExt;

    use super::*;

    #[test]
    fn clamp_holds_a_value_within_its_bounds_and_the_lower_bound_wins_a_crossed_pair() {
        assert_eq!(NumbersClient::clamp(5, 1, 10), 5);
        assert_eq!(NumbersClient::clamp(0, 1, 10), 1);
        assert_eq!(NumbersClient::clamp(50, 1, 10), 10);
        assert_eq!(NumbersClient::clamp(5, 8, 3), 8);
    }

    #[test]
    fn the_largest_page_size_is_a_page_the_clamp_leaves_alone() {
        let size = NumbersClient::MAX_PAGE_SIZE;
        assert_eq!(NumbersClient::clamp(size, 1, size), size);
        assert_eq!(NumbersClient::clamp(size + 1, 1, size), size);
    }

    #[test]
    fn the_root_module_halves_a_value_rounding_down() {
        assert_eq!(entry_digits::halved(43), 21);
    }

    #[test]
    fn the_digits_module_doubles_a_value_and_refuses_one_whose_double_does_not_fit() {
        assert_eq!(digits::doubled(21).expect("42 fits"), 42);
        let refused = digits::doubled(3_000_000_000).expect_err("6000000000 does not fit");
        assert_eq!(refused.platform, "VALIDATION_FAILED");
    }

    #[test]
    fn every_client_opens_against_the_base_address() {
        ApiBonesSdk::open(&CallEnv::anonymous(), Some("http://localhost:8080"))
            .map(|_| ())
            .expect("a URI opens the SDK");
    }

    #[test]
    fn a_missing_base_address_is_refused_as_invalid() {
        let Err(error) = ApiBonesSdk::open(&CallEnv::anonymous(), None) else {
            panic!("no base address must be refused");
        };
        assert_eq!(error.platform, "VALIDATION_FAILED");
        assert!(error.message.contains("no page origin; pass baseUrl"));
    }

    fn view(widgets: &WidgetsClient, id: &str, name: &str, kind: &str) -> WidgetView {
        let widget = Widget {
            id: id.to_owned(),
            name: name.to_owned(),
            kind: kind.to_owned(),
            ..Default::default()
        };
        WidgetView::new(widgets.0.clone(), widget)
    }

    #[test]
    fn a_view_answers_from_the_widget_it_kept_and_counts_while_it_lives() {
        let widgets = WidgetsClient::new("http://localhost:8080", CallEnv::anonymous())
            .expect("a URI opens the client");
        let before = widgets.live_views();
        let first = view(&widgets, "w1", "sprocket", "gear");
        let second = view(&widgets, "w2", "cog", "gear");
        let twin = view(&widgets, "w1", "sprocket", "gear");
        assert_eq!(widgets.live_views(), before + 3);

        assert_eq!(first.name(), "sprocket");
        assert!(first.kind_is("gear".to_owned()));
        assert!(!first.kind_is("spring".to_owned()));
        let label = first.label();
        assert_eq!(label.text(), "sprocket (gear)");

        assert!(widgets.same_widget(&first, &twin));
        assert!(!widgets.same_widget(&first, &second));

        drop(first);
        assert_eq!(widgets.live_views(), before + 2);
        assert_eq!(label.text(), "sprocket (gear)", "a label outlives its view");
        drop((second, twin));
        assert_eq!(widgets.live_views(), before);
    }

    #[test]
    fn the_feed_a_stream_holds_does_not_keep_its_view_live() {
        let widgets = WidgetsClient::new("http://localhost:8080", CallEnv::anonymous())
            .expect("a URI opens the client");
        let first = view(&widgets, "w1", "sprocket", "gear");
        let held = Arc::clone(&first.feed);
        drop(first);
        assert_eq!(widgets.live_views(), 0);
        assert!(
            held.closed().now_or_never().is_none(),
            "dropping closes nothing"
        );
    }

    #[test]
    fn closing_the_watches_of_a_view_ends_those_open_and_those_opened_later() {
        let widgets = WidgetsClient::new("http://localhost:8080", CallEnv::anonymous())
            .expect("a URI opens the client");
        let watched = view(&widgets, "w1", "sprocket", "gear");
        let mut open = Box::pin(watched.feed.closed());
        assert!((&mut open).now_or_never().is_none());

        watched.close_watches();

        assert!(open.now_or_never().is_some());
        assert!(watched.feed.closed().now_or_never().is_some());
    }

    /// Claims that give one answer and keep what they were asked.
    struct Claims {
        answer: bool,
        released: Result<bool, HostUnavailable>,
        asked: Mutex<Vec<(String, i64)>>,
        unasked: Mutex<Vec<String>>,
    }

    impl WidgetClaims for Claims {
        fn claim(&self, widget_id: &str, at_unix: i64) -> bool {
            self.asked
                .lock()
                .unwrap()
                .push((widget_id.to_owned(), at_unix));
            self.answer
        }

        fn unclaim(&self, widget_id: &str) -> Result<bool, HostUnavailable> {
            self.unasked.lock().unwrap().push(widget_id.to_owned());
            self.released
        }
    }

    #[test]
    fn unclaiming_a_widget_asks_the_claims_once_and_returns_or_refuses() {
        let widgets = WidgetsClient::new("http://localhost:8080", CallEnv::anonymous())
            .expect("a URI opens the client");
        for released in [Ok(true), Ok(false), Err(HostUnavailable)] {
            let claims = Claims {
                answer: false,
                released,
                asked: Mutex::default(),
                unasked: Mutex::default(),
            };
            let answered = widgets
                .unclaim_widget(&claims, "w1".to_owned())
                .map_err(|error| (error.platform.clone(), error.message.clone()));
            let expected = released.map_err(|refusal| {
                let error = Error::from(refusal);
                (error.platform.clone(), error.message.clone())
            });
            assert_eq!(answered, expected);
            assert_eq!(*claims.unasked.lock().unwrap(), ["w1".to_owned()]);
            assert!(claims.asked.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn claiming_a_widget_asks_the_claims_once_and_returns_their_answer() {
        let widgets = WidgetsClient::new("http://localhost:8080", CallEnv::anonymous())
            .expect("a URI opens the client");
        for answer in [true, false] {
            let claims = Claims {
                answer,
                released: Ok(false),
                asked: Mutex::default(),
                unasked: Mutex::default(),
            };
            let claimed = widgets
                .claim_widget(&claims, "w1".to_owned())
                .expect("a claim is never refused");
            assert_eq!(claimed, answer);
            assert_eq!(
                *claims.asked.lock().unwrap(),
                [("w1".to_owned(), 1_900_000_000_123)]
            );
        }
    }

    /// Labels that answer the widget id's bytes, or cannot answer.
    struct Labels(bool);

    impl WidgetLabels for Labels {
        fn label(&self, widget_id: &str) -> api_bones_sdk::HostBytes<'_> {
            let answer = self
                .0
                .then(|| widget_id.as_bytes().to_vec())
                .ok_or(HostUnavailable);
            Box::pin(std::future::ready(answer))
        }

        fn card(&self, widget_id: &str) -> api_bones_sdk::HostMessage<'_, super::Widget> {
            let answer = self
                .0
                .then(|| super::Widget {
                    id: widget_id.to_owned(),
                    ..Default::default()
                })
                .ok_or(HostUnavailable);
            Box::pin(std::future::ready(answer))
        }
    }

    #[test]
    fn a_retained_watch_reads_what_its_labels_answer() {
        let widgets = WidgetsClient::new("http://localhost:8080", CallEnv::anonymous())
            .expect("a URI opens the client");
        for answers in [true, false] {
            let watch = widgets.watch_labels(Arc::new(Labels(answers)));
            for id in ["w1", "w2"] {
                let read = watch
                    .read(id.to_owned())
                    .now_or_never()
                    .expect("the labels answer at once")
                    .map_err(|error| error.platform.clone());
                let expected = answers
                    .then(|| id.as_bytes().to_vec())
                    .ok_or_else(|| "SERVICE_UNAVAILABLE".to_owned());
                assert_eq!(read, expected);
                let card = watch
                    .read_card(id.to_owned())
                    .now_or_never()
                    .expect("the labels answer at once")
                    .map(|card| card.id)
                    .map_err(|error| error.platform.clone());
                let expected = answers
                    .then(|| id.to_owned())
                    .ok_or_else(|| "SERVICE_UNAVAILABLE".to_owned());
                assert_eq!(card, expected);
            }
        }
    }

    /// A host store that keeps its entries in memory.
    #[derive(Default)]
    struct Memory(Mutex<BTreeMap<String, String>>);

    impl Memory {
        fn keys(&self) -> Vec<String> {
            self.0.lock().unwrap().keys().cloned().collect()
        }
    }

    impl HostStore for Memory {
        fn get(&self, key: &str) -> Result<Option<String>, StoreFault> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }

        fn put(&self, key: &str, value: &str) -> Result<(), StoreFault> {
            self.0
                .lock()
                .unwrap()
                .insert(key.to_owned(), value.to_owned());
            Ok(())
        }

        fn remove(&self, key: &str) -> Result<(), StoreFault> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    /// A host store whose access always fails.
    struct Refusing;

    impl HostStore for Refusing {
        fn get(&self, _: &str) -> Result<Option<String>, StoreFault> {
            Err(StoreFault)
        }

        fn put(&self, _: &str, _: &str) -> Result<(), StoreFault> {
            Err(StoreFault)
        }

        fn remove(&self, _: &str) -> Result<(), StoreFault> {
            Err(StoreFault)
        }
    }

    fn stored(base_url: &str, durable: &Arc<Memory>, tab: &Arc<Memory>) -> WidgetsClient {
        let env = CallEnv::anonymous()
            .with_store(StoreScope::Durable, Arc::<Memory>::clone(durable))
            .with_store(StoreScope::Tab, Arc::<Memory>::clone(tab));
        WidgetsClient::new(base_url, env).expect("a URI opens the client")
    }

    fn assert_unavailable(error: &Error) {
        assert_eq!(error.code, "HOST_CAPABILITY_UNAVAILABLE");
        assert_eq!(error.emitter, "bones");
        assert_eq!(error.platform, "PRECONDITION_FAILED");
        assert_eq!(error.connect_code.as_wire(), "failed_precondition");
        assert_eq!(
            error.args.get("capability"),
            Some(&api_bones_sdk::Arg::String("storage".to_owned()))
        );
    }

    #[test]
    fn a_host_with_no_store_refuses_every_store_export_before_anything_is_sent() {
        // Nothing listens at the address: a call that was sent would fail as
        // unavailable, and a future that suspends would not resolve at once.
        let widgets = WidgetsClient::new("http://127.0.0.1:9", CallEnv::anonymous())
            .expect("a URI opens the client");
        let refused = widgets
            .remember_widget("w1".to_owned())
            .now_or_never()
            .expect("the refusal comes before any send");
        assert_unavailable(&refused.expect_err("no durable store"));
        assert_unavailable(
            &widgets
                .recalled_widget_name("w1".to_owned())
                .expect_err("no durable store"),
        );
        assert_unavailable(
            &widgets
                .remember_draft("hello".to_owned())
                .expect_err("no tab store"),
        );
        assert_unavailable(&widgets.draft().expect_err("no tab store"));
    }

    #[test]
    fn a_host_whose_store_access_fails_refuses_the_draft_as_unavailable() {
        let env = CallEnv::anonymous().with_store(StoreScope::Tab, Arc::new(Refusing));
        let widgets =
            WidgetsClient::new("http://127.0.0.1:9", env).expect("a URI opens the client");
        assert_unavailable(
            &widgets
                .remember_draft("hello".to_owned())
                .expect_err("the put fails"),
        );
        assert_unavailable(&widgets.draft().expect_err("the get fails"));
        assert_unavailable(
            &widgets
                .recalled_widget_name("w1".to_owned())
                .expect_err("no durable store"),
        );
    }

    #[test]
    fn a_store_the_host_supplies_serves_the_exports_under_the_partitioned_key() {
        let (durable, tab) = (Arc::new(Memory::default()), Arc::new(Memory::default()));
        let widgets = stored("http://localhost:8080/public", &durable, &tab);
        assert_eq!(widgets.draft().unwrap(), "");
        widgets.remember_draft("hello".to_owned()).unwrap();
        assert_eq!(widgets.draft().unwrap(), "hello");
        assert_eq!(
            tab.keys(),
            ["brefwiz.api-bones/v1/http://localhost:8080/sdk-call/draft"]
        );
        assert!(
            durable.keys().is_empty(),
            "a draft never reaches the durable store"
        );

        assert_eq!(widgets.recalled_widget_name("w1".to_owned()).unwrap(), "");
        durable
            .put(
                "brefwiz.api-bones/v1/http://localhost:8080/sdk-call/widget/w1",
                "Anvil",
            )
            .unwrap();
        assert_eq!(
            widgets.recalled_widget_name("w1".to_owned()).unwrap(),
            "Anvil"
        );
        let other = stored("http://localhost:8081", &durable, &tab);
        assert_eq!(other.recalled_widget_name("w1".to_owned()).unwrap(), "");
        assert_eq!(other.draft().unwrap(), "");
    }

    #[test]
    fn a_native_sql_session_answers_every_call_unavailable() {
        let session = sql_fixtures::sql_session();
        let url = "postgres://localhost:5432/postgres".to_owned();
        let connected = session.connect_sql(url, "native".to_owned()).now_or_never();
        let queried = session
            .query_sql("SELECT 1".to_owned(), &Default::default(), 1_000)
            .now_or_never();
        let ended = session.end_sql().now_or_never();
        for answer in [connected, queried, ended] {
            let outcome = answer
                .expect("a native answer is immediate")
                .expect("a refusal travels in the outcome");
            assert_eq!(outcome.failure, "UNAVAILABLE");
        }
    }

    #[test]
    fn a_base_address_that_is_not_a_uri_is_refused_as_invalid() {
        let Err(error) = ApiBonesSdk::open(&CallEnv::anonymous(), Some("not a uri")) else {
            panic!("a non-URI base address must be refused");
        };
        assert_eq!(error.platform, "VALIDATION_FAILED");
    }
}

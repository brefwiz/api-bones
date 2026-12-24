// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The program a feature compiles to: `bones.sdk.program.v2`.
//!
//! A program is the list of scenarios of one feature; a scenario is the list of
//! its steps; a step is the text the author wrote plus the ops it lowers to.
//! The ops are the only vocabulary the interpreter and every generated native
//! suite understand. Only Rust parses the literals of a feature, so no op
//! carries a string a template would have to parse.
//!
//! Every op that has an outcome carries an `id`; an expectation names the
//! outcome it judges by that id (`of`).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The schema name of a serialised [`Program`].
pub const PROGRAM_SCHEMA: &str = "bones.sdk.program.v2";

/// The name an op gives its outcome; unique within one scenario.
pub type OpId = String;

/// Which runner executes a step: the fixture bin, the native host kit, or the
/// SDK under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A server script or server observation, executed by the fixture.
    Fixture,
    /// A caller, credential-source, tracer or host action.
    Host,
    /// A call into the SDK, or an expectation about what it returned.
    Sdk,
}

/// What an op is, for the evidence line of the closure runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    /// Sent verbatim to the fixture.
    Fixture,
    /// Executed by the host kit.
    Host,
    /// Executed against the SDK.
    Sdk,
    /// An assertion over an outcome.
    Expect,
    /// A gate: legal in a step of any kind, executed by the fixture.
    Gate,
}

/// The address [`Base::FleetHttp`] names.
pub const FLEET_HTTP: &str = "http://billing.prod.svc";

/// The address [`Base::FleetHttps`] names.
pub const FLEET_HTTPS: &str = "https://billing.prod.svc";

/// The server address an SDK is opened against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Base {
    /// The fixture's address.
    Server,
    /// Another address of the same fixture.
    Alt,
    /// A host of the fleet over plain http (`http://billing.prod.svc`); no
    /// server answers there.
    FleetHttp,
    /// A host of the fleet over https (`https://billing.prod.svc`); no server
    /// answers there.
    FleetHttps,
    /// No address at all.
    None,
}

/// The address a browser SDK is opened at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserBase {
    /// No base address: the page origin is the default.
    None,
    /// The page origin, named.
    Page,
    /// The second service origin.
    Second,
    /// The `public` path of the page origin.
    Public,
}

/// A member of a session that only a host outside a browser names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HostSessionMember {
    /// The cookie jar.
    CookieJar,
    /// The client identity.
    ClientIdentity,
    /// The server trust.
    ServerTrust,
}

/// What the lane host does to the page of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabAction {
    /// Opens the tab on the page origin.
    Open,
    /// Reloads the tab.
    Reload,
    /// Freezes the tab (CDP `Page.setWebLifecycleState` `frozen`).
    Freeze,
    /// Sets the tab active and makes it visible.
    Activate,
}

/// An origin of the browser lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserOrigin {
    /// The page origin: serves the bundle and the BFF fixture.
    Page,
    /// The second service origin.
    Second,
}

/// What a browser op judges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "claim", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserClaim {
    /// An origin served exactly `count` requests since the scenario began.
    Served {
        /// The origin.
        origin: BrowserOrigin,
        /// How many.
        count: u32,
    },
    /// The latest request the page origin served carried (`present`) or lacked
    /// the header.
    LatestHeader {
        /// The header's name.
        name: String,
        /// Whether it was there.
        present: bool,
    },
    /// The latest request the page origin served carried the header with a
    /// value ending in `suffix`.
    LatestHeaderEnds {
        /// The header's name.
        name: String,
        /// How the value ends.
        suffix: String,
    },
    /// The latest request the page origin served carried no cookie and no
    /// caller header.
    LatestAnonymous,
    /// The answer of `of` is the session the opening answered.
    SameSession {
        /// The `who_am_i` outcome.
        of: OpId,
        /// The `open_session` outcome.
        opened: OpId,
    },
    /// `localStorage` holds no key under the SDK's prefix.
    NoStoredKey,
    /// The `onUnauthenticated` notice of the tab ran `times` times.
    Notices {
        /// The tab.
        tab: String,
        /// How many.
        times: u32,
    },
    /// The next question of the tab carries no CSRF token of the old session.
    NoOldCsrf {
        /// The tab.
        tab: String,
    },
}

/// The service client a call goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Client {
    /// `WidgetsClient`.
    Widgets,
    /// `NumbersClient`.
    Numbers,
    /// `EventsClient`.
    Events,
}

/// A static export of the SDK that needs no client and no server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncFn {
    /// `clamp(value, low, high)`.
    Clamp,
    /// `echo_fields(..)`, the export that takes its request whole.
    EchoFields,
    /// The `MAX_PAGE_SIZE` constant, read through a function.
    MaxPageSize,
    /// `doubled(value)`, a function of the client module `digits`.
    Doubled,
}

impl SyncFn {
    /// The export's parameters in the order its signature declares them: the
    /// order every wrapper takes them in, whatever order a program keys them.
    #[must_use]
    pub const fn params(self) -> &'static [&'static str] {
        match self {
            Self::Clamp => &["value", "low", "high"],
            Self::EchoFields => &[
                "name", "quantity", "active", "ratio", "offset", "note", "limit", "serial",
            ],
            Self::MaxPageSize => &[],
            Self::Doubled => &["value"],
        }
    }

    /// The members-file rows a target renders the export from: the row of its
    /// owner, then its own.
    #[must_use]
    pub const fn rows(self) -> (&'static str, &'static str) {
        match self {
            Self::Clamp => ("sync.owner", "sync.clamp"),
            Self::EchoFields => ("sync.owner", "sync.echo_fields"),
            Self::MaxPageSize => ("sync.owner", "sync.max_page_size"),
            Self::Doubled => ("module.owner", "module.doubled"),
        }
    }
}

/// The methods of an object that send a request and so answer later; every
/// other method of an object is sync.
pub const OBJECT_ASYNC_METHODS: [&str; 1] = ["reload"];

/// What one item of a list is judged by: a program records an item as one
/// field of its message, so every lane projects the item the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListItem {
    /// The proto method that opens the list, in snake case.
    pub method: &'static str,
    /// The full name of the message an item is.
    pub message: &'static str,
    /// The field of that message the item is judged by.
    pub field: &'static str,
}

impl ListItem {
    /// The judged field of an item whose fields by proto name are `fields`;
    /// `null` when the item has no such field.
    #[must_use]
    pub fn judged(&self, fields: &Value) -> Value {
        fields.get(self.field).cloned().unwrap_or(Value::Null)
    }
}

/// The items of `NumbersClient::list`.
pub const NUMBER_ITEM: ListItem = ListItem {
    method: "list",
    message: "contract.sdk.v1.Number",
    field: "value",
};

/// The items of `WidgetsClient::list_widget_parts`.
pub const WIDGET_PART_ITEM: ListItem = ListItem {
    method: "list_widget_parts",
    message: "contract.sdk.v1.WidgetPart",
    field: "name",
};

/// Every list of the surface and what its items are judged by.
pub static LIST_ITEMS: [ListItem; 2] = [NUMBER_ITEM, WIDGET_PART_ITEM];

/// The item of the list the proto method `method` opens.
#[must_use]
pub fn list_item(method: &str) -> Option<&'static ListItem> {
    LIST_ITEMS.iter().find(|item| item.method == method)
}

/// How a walk consumes a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// Page by page.
    Pages,
    /// Item by item.
    Items,
}

/// What closes a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scoped {
    /// The walk ends by being dropped.
    None,
}

/// What the host's credential source does when it is read or asked to refresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SourceMode {
    /// Answers its credential after this many milliseconds.
    AnswersAfter {
        /// The delay.
        ms: u64,
    },
    /// Rejects every read.
    Rejects,
    /// Cannot answer any read.
    CannotAnswer,
    /// Answers the credential it answered last when asked to refresh.
    RefreshSame,
    /// Answers another identity when asked to refresh.
    RefreshTo {
        /// The subject it answers.
        subject: String,
        /// The organization it answers.
        org: String,
    },
    /// Answers as another identity from its second read on.
    ChangesBeforeSend {
        /// The subject it answers.
        subject: String,
        /// The organization it answers.
        org: String,
    },
    /// The session ends: it answers no credential until the caller signs in.
    SignOut,
    /// Answers its credential with one more header of this name.
    AnswersWithHeader {
        /// The header name, as the source spells it.
        name: String,
    },
}

/// A fault the host kit injects at a hook; reserved for the custody cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultForm {
    /// Through the channel the host speaks.
    Channel,
    /// Outside it.
    Outside,
}

/// What a span-ish expectation judges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum SpanIs {
    /// The span exists.
    Present,
    /// The span does not exist.
    Absent,
    /// The span is the one the other outcome exposes.
    SameAs {
        /// The other outcome.
        of: OpId,
    },
}

/// What a cached-ness expectation asserts of every page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cached {
    /// Every page came from the revision cache.
    All,
    /// No page did.
    None,
}

/// One line of the tracer expectation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanExpect {
    /// The span name.
    pub name: String,
    /// How many spans of this name.
    pub count: usize,
    /// The status each ended with, when it is stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// The outcome whose span these are children of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<OpId>,
    /// The `list.span` outcome this line names exactly, instead of a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<OpId>,
}

/// What the error expectation checks; an absent field is not checked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorExpect {
    /// `call`, `page` or `undecodable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// The SDK code, such as `IDENTITY_CHANGED`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The platform code, such as `RATE_LIMITED`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// The page-error kind, such as `cursor_expired`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Pages delivered before the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u64>,
    /// Items delivered before the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<u64>,
    /// The text the refusal says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
    /// The wait the refusal names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    /// Whether the refusal says the call may be made again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    /// The refusal is the unauthenticated one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unauthenticated: Option<bool>,
    /// The emitter that stamped the refusal, such as `bones`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitter: Option<String>,
    /// The Connect code of the refusal, such as `failed_precondition`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<String>,
    /// The host capability the refusal names, such as `storage`: the argument
    /// `capability` of the refusal, which its message states.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
}

/// One op of a program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Op {
    /// Opens the SDK against `base`.
    #[serde(rename = "open")]
    Open {
        /// The outcome.
        id: OpId,
        /// The address.
        base: Base,
        /// The page size a list call asks for when it names none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_page_size: Option<u32>,
    },
    /// Opens one service client against `base`, without the others.
    #[serde(rename = "open.client")]
    OpenClient {
        /// The outcome.
        id: OpId,
        /// The address.
        base: Base,
        /// The service client.
        client: Client,
    },
    /// One unary or batch-less call.
    #[serde(rename = "call")]
    Call {
        /// The outcome.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The service client.
        client: Client,
        /// The proto method, in snake case.
        method: String,
        /// The request fields, by proto name.
        args: Value,
        /// The caller's trace context, as a `traceparent`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace: Option<String>,
    },
    /// `n` concurrent copies of one call.
    #[serde(rename = "call.concurrent")]
    CallConcurrent {
        /// The outcome: a list of outcomes.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The service client.
        client: Client,
        /// The proto method, in snake case.
        method: String,
        /// The request fields, by proto name.
        args: Value,
        /// How many copies.
        n: u32,
    },
    /// One concurrent call per entry of `each`: the same call, asked with
    /// each entry as its request fields.
    #[serde(rename = "call.each")]
    CallEach {
        /// The outcome: a list of outcomes, in the order of `each`.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The service client.
        client: Client,
        /// The proto method, in snake case.
        method: String,
        /// The request fields of each call, by proto name.
        each: Vec<Value>,
    },
    /// One call asked again and again, one after the other, until it is
    /// refused or has been asked `max` times.
    #[serde(rename = "call.until_refused")]
    CallUntilRefused {
        /// The outcome: a list of outcomes, the refusal last.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The service client.
        client: Client,
        /// The proto method, in snake case.
        method: String,
        /// The request fields, by proto name.
        args: Value,
        /// The most times the call is asked.
        max: u32,
    },
    /// A static export.
    #[serde(rename = "sync")]
    Sync {
        /// The outcome.
        id: OpId,
        /// The export.
        function: SyncFn,
        /// The arguments.
        args: Value,
    },
    /// Opens a list call; sends nothing.
    #[serde(rename = "list.open")]
    ListOpen {
        /// The outcome: the list.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The service client.
        client: Client,
        /// The proto method, in snake case.
        method: String,
        /// The request fields, by proto name.
        args: Value,
        /// The page size the call names.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_size: Option<u32>,
        /// The fetch-ahead the call is opened with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefetch: Option<u8>,
        /// The caller's trace context, as a `traceparent`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace: Option<String>,
    },
    /// Reads the next page of a list.
    #[serde(rename = "list.next")]
    ListNext {
        /// The outcome.
        id: OpId,
        /// The list.
        of: OpId,
    },
    /// Reads the first page of a list, alone.
    #[serde(rename = "list.first_page")]
    ListFirstPage {
        /// The outcome.
        id: OpId,
        /// The list.
        of: OpId,
    },
    /// Sets the fetch-ahead of a list.
    #[serde(rename = "list.with_prefetch")]
    ListWithPrefetch {
        /// The list.
        of: OpId,
        /// The pages to fetch ahead.
        pages: u8,
    },
    /// Starts a list at a cursor.
    #[serde(rename = "list.resume_at")]
    ListResumeAt {
        /// The list.
        of: OpId,
        /// The cursor a former page named.
        cursor: String,
    },
    /// Cancels a list.
    #[serde(rename = "list.cancel")]
    ListCancel {
        /// The list.
        of: OpId,
    },
    /// The span of a list's walk.
    #[serde(rename = "list.span")]
    ListSpan {
        /// The outcome.
        id: OpId,
        /// The list.
        of: OpId,
    },
    /// Walks a list to its end, or leaves it early.
    #[serde(rename = "walk")]
    Walk {
        /// The outcome: pages, items, refusal, over.
        id: OpId,
        /// The list.
        of: OpId,
        /// Pages or items.
        by: By,
        /// Leaves the walk after this many items.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leave_after: Option<u32>,
        /// What closes the walk.
        scoped: Scoped,
    },
    /// Opens a batch; sends nothing.
    #[serde(rename = "batch.open")]
    BatchOpen {
        /// The outcome: the batch.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The ids requested, in order.
        ids: Vec<String>,
    },
    /// Reads a batch to its end.
    #[serde(rename = "batch.read")]
    BatchRead {
        /// The outcome: its chunks, or the refusal.
        id: OpId,
        /// The batch.
        of: OpId,
    },
    /// Opens a watch; sends nothing.
    #[serde(rename = "watch.open")]
    WatchOpen {
        /// The outcome: the watch.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// How many ticks the server is asked for.
        ticks: u32,
    },
    /// Reads the next tick of a watch.
    #[serde(rename = "watch.next")]
    WatchNext {
        /// The outcome.
        id: OpId,
        /// The watch.
        of: OpId,
    },
    /// Collects the ticks of a watch, or leaves it early.
    #[serde(rename = "watch.collect")]
    WatchCollect {
        /// The outcome: ticks and refusal.
        id: OpId,
        /// The watch.
        of: OpId,
        /// Leaves the watch after this many ticks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leave_after: Option<u32>,
    },
    /// Opens an object: one call to an export that returns a stateful object.
    #[serde(rename = "object.open")]
    ObjectOpen {
        /// The outcome: the object.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The service client.
        client: Client,
        /// The export, in snake case.
        method: String,
        /// The export's arguments, by parameter name.
        args: Value,
        /// The caller's trace context, as a `traceparent`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace: Option<String>,
    },
    /// Calls a method of an object; a sync method sends nothing, an async one
    /// sends one request.
    #[serde(rename = "object.call")]
    ObjectCall {
        /// The outcome: the method's answer, or the object it returns.
        id: OpId,
        /// The object.
        of: OpId,
        /// The method, in snake case.
        method: String,
        /// The method's arguments, by parameter name.
        args: Value,
    },
    /// Calls a method of an object, or an export of a client that takes
    /// objects, that opens a stream, which the watch ops then read.
    #[serde(rename = "object.stream")]
    ObjectStream {
        /// The outcome: the watch.
        id: OpId,
        /// The object, or the SDK of an export that takes objects.
        of: OpId,
        /// The objects the export takes, in parameter order; none for a method
        /// of an object.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        objects: Vec<OpId>,
        /// The method, in snake case.
        method: String,
        /// The method's arguments, by parameter name.
        args: Value,
    },
    /// Calls a method of an object that returns a sub-object.
    #[serde(rename = "object.sub")]
    ObjectSub {
        /// The outcome: the sub-object.
        id: OpId,
        /// The object it comes from.
        of: OpId,
        /// The method, in snake case.
        method: String,
    },
    /// Calls an export of a client that takes the objects the caller holds.
    #[serde(rename = "object.pass")]
    ObjectPass {
        /// The outcome.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The service client.
        client: Client,
        /// The export, in snake case.
        method: String,
        /// The objects it takes, in parameter order.
        of: Vec<OpId>,
    },
    /// Releases an object at once; releasing it again is a no-op.
    #[serde(rename = "object.release")]
    ObjectRelease {
        /// The object.
        of: OpId,
    },
    /// Drops every object the caller holds without releasing them, then lets
    /// the host collect its garbage.
    #[serde(rename = "object.collect")]
    ObjectCollect,
    /// Renders the refusal `of` through the target's formatter, in `locale`
    /// and in `time_zone` when it names one. The outcome is the formatted
    /// `{text, hint}`, or the refusal of the formatter itself.
    #[serde(rename = "catalog.render")]
    CatalogRender {
        /// The outcome: the formatted refusal.
        id: OpId,
        /// The refusal to render.
        of: OpId,
        /// The locale, as the viewer states it.
        locale: String,
        /// The IANA zone arguments are rendered in; UTC when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time_zone: Option<String>,
    },
    /// Makes `locale` renderable: a target that embeds every locale has
    /// nothing to do.
    #[serde(rename = "catalog.load")]
    CatalogLoad {
        /// The locale, as the viewer states it.
        locale: String,
    },
    /// Reads the catalog chunk imports the lane recorded so far: an object of
    /// `<emitter>/<locale>` to the number of times it was imported.
    #[serde(rename = "catalog.chunks")]
    CatalogChunks {
        /// The outcome: the imports.
        id: OpId,
    },
    /// Starts an op without waiting for it.
    #[serde(rename = "spawn")]
    Spawn {
        /// The pending outcome.
        id: OpId,
        /// The op.
        run: Box<Op>,
    },
    /// Abandons a spawned op while it is in flight, as a caller that drops or
    /// cancels its call does; the join that follows takes how it ended.
    #[serde(rename = "call.abort")]
    CallAbort {
        /// The pending outcome.
        of: OpId,
    },
    /// Waits for a spawned op and takes its outcome.
    #[serde(rename = "join")]
    Join {
        /// The outcome: the spawned op's.
        id: OpId,
        /// The pending outcome.
        of: OpId,
    },
    /// Drops every page and handle, then collects.
    #[serde(rename = "release")]
    Release {
        /// Whether the host collects its garbage.
        gc: bool,
    },
    /// Real time, where elapsed time is the meaning.
    #[serde(rename = "wait")]
    Wait {
        /// Milliseconds.
        ms: u64,
    },
    /// Switches the caller and signs it in.
    #[serde(rename = "host.caller")]
    HostCaller {
        /// The subject.
        subject: String,
        /// The organization.
        org: String,
        /// The `authorization` the source answers; the default one when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bearer: Option<String>,
    },
    /// The caller presents no credential.
    #[serde(rename = "host.anonymous")]
    HostAnonymous,
    /// The host holds no workload identity: the lane's host is the one the
    /// members file names under `fleet.bare`.
    #[serde(rename = "fleet.bare")]
    FleetBare,
    /// Remembers a widget: one export that asks the call environment for the
    /// host's durable store first, then sends one `GetWidget`. The host kit
    /// answers the widget, or the refusal of the missing store.
    #[serde(rename = "host.remember")]
    HostRemember {
        /// The outcome.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The widget's id.
        widget: String,
    },
    /// The host supplies no store: the lane's host is the one the members file
    /// names under `host.bare`.
    #[serde(rename = "host.bare")]
    HostBare,
    /// Opens the SDK in the page of `tab`.
    #[serde(rename = "browser.open")]
    BrowserOpen {
        /// The outcome.
        id: OpId,
        /// The tab whose page opens it.
        tab: String,
        /// The base address it is opened at.
        base: BrowserBase,
        /// Whether the session passes an in-memory durable store.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        in_memory_store: bool,
    },
    /// Opens the SDK of the page origin in the page of `tab` with the
    /// backend-for-frontend session; the tab holds it.
    #[serde(rename = "browser.open_bff")]
    BrowserOpenBff {
        /// The outcome.
        id: OpId,
        /// The tab whose page opens it.
        tab: String,
    },
    /// Opens an SDK in the page of `tab` with a session naming `member`.
    /// Whether it opens is the outcome; no tab holds it.
    #[serde(rename = "browser.open_naming")]
    BrowserOpenNaming {
        /// The outcome.
        id: OpId,
        /// The tab whose page opens it.
        tab: String,
        /// The member the session names.
        member: HostSessionMember,
    },
    /// Recalls the name of a remembered widget: sync, sends nothing.
    #[serde(rename = "browser.recall")]
    BrowserRecall {
        /// The outcome.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
        /// The widget's id.
        widget: String,
    },
    /// Remembers a draft in the tab store: sync, sends nothing.
    #[serde(rename = "browser.remember_draft")]
    BrowserRememberDraft {
        /// The SDK it goes through.
        sdk: OpId,
        /// The text.
        text: String,
    },
    /// Reads the draft of the tab store: sync, sends nothing.
    #[serde(rename = "browser.draft")]
    BrowserDraft {
        /// The outcome.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
    },
    /// Opens a cookie session: one `OpenSession`.
    #[serde(rename = "browser.open_session")]
    BrowserOpenSession {
        /// The outcome: the session id.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
    },
    /// Asks who the caller is: one `WhoAmI`.
    #[serde(rename = "browser.who_am_i")]
    BrowserWhoAmI {
        /// The outcome: the session the request carried, or `""`.
        id: OpId,
        /// The SDK it goes through.
        sdk: OpId,
    },
    /// What only the lane host does to the browser: open, reload, freeze or
    /// activate the page of a tab, or switch the tab later ops run in.
    #[serde(rename = "browser.tab")]
    BrowserTab {
        /// The tab.
        tab: String,
        /// What happens to it.
        action: TabAction,
    },
    /// Runs the ops that follow in the page of `tab`.
    #[serde(rename = "browser.in")]
    BrowserIn {
        /// The tab.
        tab: String,
    },
    /// Judges what the origins served, saw or the page holds; the lane's host
    /// kit reads the origins' own records and the page.
    #[serde(rename = "browser.expect")]
    BrowserExpect {
        /// The claim.
        claim: BrowserClaim,
    },
    /// Sets what the credential source does.
    #[serde(rename = "host.source")]
    HostSource {
        /// The mode.
        #[serde(flatten)]
        mode: SourceMode,
    },
    /// The caller is inside this trace.
    #[serde(rename = "host.trace")]
    HostTrace {
        /// The trace id, 32 hex digits.
        trace: String,
        /// The span id, 16 hex digits.
        span: String,
    },
    /// The baggage the caller's SDK calls carry from here on.
    #[serde(rename = "host.baggage")]
    HostBaggage {
        /// The `baggage` text; absent when the caller leaves its baggage.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Whether the tracer records.
    #[serde(rename = "host.tracer")]
    HostTracer {
        /// `false` makes the sink give no span.
        records: bool,
    },
    /// Forgets the host's counters and the spans the tracer recorded: what a
    /// cache-filling walk did is not the call under test.
    #[serde(rename = "host.forget")]
    HostForget,
    /// Reserved: a fault injected at a hook of the host.
    #[serde(rename = "host.fault")]
    HostFault {
        /// The hook.
        hook: String,
        /// The form.
        form: FaultForm,
    },
    /// A server script or observation, sent verbatim to the fixture.
    #[serde(rename = "fixture")]
    Fixture {
        /// The op JSON; see `table::fixture`.
        json: Value,
    },
    /// Arms a gate on the n-th request the fixture serves.
    #[serde(rename = "gate.hold")]
    GateHold {
        /// One-based request index.
        nth: u32,
    },
    /// Waits until a request is held at the gate.
    #[serde(rename = "gate.await_held")]
    GateAwaitHeld,
    /// Lets every held request go on.
    #[serde(rename = "gate.release")]
    GateRelease,
    /// Waits until the server has been quiet for this long.
    #[serde(rename = "gate.settle")]
    GateSettle {
        /// Milliseconds of quiet.
        quiet_ms: u64,
    },
    /// Judges a value: the proto fields of a response.
    #[serde(rename = "expect.value")]
    ExpectValue {
        /// The outcome judged.
        of: OpId,
        /// Proto name to value; 64-bit values as strings.
        fields: Value,
    },
    /// Judges each value of a list of outcomes.
    #[serde(rename = "expect.values")]
    ExpectValues {
        /// The outcome judged.
        of: OpId,
        /// The fields each outcome carries.
        each: Value,
        /// For calls asked until refused: how many were answered before the
        /// last, refused, one. `None` when every call was answered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered: Option<u32>,
        /// The fields the call at each position carries, one entry per call;
        /// empty when the order of the calls is not judged.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        in_order: Vec<Value>,
    },
    /// Judges a static answer.
    #[serde(rename = "expect.static")]
    ExpectStatic {
        /// The outcome judged.
        of: OpId,
        /// The value.
        eq: Value,
    },
    /// The pages a list delivered.
    #[serde(rename = "expect.pages")]
    ExpectPages {
        /// The list.
        of: OpId,
        /// The pages, as lists of items.
        eq: Value,
    },
    /// The items a list delivered.
    #[serde(rename = "expect.items")]
    ExpectItems {
        /// The list.
        of: OpId,
        /// The items.
        eq: Value,
    },
    /// One page.
    #[serde(rename = "expect.page")]
    ExpectPage {
        /// The outcome judged.
        of: OpId,
        /// The items of the page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        numbers: Option<Value>,
        /// Whether a next page follows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        has_next: Option<bool>,
    },
    /// Whether the pages came from the revision cache.
    #[serde(rename = "expect.from_cache")]
    ExpectFromCache {
        /// The list.
        of: OpId,
        /// All or none.
        is: Cached,
    },
    /// The walk gives nothing more.
    #[serde(rename = "expect.over")]
    ExpectOver {
        /// The list or walk.
        of: OpId,
    },
    /// The ticks a watch delivered.
    #[serde(rename = "expect.ticks")]
    ExpectTicks {
        /// The watch.
        of: OpId,
        /// The ticks.
        eq: Value,
    },
    /// The chunks a batch delivered.
    #[serde(rename = "expect.batch")]
    ExpectBatch {
        /// The batch outcome.
        of: OpId,
        /// `id=name` pairs.
        eq: Value,
        /// Whether the order is the request's.
        in_order: bool,
    },
    /// An outcome is a refusal of this shape.
    #[serde(rename = "expect.error")]
    ExpectError {
        /// The outcome judged.
        of: OpId,
        /// The checked fields.
        #[serde(flatten)]
        check: ErrorExpect,
    },
    /// An outcome is not a refusal.
    #[serde(rename = "expect.no_error")]
    ExpectNoError {
        /// The outcome judged.
        of: OpId,
    },
    /// A span is present, absent or the same as another.
    #[serde(rename = "expect.span")]
    ExpectSpan {
        /// The outcome that exposes it.
        of: OpId,
        /// The judgement.
        #[serde(flatten)]
        is: SpanIs,
    },
    /// What the host was told and how often it was asked to refresh.
    #[serde(rename = "expect.host")]
    ExpectHost {
        /// Times a server refused the caller as unauthenticated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        told: Option<u64>,
        /// Times the credential source was asked to refresh.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refreshed: Option<u64>,
    },
    /// What the tracer recorded.
    #[serde(rename = "expect.tracer")]
    ExpectTracer {
        /// The spans, by name.
        spans: Vec<SpanExpect>,
        /// Every span the tracer started ended with this status.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        all_ended: Option<String>,
        /// Every request the server saw carried the `traceparent` of a span
        /// the tracer ended.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        carried: Option<bool>,
    },
    /// No span the tracer recorded names a key or a value of this baggage,
    /// and the tracer started at least one span.
    #[serde(rename = "expect.spans_omit")]
    ExpectSpansOmit {
        /// The `baggage` text.
        baggage: String,
    },
    /// Opens a new list of the same call and judges what the cache replays.
    #[serde(rename = "expect.cache")]
    ExpectCache {
        /// The service client.
        client: Client,
        /// The proto method.
        method: String,
        /// The request fields.
        args: Value,
        /// Whether the cache holds the pages.
        holds: bool,
        /// The caller who asks; the current one when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        who: Option<Identity>,
    },
    /// A member of the surface has this kind.
    #[serde(rename = "expect.surface")]
    ExpectSurface {
        /// The member.
        member: String,
        /// `sync`, `suspend`, `list`, `stream` and so on.
        kind: String,
    },
}

/// What names an op and the outcomes it touches, as the wire form states
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpHead {
    /// The op's name.
    pub op: String,
    /// The id of the outcome the op makes.
    #[serde(default)]
    pub id: Option<OpId>,
    /// The id of the outcome the op reads or judges; the first of the objects
    /// an op that names several.
    #[serde(default, deserialize_with = "first_outcome")]
    pub of: Option<OpId>,
}

/// An `of` that is one id, or a list of them of which the first is kept.
fn first_outcome<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<OpId>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum One {
        Id(OpId),
        Ids(Vec<OpId>),
    }
    Ok(match Option::<One>::deserialize(deserializer)? {
        Some(One::Id(id)) => Some(id),
        Some(One::Ids(ids)) => ids.into_iter().next(),
        None => None,
    })
}

impl OpHead {
    /// The id of the outcome the op makes, else of the one it judges.
    #[must_use]
    pub fn outcome(&self) -> Option<&str> {
        self.id.as_deref().or(self.of.as_deref())
    }
}

/// A caller, as the steps name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// The subject.
    pub subject: String,
    /// The organization.
    pub org: String,
}

/// The part an op plays: what [`Op::kind`] and [`Op::call_weight`] read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// An export call of the SDK; a spawn is one of what it spawns.
    ExportCall,
    /// An op on the SDK that only acts on an export call already made.
    OnExportCall,
    Host,
    Fixture,
    Gate,
    Expect,
}

impl Op {
    /// The op's name and the outcomes it touches.
    ///
    /// # Errors
    /// When the op does not serialise.
    pub fn head(&self) -> serde_json::Result<OpHead> {
        serde_json::to_value(self).and_then(serde_json::from_value)
    }

    /// The SDK, client, method and request fields of each concurrent call the
    /// op asks, in order; `None` when the op is not a concurrent call.
    #[must_use]
    pub fn fan_out(&self) -> Option<(&str, Client, &str, Vec<&Value>)> {
        match self {
            Op::CallConcurrent {
                sdk,
                client,
                method,
                args,
                n,
                ..
            } => Some((
                sdk.as_str(),
                *client,
                method.as_str(),
                (0..*n).map(|_| args).collect(),
            )),
            Op::CallEach {
                sdk,
                client,
                method,
                each,
                ..
            } => Some((
                sdk.as_str(),
                *client,
                method.as_str(),
                each.iter().collect(),
            )),
            _ => None,
        }
    }

    /// What the op is, for evidence and for the validator.
    #[must_use]
    pub fn kind(&self) -> OpKind {
        match self.role() {
            Role::ExportCall | Role::OnExportCall => OpKind::Sdk,
            Role::Host => OpKind::Host,
            Role::Fixture => OpKind::Fixture,
            Role::Gate => OpKind::Gate,
            Role::Expect => OpKind::Expect,
        }
    }

    /// The id this op gives its outcome, when it has one.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match self {
            Op::Open { id, .. }
            | Op::OpenClient { id, .. }
            | Op::Call { id, .. }
            | Op::CallConcurrent { id, .. }
            | Op::CallEach { id, .. }
            | Op::CallUntilRefused { id, .. }
            | Op::Sync { id, .. }
            | Op::ListOpen { id, .. }
            | Op::ListNext { id, .. }
            | Op::ListFirstPage { id, .. }
            | Op::ListSpan { id, .. }
            | Op::Walk { id, .. }
            | Op::BatchOpen { id, .. }
            | Op::BatchRead { id, .. }
            | Op::WatchOpen { id, .. }
            | Op::WatchNext { id, .. }
            | Op::WatchCollect { id, .. }
            | Op::ObjectOpen { id, .. }
            | Op::ObjectCall { id, .. }
            | Op::ObjectStream { id, .. }
            | Op::ObjectSub { id, .. }
            | Op::ObjectPass { id, .. }
            | Op::CatalogRender { id, .. }
            | Op::CatalogChunks { id }
            | Op::HostRemember { id, .. }
            | Op::BrowserOpen { id, .. }
            | Op::BrowserOpenBff { id, .. }
            | Op::BrowserOpenNaming { id, .. }
            | Op::BrowserRecall { id, .. }
            | Op::BrowserDraft { id, .. }
            | Op::BrowserOpenSession { id, .. }
            | Op::BrowserWhoAmI { id, .. }
            | Op::Spawn { id, .. }
            | Op::Join { id, .. } => Some(id),
            _ => None,
        }
    }

    /// The facet of the fleet members file a fleet op renders with: the op
    /// needs the row `fleet.<facet>` of every target. `None` for any other op.
    #[must_use]
    pub fn fleet_facet(&self) -> Option<&'static str> {
        match self {
            Op::FleetBare => Some("bare"),
            _ => None,
        }
    }

    /// The facet of the host-capability members file a host op renders with:
    /// the op needs the row `host.<facet>` of every target. `None` for any
    /// other op.
    #[must_use]
    pub fn host_facet(&self) -> Option<&'static str> {
        match self {
            Op::HostRemember { .. } => Some("remember"),
            Op::HostBare => Some("bare"),
            _ => None,
        }
    }

    /// The facet of the browser-host members file a browser op renders with:
    /// the op needs the row `browser.<facet>` of the target. `None` for an op
    /// the members file has no row for: the lane host's own ops, an open that
    /// passes no `hostIo`, and the opens whose session the browser entry
    /// builds or refuses.
    #[must_use]
    pub fn browser_facet(&self) -> Option<&'static str> {
        match self {
            Op::BrowserOpen {
                in_memory_store, ..
            } if *in_memory_store => Some("host_io"),
            Op::BrowserRecall { .. } => Some("recall"),
            Op::BrowserRememberDraft { .. } => Some("remember_draft"),
            Op::BrowserDraft { .. } => Some("draft"),
            Op::BrowserOpenSession { .. } => Some("open_session"),
            Op::BrowserWhoAmI { .. } => Some("who_am_i"),
            _ => None,
        }
    }

    /// The facet of the catalog members file a catalog op renders with: the op
    /// needs the row `catalog.<facet>` of every target. `catalog.chunks` reads
    /// what the lane's own hook recorded and needs no member, so it has none.
    #[must_use]
    pub fn catalog_facet(&self) -> Option<&'static str> {
        match self {
            Op::CatalogRender { .. } => Some("render"),
            Op::CatalogLoad { .. } => Some("load"),
            _ => None,
        }
    }

    /// The facet of the object members file an object op renders with: the op
    /// needs the row `object.<facet>` of every target (`<target>."object.<facet>"`).
    /// `None` for an op that is no object op.
    #[must_use]
    pub fn object_facet(&self) -> Option<&'static str> {
        match self {
            Op::ObjectOpen { .. } => Some("open_view"),
            Op::ObjectCall { method, .. } if OBJECT_ASYNC_METHODS.contains(&method.as_str()) => {
                Some("async_method")
            }
            Op::ObjectCall { .. } => Some("sync_method"),
            Op::ObjectStream { objects, .. } if objects.is_empty() => Some("stream_method"),
            Op::ObjectStream { .. } => Some("stream_pass"),
            Op::ObjectSub { .. } => Some("sub_object"),
            Op::ObjectPass { .. } => Some("pass"),
            Op::ObjectRelease { .. } => Some("release"),
            Op::ObjectCollect => Some("collect"),
            _ => None,
        }
    }
}

/// One step of a scenario: the author's text and what it lowers to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepProgram {
    /// The step text, without its keyword.
    pub text: String,
    /// The runner of the step.
    pub kind: Kind,
    /// The ordinal, within its scenario, of the When block the step belongs
    /// to: a `When` step and the `And`/`But` steps up to the next
    /// `Given`/`Then`/`When`. `None` outside a When block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_block: Option<usize>,
    /// The ops, in order.
    pub ops: Vec<Op>,
}

impl Op {
    /// How many export calls the op is to the caller. A construction weighs
    /// one here and counts only when it is alone in its block, see
    /// [`call_flags`]; a spawned op weighs what it spawns.
    #[must_use]
    pub fn call_weight(&self) -> u8 {
        match self {
            Op::Spawn { run, .. } => run.call_weight(),
            _ => u8::from(self.role() == Role::ExportCall),
        }
    }

    /// The part the op plays in a scenario. Every op is named, so a new one
    /// does not compile until it is classified.
    fn role(&self) -> Role {
        match self {
            Op::Open { .. }
            | Op::OpenClient { .. }
            | Op::Call { .. }
            | Op::CallConcurrent { .. }
            | Op::CallEach { .. }
            | Op::CallUntilRefused { .. }
            | Op::Sync { .. }
            | Op::ListOpen { .. }
            | Op::ListNext { .. }
            | Op::ListFirstPage { .. }
            | Op::ListCancel { .. }
            | Op::Walk { .. }
            | Op::BatchOpen { .. }
            | Op::BatchRead { .. }
            | Op::WatchOpen { .. }
            | Op::WatchNext { .. }
            | Op::WatchCollect { .. }
            | Op::ObjectOpen { .. }
            | Op::ObjectCall { .. }
            | Op::ObjectStream { .. }
            | Op::ObjectSub { .. }
            | Op::ObjectPass { .. }
            | Op::ObjectRelease { .. }
            | Op::CatalogRender { .. }
            | Op::CatalogLoad { .. }
            | Op::HostRemember { .. }
            | Op::BrowserOpen { .. }
            | Op::BrowserOpenBff { .. }
            | Op::BrowserOpenNaming { .. }
            | Op::BrowserRecall { .. }
            | Op::BrowserRememberDraft { .. }
            | Op::BrowserDraft { .. }
            | Op::BrowserOpenSession { .. }
            | Op::BrowserWhoAmI { .. }
            | Op::Spawn { .. } => Role::ExportCall,
            Op::ListSpan { .. }
            | Op::Release { .. }
            | Op::ObjectCollect
            | Op::CallAbort { .. }
            | Op::Wait { .. }
            | Op::Join { .. }
            | Op::ListWithPrefetch { .. }
            | Op::ListResumeAt { .. }
            | Op::CatalogChunks { .. } => Role::OnExportCall,
            Op::HostCaller { .. }
            | Op::HostAnonymous
            | Op::FleetBare
            | Op::HostBare
            | Op::BrowserTab { .. }
            | Op::BrowserIn { .. }
            | Op::BrowserExpect { .. }
            | Op::HostSource { .. }
            | Op::HostTrace { .. }
            | Op::HostBaggage { .. }
            | Op::HostTracer { .. }
            | Op::HostForget
            | Op::HostFault { .. } => Role::Host,
            Op::Fixture { .. } => Role::Fixture,
            Op::GateHold { .. } | Op::GateAwaitHeld | Op::GateRelease | Op::GateSettle { .. } => {
                Role::Gate
            }
            Op::ExpectValue { .. }
            | Op::ExpectValues { .. }
            | Op::ExpectStatic { .. }
            | Op::ExpectPages { .. }
            | Op::ExpectItems { .. }
            | Op::ExpectPage { .. }
            | Op::ExpectFromCache { .. }
            | Op::ExpectOver { .. }
            | Op::ExpectTicks { .. }
            | Op::ExpectBatch { .. }
            | Op::ExpectError { .. }
            | Op::ExpectNoError { .. }
            | Op::ExpectSpan { .. }
            | Op::ExpectHost { .. }
            | Op::ExpectTracer { .. }
            | Op::ExpectSpansOmit { .. }
            | Op::ExpectCache { .. }
            | Op::ExpectSurface { .. } => Role::Expect,
        }
    }

    /// Whether the op is a construction of the SDK.
    fn constructs(&self) -> bool {
        matches!(
            self,
            Op::Open { .. }
                | Op::OpenClient { .. }
                | Op::BrowserOpen { .. }
                | Op::BrowserOpenBff { .. }
                | Op::BrowserOpenNaming { .. }
        )
    }

    /// The lazy handle the op reads, when it reads one.
    fn reads(&self) -> Option<&str> {
        match self {
            Op::Spawn { run, .. } => run.reads(),
            Op::ListNext { of, .. }
            | Op::ListFirstPage { of, .. }
            | Op::ListCancel { of }
            | Op::Walk { of, .. }
            | Op::BatchRead { of, .. }
            | Op::WatchNext { of, .. }
            | Op::WatchCollect { of, .. } => Some(of),
            _ => None,
        }
    }
}

/// For each op of a scenario, given with the When block of its step, whether it
/// is the export call its block counts. Ops outside a When block never are. A
/// read of a lazy handle opened in the same block is part of that opening, and
/// a construction counts only when nothing else in its block does.
#[must_use]
pub fn call_flags(ops: &[(Option<usize>, &Op)]) -> Vec<bool> {
    let mut flags: Vec<bool> = ops
        .iter()
        .enumerate()
        .map(|(at, (block, op))| {
            let chained = op.reads().is_some_and(|of| {
                ops[..at].iter().any(|(opened_in, opener)| {
                    opened_in == block
                        && matches!(
                            opener,
                            Op::ListOpen { .. } | Op::BatchOpen { .. } | Op::WatchOpen { .. }
                        )
                        && opener.id() == Some(of)
                })
            });
            block.is_some() && !chained && !op.constructs() && op.call_weight() == 1
        })
        .collect();
    let blocks: std::collections::BTreeSet<usize> = ops.iter().filter_map(|(b, _)| *b).collect();
    for block in blocks {
        let within: Vec<usize> = (0..ops.len())
            .filter(|&at| ops[at].0 == Some(block))
            .collect();
        if within.iter().any(|&at| flags[at]) {
            continue;
        }
        let constructions: Vec<usize> = within
            .into_iter()
            .filter(|&at| ops[at].1.constructs())
            .collect();
        if let [only] = constructions[..] {
            flags[only] = true;
        }
    }
    flags
}

/// One scenario of a feature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioProgram {
    /// The title as a stable identifier.
    pub slug: String,
    /// The scenario title.
    pub title: String,
    /// The line of the `Scenario:` keyword.
    pub line: usize,
    /// The steps.
    pub steps: Vec<StepProgram>,
}

/// A compiled feature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    /// Always [`PROGRAM_SCHEMA`].
    pub schema: String,
    /// The feature file's stem.
    pub feature: String,
    /// The scenarios, in file order.
    pub scenarios: Vec<ScenarioProgram>,
}

impl Program {
    /// The program as canonical JSON: keys sorted, no whitespace.
    ///
    /// # Panics
    /// Never: every type of a program serialises.
    #[must_use]
    pub fn canonical_json(&self) -> String {
        let value = serde_json::to_value(self).expect("a program serialises");
        let mut out = String::new();
        write_canonical(&value, &mut out);
        out
    }

    /// The SHA-256 of the canonical JSON, as lower-case hex.
    #[must_use]
    pub fn sha256(&self) -> String {
        sha256_hex(self.canonical_json().as_bytes())
    }
}

/// The SHA-256 of `bytes`, as lower-case hex.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Writes `value` with its object keys sorted.
pub fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget_call() -> Op {
        Op::Call {
            id: "o1".into(),
            sdk: "o0".into(),
            client: Client::Widgets,
            method: "get_widget".into(),
            args: serde_json::json!({"id": "w1"}),
            trace: None,
        }
    }

    #[test]
    fn a_static_export_names_its_parameters_in_signature_order() {
        assert_eq!(SyncFn::Clamp.params(), ["value", "low", "high"]);
        assert_eq!(SyncFn::EchoFields.params().len(), 8);
        assert_eq!(SyncFn::EchoFields.params()[0], "name");
        assert_eq!(SyncFn::EchoFields.params()[7], "serial");
        assert_eq!(SyncFn::MaxPageSize.params(), [] as [&str; 0]);
        assert_eq!(SyncFn::Doubled.params(), ["value"]);
    }

    #[test]
    fn a_static_export_names_the_rows_of_its_owner_and_itself() {
        assert_eq!(SyncFn::Clamp.rows(), ("sync.owner", "sync.clamp"));
        assert_eq!(
            SyncFn::EchoFields.rows(),
            ("sync.owner", "sync.echo_fields")
        );
        assert_eq!(
            SyncFn::MaxPageSize.rows(),
            ("sync.owner", "sync.max_page_size")
        );
        assert_eq!(SyncFn::Doubled.rows(), ("module.owner", "module.doubled"));
    }

    #[test]
    fn a_list_item_is_judged_by_one_field_of_its_message() {
        let part = list_item("list_widget_parts").unwrap();
        assert_eq!(part.message, "contract.sdk.v1.WidgetPart");
        assert_eq!(
            part.judged(&serde_json::json!({"name": "frame", "kind": "FRAME"})),
            serde_json::json!("frame")
        );
        let number = list_item("list").unwrap();
        assert_eq!(number.judged(&serde_json::json!({"value": 3})), 3);
        assert_eq!(number.judged(&serde_json::json!({})), Value::Null);
        assert!(list_item("get_widget").is_none());
    }

    #[test]
    fn an_op_round_trips_through_its_wire_form() {
        let json = serde_json::to_value(widget_call()).unwrap();
        assert_eq!(json["op"], "call");
        assert_eq!(json["client"], "widgets");
        assert_eq!(serde_json::from_value::<Op>(json).unwrap(), widget_call());
    }

    #[test]
    fn dotted_op_names_and_flattened_modes_round_trip() {
        let op = Op::HostSource {
            mode: SourceMode::RefreshTo {
                subject: "bob".into(),
                org: "acme".into(),
            },
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(json["op"], "host.source");
        assert_eq!(json["mode"], "refresh_to");
        assert_eq!(serde_json::from_value::<Op>(json).unwrap(), op);
    }

    #[test]
    fn a_call_per_entry_names_each_entry_and_is_an_sdk_op() {
        let op = Op::CallEach {
            id: "o2".into(),
            sdk: "o0".into(),
            client: Client::Widgets,
            method: "get_widget".into(),
            each: vec![
                serde_json::json!({"id": "w1"}),
                serde_json::json!({"id": "w2"}),
            ],
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(json["op"], "call.each");
        assert_eq!(json["each"][1]["id"], "w2");
        assert_eq!(serde_json::from_value::<Op>(json).unwrap(), op);
        assert_eq!((op.kind(), op.id()), (OpKind::Sdk, Some("o2")));
    }

    #[test]
    fn the_order_of_the_values_is_left_out_when_it_is_not_judged() {
        let judged = |in_order: Vec<Value>| Op::ExpectValues {
            of: "o2".into(),
            each: serde_json::json!({}),
            answered: None,
            in_order,
        };
        let plain = serde_json::to_value(judged(Vec::new())).unwrap();
        assert!(plain.get("in_order").is_none());
        assert_eq!(
            serde_json::from_value::<Op>(plain).unwrap(),
            judged(Vec::new())
        );
        let ordered = judged(vec![serde_json::json!({"id": "w1"})]);
        let json = serde_json::to_value(&ordered).unwrap();
        assert_eq!(json["in_order"][0]["id"], "w1");
        assert_eq!(serde_json::from_value::<Op>(json).unwrap(), ordered);
    }

    #[test]
    fn an_error_expectation_keeps_only_the_fields_it_checks() {
        let op = Op::ExpectError {
            of: "o3".into(),
            check: ErrorExpect {
                code: Some("CANCELED".into()),
                ..ErrorExpect::default()
            },
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(json["code"], "CANCELED");
        assert!(json.get("platform").is_none());
        assert_eq!(serde_json::from_value::<Op>(json).unwrap(), op);
    }

    #[test]
    fn kinds_follow_the_vocabulary() {
        assert_eq!(widget_call().kind(), OpKind::Sdk);
        assert_eq!(Op::GateAwaitHeld.kind(), OpKind::Gate);
        let abort = Op::CallAbort { of: "p".to_owned() };
        assert_eq!(abort.kind(), OpKind::Sdk);
        assert_eq!(abort.id(), None);
        let json = serde_json::json!({"op": "call.abort", "of": "p"});
        assert_eq!(serde_json::to_value(&abort).unwrap(), json);
        assert_eq!(serde_json::from_value::<Op>(json).unwrap(), abort);
        assert_eq!(Op::HostAnonymous.kind(), OpKind::Host);
        assert_eq!(Op::Fixture { json: Value::Null }.kind(), OpKind::Fixture);
        assert_eq!(Op::ExpectNoError { of: "o1".into() }.kind(), OpKind::Expect);
        assert_eq!(widget_call().id(), Some("o1"));
        assert_eq!(Op::GateRelease.id(), None);
    }

    fn object_ops() -> Vec<(Op, &'static str, Option<&'static str>)> {
        vec![
            (
                Op::ObjectOpen {
                    id: "v1".into(),
                    sdk: "o0".into(),
                    client: Client::Widgets,
                    method: "open_view".into(),
                    args: serde_json::json!({"id": "w1"}),
                    trace: None,
                },
                "object.open",
                Some("open_view"),
            ),
            (
                Op::ObjectCall {
                    id: "c1".into(),
                    of: "v1".into(),
                    method: "name".into(),
                    args: serde_json::json!({}),
                },
                "object.call",
                Some("sync_method"),
            ),
            (
                Op::ObjectCall {
                    id: "c2".into(),
                    of: "v1".into(),
                    method: "reload".into(),
                    args: serde_json::json!({}),
                },
                "object.call",
                Some("async_method"),
            ),
            (
                Op::ObjectStream {
                    id: "w1".into(),
                    of: "v1".into(),
                    objects: Vec::new(),
                    method: "watch".into(),
                    args: serde_json::json!({"ticks": 3}),
                },
                "object.stream",
                Some("stream_method"),
            ),
            (
                Op::ObjectStream {
                    id: "w2".into(),
                    of: "sdk".into(),
                    objects: vec!["v1".into()],
                    method: "watch_view".into(),
                    args: serde_json::json!({"ticks": 3}),
                },
                "object.stream",
                Some("stream_pass"),
            ),
            (
                Op::ObjectSub {
                    id: "s1".into(),
                    of: "v1".into(),
                    method: "label".into(),
                },
                "object.sub",
                Some("sub_object"),
            ),
            (
                Op::ObjectPass {
                    id: "p1".into(),
                    sdk: "o0".into(),
                    client: Client::Widgets,
                    method: "same_widget".into(),
                    of: vec!["v1".into(), "v2".into()],
                },
                "object.pass",
                Some("pass"),
            ),
            (
                Op::ObjectRelease { of: "v1".into() },
                "object.release",
                Some("release"),
            ),
            (Op::ObjectCollect, "object.collect", Some("collect")),
        ]
    }

    #[test]
    fn an_object_op_round_trips_and_names_the_members_facet_it_renders_with() {
        for (op, name, facet) in object_ops() {
            let json = serde_json::to_value(&op).unwrap();
            assert_eq!(json["op"], name);
            assert_eq!(serde_json::from_value::<Op>(json).unwrap(), op);
            assert_eq!(op.kind(), OpKind::Sdk, "{name}");
            assert_eq!(op.object_facet(), facet, "{name}");
        }
        assert_eq!(widget_call().object_facet(), None);
        assert_eq!(Op::ObjectCollect.id(), None);
        assert_eq!(Op::ObjectRelease { of: "v1".into() }.id(), None);
        assert_eq!(object_ops()[1].0.id(), Some("c1"));
        assert_eq!(object_ops()[6].0.id(), Some("p1"));
    }

    #[test]
    fn a_catalog_op_round_trips_and_names_the_members_facet_it_renders_with() {
        let render = Op::CatalogRender {
            id: "r1".into(),
            of: "o1".into(),
            locale: "fr-CA".into(),
            time_zone: Some("Asia/Tokyo".into()),
        };
        let plain = Op::CatalogRender {
            id: "r2".into(),
            of: "o1".into(),
            locale: "en".into(),
            time_zone: None,
        };
        let load = Op::CatalogLoad {
            locale: "de".into(),
        };
        let chunks = Op::CatalogChunks { id: "k1".into() };
        for (op, name, facet, id) in [
            (&render, "catalog.render", Some("render"), Some("r1")),
            (&plain, "catalog.render", Some("render"), Some("r2")),
            (&load, "catalog.load", Some("load"), None),
            (&chunks, "catalog.chunks", None, Some("k1")),
        ] {
            let json = serde_json::to_value(op).unwrap();
            assert_eq!(json["op"], name);
            assert_eq!(&serde_json::from_value::<Op>(json).unwrap(), op);
            assert_eq!(op.kind(), OpKind::Sdk, "{name}");
            assert_eq!(op.catalog_facet(), facet, "{name}");
            assert_eq!(op.id(), id, "{name}");
        }
        assert_eq!(
            serde_json::to_value(&render).unwrap()["time_zone"],
            "Asia/Tokyo"
        );
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("time_zone")
                .is_none()
        );
        assert_eq!(widget_call().catalog_facet(), None);
        assert_eq!(render.head().unwrap().outcome(), Some("r1"));
        assert_eq!(load.head().unwrap().outcome(), None);
    }

    #[test]
    fn an_object_op_that_takes_several_objects_still_has_a_head() {
        let (pass, ..) = object_ops().remove(6);
        let head = pass.head().unwrap();
        assert_eq!(head.op, "object.pass");
        assert_eq!(head.outcome(), Some("p1"));
        assert_eq!(head.of.as_deref(), Some("v1"));
        let release = Op::ObjectRelease { of: "v1".into() }.head().unwrap();
        assert_eq!(release.outcome(), Some("v1"));
        assert_eq!(Op::ObjectCollect.head().unwrap().outcome(), None);
    }

    #[test]
    fn a_trace_on_an_object_open_is_kept_and_an_absent_one_is_left_out() {
        let op = Op::ObjectOpen {
            id: "v1".into(),
            sdk: "o0".into(),
            client: Client::Widgets,
            method: "open_view".into(),
            args: serde_json::json!({"id": "w1"}),
            trace: Some("00-a-b-01".into()),
        };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(json["trace"], "00-a-b-01");
        assert!(
            serde_json::to_value(&object_ops()[0].0)
                .unwrap()
                .get("trace")
                .is_none()
        );
    }

    #[test]
    fn a_host_capability_op_round_trips_and_names_its_members_facet() {
        let remember = Op::HostRemember {
            id: "o1".into(),
            sdk: "s".into(),
            widget: "w1".into(),
        };
        for (op, name, facet) in [
            (remember, "host.remember", Some("remember")),
            (Op::HostBare, "host.bare", Some("bare")),
        ] {
            let json = serde_json::to_value(&op).expect("serialises");
            assert_eq!(json["op"], name);
            assert_eq!(serde_json::from_value::<Op>(json).expect("parses"), op);
            assert_eq!(op.host_facet(), facet, "{name}");
            assert_eq!(op.object_facet(), None);
        }
        assert_eq!(widget_call().host_facet(), None);
        assert_eq!(widget_call().browser_facet(), None);
    }

    #[test]
    fn host_capability_ops_are_run_by_the_runner_their_kind_names() {
        let remember = Op::HostRemember {
            id: "o1".into(),
            sdk: "s".into(),
            widget: "w1".into(),
        };
        assert_eq!(remember.kind(), OpKind::Sdk);
        assert_eq!(remember.id(), Some("o1"));
        assert_eq!(Op::HostBare.kind(), OpKind::Host);
        assert_eq!(Op::HostBare.id(), None);
    }

    /// An op, its wire name, the facet it renders with, its kind and its id.
    type BrowserCase = (
        Op,
        &'static str,
        Option<&'static str>,
        OpKind,
        Option<&'static str>,
    );

    fn assert_browser_cases(cases: impl IntoIterator<Item = BrowserCase>) {
        for (op, name, facet, kind, id) in cases {
            let json = serde_json::to_value(&op).expect("serialises");
            assert_eq!(json["op"], name);
            assert_eq!(serde_json::from_value::<Op>(json).expect("parses"), op);
            assert_eq!(op.browser_facet(), facet, "{name}");
            assert_eq!(op.kind(), kind, "{name}");
            assert_eq!(op.id(), id, "{name}");
            assert_eq!(op.host_facet(), None);
        }
    }

    #[test]
    fn a_browser_open_or_host_op_round_trips_and_names_its_facet() {
        let open = |in_memory_store| Op::BrowserOpen {
            id: "o1".into(),
            tab: "A".into(),
            base: BrowserBase::None,
            in_memory_store,
        };
        let tab = Op::BrowserTab {
            tab: "B".into(),
            action: TabAction::Freeze,
        };
        let claim = Op::BrowserExpect {
            claim: BrowserClaim::Served {
                origin: BrowserOrigin::Second,
                count: 0,
            },
        };
        assert_browser_cases([
            (open(false), "browser.open", None, OpKind::Sdk, Some("o1")),
            (
                Op::BrowserOpenBff {
                    id: "o6".into(),
                    tab: "A".into(),
                },
                "browser.open_bff",
                None,
                OpKind::Sdk,
                Some("o6"),
            ),
            (
                Op::BrowserOpenNaming {
                    id: "o7".into(),
                    tab: "A".into(),
                    member: HostSessionMember::ClientIdentity,
                },
                "browser.open_naming",
                None,
                OpKind::Sdk,
                Some("o7"),
            ),
            (
                open(true),
                "browser.open",
                Some("host_io"),
                OpKind::Sdk,
                Some("o1"),
            ),
            (tab, "browser.tab", None, OpKind::Host, None),
            (
                Op::BrowserIn { tab: "A".into() },
                "browser.in",
                None,
                OpKind::Host,
                None,
            ),
            (claim, "browser.expect", None, OpKind::Host, None),
        ]);
    }

    #[test]
    fn a_browser_sdk_op_round_trips_and_names_the_members_facet_it_renders_with() {
        assert_browser_cases([
            (
                Op::BrowserRecall {
                    id: "o2".into(),
                    sdk: "s".into(),
                    widget: "w1".into(),
                },
                "browser.recall",
                Some("recall"),
                OpKind::Sdk,
                Some("o2"),
            ),
            (
                Op::BrowserRememberDraft {
                    sdk: "s".into(),
                    text: "hello".into(),
                },
                "browser.remember_draft",
                Some("remember_draft"),
                OpKind::Sdk,
                None,
            ),
            (
                Op::BrowserDraft {
                    id: "o3".into(),
                    sdk: "s".into(),
                },
                "browser.draft",
                Some("draft"),
                OpKind::Sdk,
                Some("o3"),
            ),
            (
                Op::BrowserOpenSession {
                    id: "o4".into(),
                    sdk: "s".into(),
                },
                "browser.open_session",
                Some("open_session"),
                OpKind::Sdk,
                Some("o4"),
            ),
            (
                Op::BrowserWhoAmI {
                    id: "o5".into(),
                    sdk: "s".into(),
                },
                "browser.who_am_i",
                Some("who_am_i"),
                OpKind::Sdk,
                Some("o5"),
            ),
        ]);
    }

    #[test]
    fn every_browser_claim_round_trips() {
        for claim in [
            BrowserClaim::Served {
                origin: BrowserOrigin::Page,
                count: 1,
            },
            BrowserClaim::LatestHeader {
                name: "Authorization".into(),
                present: false,
            },
            BrowserClaim::LatestHeaderEnds {
                name: "x-client-sdk".into(),
                suffix: ";runtime=browser".into(),
            },
            BrowserClaim::LatestAnonymous,
            BrowserClaim::SameSession {
                of: "o2".into(),
                opened: "o1".into(),
            },
            BrowserClaim::NoStoredKey,
            BrowserClaim::Notices {
                tab: "A".into(),
                times: 1,
            },
            BrowserClaim::NoOldCsrf { tab: "B".into() },
        ] {
            let json = serde_json::to_value(&claim).expect("serialises");
            assert_eq!(
                serde_json::from_value::<BrowserClaim>(json).expect("parses"),
                claim
            );
        }
        for base in ["none", "page", "second", "public"] {
            let parsed: BrowserBase =
                serde_json::from_value(serde_json::json!(base)).expect("a base");
            assert_eq!(
                serde_json::to_value(parsed).expect("serialises"),
                serde_json::json!(base)
            );
        }
        for action in ["open", "reload", "freeze", "activate"] {
            let parsed: TabAction =
                serde_json::from_value(serde_json::json!(action)).expect("an action");
            assert_eq!(
                serde_json::to_value(parsed).expect("serialises"),
                serde_json::json!(action)
            );
        }
    }

    #[test]
    fn the_hash_is_independent_of_key_order_and_changes_with_content() {
        let step = |text: &str| StepProgram {
            when_block: None,
            text: text.into(),
            kind: Kind::Sdk,
            ops: vec![widget_call()],
        };
        let program = |text: &str| Program {
            schema: PROGRAM_SCHEMA.into(),
            feature: "f".into(),
            scenarios: vec![ScenarioProgram {
                slug: "s".into(),
                title: "S".into(),
                line: 1,
                steps: vec![step(text)],
            }],
        };
        assert_eq!(program("a").sha256(), program("a").sha256());
        assert_ne!(program("a").sha256(), program("b").sha256());
        let mut out = String::new();
        write_canonical(
            &serde_json::json!({"b": 1, "a": [2, {"d": 1, "c": 2}]}),
            &mut out,
        );
        assert_eq!(out, r#"{"a":[2,{"c":2,"d":1}],"b":1}"#);
        assert_eq!(program("a").sha256().len(), 64);
    }
}

#[cfg(test)]
mod call_census_tests {
    use super::*;

    fn open() -> Op {
        Op::Open {
            id: "o1".into(),
            base: Base::Server,
            default_page_size: None,
        }
    }

    fn batch() -> Op {
        Op::BatchOpen {
            id: "o2".into(),
            sdk: "o1".into(),
            ids: vec!["w1".into()],
        }
    }

    fn read() -> Op {
        Op::BatchRead {
            id: "o3".into(),
            of: "o2".into(),
        }
    }

    fn flags(ops: &[(Option<usize>, Op)]) -> Vec<bool> {
        let ops: Vec<(Option<usize>, &Op)> = ops.iter().map(|(b, op)| (*b, op)).collect();
        call_flags(&ops)
    }

    #[test]
    fn a_read_of_a_handle_opened_in_the_block_is_part_of_the_opening() {
        let spawned = Op::Spawn {
            id: "o3".into(),
            run: Box::new(read()),
        };
        assert_eq!(
            flags(&[(Some(0), open()), (Some(0), batch()), (Some(0), spawned)]),
            [false, true, false]
        );
        assert_eq!(flags(&[(None, batch()), (Some(0), read())]), [false, true]);
    }

    #[test]
    fn a_construction_counts_only_when_it_is_alone_in_its_block() {
        assert_eq!(flags(&[(Some(0), open())]), [true]);
        assert_eq!(
            flags(&[(Some(0), open()), (Some(0), open())]),
            [false, false]
        );
        assert_eq!(flags(&[(None, open())]), [false]);
    }
}

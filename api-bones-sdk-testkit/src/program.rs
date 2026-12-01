// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The program a feature compiles to: `bones.sdk.program.v1`.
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
pub const PROGRAM_SCHEMA: &str = "bones.sdk.program.v1";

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

/// The server address an SDK is opened against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Base {
    /// The fixture's address.
    Server,
    /// Another address of the same fixture.
    Alt,
    /// No address at all.
    None,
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
        }
    }
}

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
    /// The refusal is the unauthenticated one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unauthenticated: Option<bool>,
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
    /// Starts an op without waiting for it.
    #[serde(rename = "spawn")]
    Spawn {
        /// The pending outcome.
        id: OpId,
        /// The op.
        run: Box<Op>,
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
    /// A stream or call took longer than this to finish.
    #[serde(rename = "expect.elapsed")]
    ExpectElapsed {
        /// The outcome judged.
        of: OpId,
        /// The least time it took, in milliseconds.
        over_ms: u64,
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
    /// The id of the outcome the op reads or judges.
    #[serde(default)]
    pub of: Option<OpId>,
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

impl Op {
    /// The op's name and the outcomes it touches.
    ///
    /// # Errors
    /// When the op does not serialise.
    pub fn head(&self) -> serde_json::Result<OpHead> {
        serde_json::to_value(self).and_then(serde_json::from_value)
    }

    /// What the op is, for evidence and for the validator.
    #[must_use]
    pub fn kind(&self) -> OpKind {
        match self {
            Op::Open { .. }
            | Op::Call { .. }
            | Op::CallConcurrent { .. }
            | Op::Sync { .. }
            | Op::ListOpen { .. }
            | Op::ListNext { .. }
            | Op::ListFirstPage { .. }
            | Op::ListWithPrefetch { .. }
            | Op::ListCancel { .. }
            | Op::ListSpan { .. }
            | Op::Walk { .. }
            | Op::BatchOpen { .. }
            | Op::BatchRead { .. }
            | Op::WatchOpen { .. }
            | Op::WatchNext { .. }
            | Op::WatchCollect { .. }
            | Op::Spawn { .. }
            | Op::Join { .. }
            | Op::Release { .. }
            | Op::Wait { .. } => OpKind::Sdk,
            Op::HostCaller { .. }
            | Op::HostAnonymous
            | Op::HostSource { .. }
            | Op::HostTrace { .. }
            | Op::HostTracer { .. }
            | Op::HostForget
            | Op::HostFault { .. } => OpKind::Host,
            Op::Fixture { .. } => OpKind::Fixture,
            Op::GateHold { .. } | Op::GateAwaitHeld | Op::GateRelease | Op::GateSettle { .. } => {
                OpKind::Gate
            }
            _ => OpKind::Expect,
        }
    }

    /// The id this op gives its outcome, when it has one.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match self {
            Op::Open { id, .. }
            | Op::Call { id, .. }
            | Op::CallConcurrent { id, .. }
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
            | Op::Spawn { id, .. }
            | Op::Join { id, .. } => Some(id),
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
    /// The ops, in order.
    pub ops: Vec<Op>,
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
        assert_eq!(Op::HostAnonymous.kind(), OpKind::Host);
        assert_eq!(Op::Fixture { json: Value::Null }.kind(), OpKind::Fixture);
        assert_eq!(Op::ExpectNoError { of: "o1".into() }.kind(), OpKind::Expect);
        assert_eq!(widget_call().id(), Some("o1"));
        assert_eq!(Op::GateRelease.id(), None);
    }

    #[test]
    fn the_hash_is_independent_of_key_order_and_changes_with_content() {
        let step = |text: &str| StepProgram {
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

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The members of the sdk-call surface, per target: what an emitter may name.
//!
//! `docs/sdkspec-sdk-call.members.toml` is the one place a native member name
//! is written. A row is `locked` (it names the member and the `SDKSpec` cell it
//! was read from) or `owed` (an amendment and a tracking issue are still
//! open). An emitter renders locked rows and nothing else: an op that needs an
//! owed or a missing row is `unsupported`, which is red, never skipped.
//!
//! [`required_rows`] says which rows an op needs; the golden outcome of the op
//! decides the rows its projection needs (a page, a
//! refusal of a class).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, anyhow, bail, ensure};
use api_bones_sdk_testkit::program::{By, Op};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The schema of the members file.
pub(crate) const MEMBERS_SCHEMA: &str = "bones.sdk.members.v1";

/// The surface the members file belongs to.
pub(crate) const SURFACE: &str = "sdk-call";

/// The surface of the object members file, which carries only `object.*` rows.
pub(crate) const OBJECT_SURFACE: &str = "sdk-object";

/// The surface of the fleet members file, which carries only `fleet.*` rows.
pub(crate) const FLEET_SURFACE: &str = "sdk-fleet-identity";

/// The surface of the host-capability members file, which carries only
/// `host.*` and `browser.*` rows.
pub(crate) const HOST_SURFACE: &str = "sdk-host-capability";

/// The surface of the catalog members file, which carries only `catalog.*`
/// rows.
pub(crate) const CATALOG_SURFACE: &str = "sdk-error-catalogs";

/// The surface of the client-module members file, which carries only
/// `module.*` rows.
pub(crate) const MODULE_SURFACE: &str = "sdk-client-module";

/// The row a refused host fault asks for; no target has it, on purpose.
const FAULT_ROW: &str = "host.fault";

/// Every row key a target may carry. A key outside this list is a defect of the
/// file, not a member nobody uses.
const KNOWN_ROWS: &[&str] = &[
    "open",
    "open.options",
    "open.default_page_size",
    "open.widgets",
    "open.numbers",
    "open.events",
    "open.before_init",
    "client.numbers",
    "client.widgets",
    "client.events",
    "call.get_widget",
    "list.list",
    "list.list_widget_parts",
    "batch.batch_get_widgets",
    "watch.watch",
    "sync.clamp",
    "sync.echo_fields",
    "sync.max_page_size",
    "sync.owner",
    "module.doubled",
    "module.owner",
    "arg.page_size",
    "arg.prefetch",
    "arg.trace",
    "trace.type",
    "trace.traceparent",
    "trace.tracestate",
    "trace.baggage",
    "list_call.next",
    "list_call.first_page",
    "list_call.with_prefetch",
    "list_call.resume_at",
    "list_call.cancel",
    "list_call.close",
    "list_call.span",
    "list_call.pages",
    "list_call.items",
    "page.items",
    "page.revision",
    "page.total",
    "page.from_cache",
    "page.has_next",
    "total.value",
    "total.kind",
    "batch_item.ok",
    "batch_item.error",
    "error.call",
    "error.list_failed",
    "error.undecodable",
    "error.detail",
    "error.format",
    "formatted.text",
    "formatted.hint",
    "idiom.unary",
    "idiom.walk_pages",
    "idiom.walk_items",
    "idiom.leave",
    "idiom.scoped_close",
    "idiom.stream_next",
    "idiom.stream_collect",
    "idiom.concurrent",
    "idiom.spawn",
    "idiom.join",
    "idiom.gc",
    "idiom.wait",
    "object.type",
    "object.open_view",
    "object.sync_method",
    "object.async_method",
    "object.stream_method",
    "object.stream_pass",
    "object.sub_object",
    "object.pass",
    "object.release",
    "object.collect",
    "fleet.bare",
    "host.remember",
    "host.bare",
    "browser.recall",
    "browser.remember_draft",
    "browser.draft",
    "browser.open_session",
    "browser.who_am_i",
    "browser.host_io",
    "catalog.render",
    "catalog.load",
    "catalog.not_loaded",
];

/// One row of the file as written.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRow {
    member: Option<String>,
    sig: Option<String>,
    src: Option<String>,
    owed: Option<String>,
    issue: Option<u32>,
    proposed: Option<String>,
    gap: Option<String>,
}

/// A language-neutral member the Gherkin names by its Rust name.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SurfaceMember {
    /// The row each target renders it with.
    pub row: String,
    /// `sync`, `suspend`, `list`, `batch` or `stream`.
    pub kind: String,
    /// Where the `SDKSpec` says so.
    pub sig: String,
    /// The `SDKSpec` section.
    pub src: String,
}

/// An amendment that has not landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Owed {
    /// The amendment: `A3`, `D4`, `A2`.
    pub amendment: String,
    /// The tracking issue.
    pub issue: u32,
    /// What the amendment proposes; no emitter reads it.
    pub proposed: String,
    /// What the `SDKSpec` lacks.
    pub gap: String,
}

/// What a target says about one row key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cell {
    /// The member, locked by the `SDKSpec`.
    Locked {
        /// The native spelling.
        member: String,
        /// The `SDKSpec` text it occurs in.
        sig: String,
        /// The `SDKSpec` section.
        src: String,
    },
    /// An amendment is owed.
    Owed(Owed),
    /// The target has no such row.
    Missing,
}

#[derive(Debug, Deserialize)]
struct RawFile {
    schema: String,
    surface: String,
    targets: Vec<String>,
    #[serde(default)]
    surface_member: BTreeMap<String, SurfaceMember>,
    #[serde(flatten)]
    rest: BTreeMap<String, Value>,
}

/// The members of every target.
#[derive(Debug, Clone)]
pub(crate) struct Members {
    targets: BTreeMap<String, BTreeMap<String, Cell>>,
    surface: BTreeMap<String, SurfaceMember>,
}

impl Members {
    /// Whether `text` is the members file of the sdk-call surface, the one that
    /// names the native members a suite renders.
    pub(crate) fn is_native_surface(text: &str) -> bool {
        text.lines()
            .map(str::trim)
            .take_while(|line| !line.starts_with('['))
            .any(|line| line.replace(' ', "") == format!("surface=\"{SURFACE}\""))
    }

    /// Reads and validates the file at `path`.
    pub(crate) fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("{} is not a members file", path.display()))
    }

    /// Validates `text`.
    ///
    /// # Errors
    /// A foreign schema or surface, a target without a table, a table of a
    /// target the file does not declare, an unknown row key, a row in neither
    /// state or in both, an owed row without a tracking issue, and a surface
    /// member that names an unknown row.
    pub(crate) fn parse(text: &str) -> anyhow::Result<Self> {
        let file: RawFile = toml::from_str(text)?;
        ensure!(
            file.schema == MEMBERS_SCHEMA,
            "schema is `{}`, not `{MEMBERS_SCHEMA}`",
            file.schema
        );
        ensure!(
            file.surface == SURFACE
                || file.surface == OBJECT_SURFACE
                || file.surface == FLEET_SURFACE
                || file.surface == HOST_SURFACE
                || file.surface == CATALOG_SURFACE
                || file.surface == MODULE_SURFACE,
            "surface is `{}`, not `{SURFACE}`, `{OBJECT_SURFACE}`, `{FLEET_SURFACE}`, `{HOST_SURFACE}`, `{CATALOG_SURFACE}` or `{MODULE_SURFACE}`",
            file.surface
        );
        let mut tables: BTreeMap<String, BTreeMap<String, RawRow>> = BTreeMap::new();
        for (name, value) in file.rest {
            if !file.targets.contains(&name) {
                if value.is_object() {
                    bail!("`[{name}]` is a table of a target the file does not declare");
                }
                continue;
            }
            tables.insert(
                name.clone(),
                serde_json::from_value(value)
                    .with_context(|| format!("`[{name}]` holds a malformed row"))?,
            );
        }
        let mut targets = BTreeMap::new();
        for target in &file.targets {
            let rows = tables
                .remove(target)
                .ok_or_else(|| anyhow!("target `{target}` has no table"))?;
            let mut cells = BTreeMap::new();
            for (key, row) in rows {
                ensure!(
                    KNOWN_ROWS.contains(&key.as_str()),
                    "`{target}.{key}` is not a row key"
                );
                let cell = cell_of(&row).with_context(|| format!("row `{target}.{key}`"))?;
                cells.insert(key, cell);
            }
            targets.insert(target.clone(), cells);
        }
        for (name, member) in &file.surface_member {
            ensure!(
                KNOWN_ROWS.contains(&member.row.as_str()),
                "surface member `{name}` names `{}`, which is not a row key",
                member.row
            );
        }
        Ok(Self {
            targets,
            surface: file.surface_member,
        })
    }

    /// Adds the rows of `other`; a row `other` carries replaces one of the same
    /// key, and a target only `other` declares is added.
    pub(crate) fn add(&mut self, other: Self) {
        for (target, cells) in other.targets {
            self.targets.entry(target).or_default().extend(cells);
        }
        self.surface.extend(other.surface);
    }

    /// Drops every row whose key starts with `prefix`, whatever the target.
    pub(crate) fn drop_rows(&mut self, prefix: &str) {
        for cells in self.targets.values_mut() {
            cells.retain(|key, _| !key.starts_with(prefix));
        }
    }

    /// The targets the file declares.
    pub(crate) fn targets(&self) -> impl Iterator<Item = &str> {
        self.targets.keys().map(String::as_str)
    }

    /// What `target` says about `key`.
    pub(crate) fn cell(&self, target: &str, key: &str) -> Cell {
        self.targets
            .get(target)
            .and_then(|rows| rows.get(key))
            .cloned()
            .unwrap_or(Cell::Missing)
    }

    /// The surface member the Gherkin names `name`.
    pub(crate) fn surface_member(&self, name: &str) -> Option<&SurfaceMember> {
        self.surface.get(name)
    }

    /// Adds the rows a call under a caller's baggage needs, for a target that
    /// locks `trace.baggage`: one that passes the baggage with each call.
    pub(crate) fn carry_baggage(&self, target: &str, op: &Op, resolution: &mut Resolution) {
        let call = match op {
            Op::Spawn { run, .. } => run,
            op => op,
        };
        if !matches!(
            call,
            Op::Call { .. }
                | Op::CallConcurrent { .. }
                | Op::CallEach { .. }
                | Op::CallUntilRefused { .. }
                | Op::ListOpen { .. }
                | Op::BatchOpen { .. }
                | Op::WatchOpen { .. }
        ) || !matches!(self.cell(target, "trace.baggage"), Cell::Locked { .. })
        {
            return;
        }
        for key in [
            "arg.trace",
            "trace.type",
            "trace.traceparent",
            "trace.baggage",
        ] {
            if resolution.rows.iter().any(|row| row.key == key) {
                continue;
            }
            if let Cell::Locked { member, .. } = self.cell(target, key) {
                resolution.rows.push(Row {
                    key: key.into(),
                    member,
                });
            }
        }
    }

    /// Resolves what `op` needs of `target`.
    ///
    /// `golden` is the outcome the direct lane recorded for the op, when it has
    /// one; it decides the rows the projection needs. `spawned` is the op a join
    /// waits for.
    ///
    /// # Errors
    /// An expectation that names a surface member the file does not know, or
    /// whose kind is not the member's.
    pub(crate) fn resolve(
        &self,
        target: &str,
        op: &Op,
        golden: Option<&Value>,
        spawned: Option<&Op>,
    ) -> anyhow::Result<Resolution> {
        let mut resolution = Resolution::default();
        for key in rows_joining(self, op, golden, spawned)? {
            if resolution.unsupported.is_some() {
                break;
            }
            match self.cell(target, &key) {
                Cell::Locked { member, .. } => resolution.rows.push(Row { key, member }),
                Cell::Owed(owed) => {
                    resolution.unsupported = Some(Unsupported {
                        reason: format!(
                            "row {target}.\"{key}\" is owed to {} (issue #{}): {}",
                            owed.amendment, owed.issue, owed.gap
                        ),
                        row: key,
                    });
                }
                Cell::Missing => {
                    resolution.unsupported = Some(Unsupported {
                        reason: format!("{target} has no row \"{key}\""),
                        row: key,
                    });
                }
            }
        }
        Ok(resolution)
    }
}

fn cell_of(row: &RawRow) -> anyhow::Result<Cell> {
    let locked = row.member.is_some() || row.sig.is_some() || row.src.is_some();
    let owed =
        row.owed.is_some() || row.issue.is_some() || row.proposed.is_some() || row.gap.is_some();
    match (locked, owed) {
        (true, true) => bail!("is both locked and owed"),
        (false, false) => bail!("is neither locked nor owed"),
        (true, false) => match (&row.member, &row.sig, &row.src) {
            (Some(member), Some(sig), Some(src)) => Ok(Cell::Locked {
                member: member.clone(),
                sig: sig.clone(),
                src: src.clone(),
            }),
            _ => bail!("is locked but lacks `member`, `sig` or `src`"),
        },
        (false, true) => match (&row.owed, row.issue, &row.proposed, &row.gap) {
            (Some(owed), Some(issue), Some(proposed), Some(gap)) => {
                ensure!(issue > 0, "is owed without a tracking issue");
                Ok(Cell::Owed(Owed {
                    amendment: owed.clone(),
                    issue,
                    proposed: proposed.clone(),
                    gap: gap.clone(),
                }))
            }
            (_, None, _, _) => bail!("is owed without a tracking issue"),
            _ => bail!("is owed but lacks `owed`, `proposed` or `gap`"),
        },
    }
}

/// A resolved row of one op.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    /// The row key, `call.get_widget`.
    pub key: String,
    /// The native spelling.
    pub member: String,
}

/// Why an op cannot be rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unsupported {
    /// The first row the op needs and the target cannot give.
    pub row: String,
    /// What the evidence says.
    pub reason: String,
}

/// What `target` gives an op.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Resolution {
    /// The locked rows, in the order the op needs them.
    pub rows: Vec<Row>,
    /// Set when a needed row is owed or missing; the rows after it are not
    /// resolved.
    pub unsupported: Option<Unsupported>,
}

/// The serde tag of a unit-like enum value: `numbers`, `get_widget`.
fn tag<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(text)) => text,
        _ => String::new(),
    }
}

fn push(rows: &mut Vec<String>, key: &str) {
    if !rows.iter().any(|known| known == key) {
        rows.push(key.to_owned());
    }
}

/// Whether the golden outcome carries a refusal, and the classes it names.
fn refusal_classes(golden: &Value, classes: &mut Vec<String>) -> bool {
    match golden {
        Value::Object(map) => {
            let mut found = false;
            if let (Some(Value::String(class)), true) =
                (map.get("class"), map.contains_key("formatted"))
            {
                if !classes.contains(class) {
                    classes.push(class.clone());
                }
                found = true;
            }
            for value in map.values() {
                found |= refusal_classes(value, classes);
            }
            found
        }
        Value::Array(items) => items
            .iter()
            .fold(false, |found, item| refusal_classes(item, classes) | found),
        _ => false,
    }
}

/// Whether the golden outcome carries a page.
fn has_page(golden: &Value) -> bool {
    match golden {
        Value::Object(map) => {
            (map.contains_key("has_next") && map.contains_key("from_cache"))
                || map.values().any(has_page)
        }
        Value::Array(items) => items.iter().any(has_page),
        _ => false,
    }
}

/// Whether the golden outcome carries a refused outcome.
pub(super) fn has_refused_outcome(golden: &Value) -> bool {
    match golden {
        Value::Object(map) => {
            map.get("kind").and_then(Value::as_str) == Some("refused")
                || map.values().any(has_refused_outcome)
        }
        Value::Array(items) => items.iter().any(has_refused_outcome),
        _ => false,
    }
}

/// The rows the projection of one page reads.
fn page_rows(rows: &mut Vec<String>) {
    for key in [
        "page.items",
        "page.has_next",
        "page.from_cache",
        "page.revision",
    ] {
        push(rows, key);
    }
}

/// The rows of the ops that open a client, call it and read a list.
fn call_rows(rows: &mut Vec<String>, op: &Op) {
    match op {
        Op::Open {
            default_page_size, ..
        } => {
            push(rows, "open");
            if default_page_size.is_some() {
                push(rows, "open.options");
                push(rows, "open.default_page_size");
            }
        }
        Op::OpenClient { client, .. } => {
            push(rows, &format!("client.{}", tag(client)));
            push(rows, &format!("open.{}", tag(client)));
        }
        Op::Call {
            client,
            method,
            trace,
            ..
        } => {
            push(rows, "idiom.unary");
            push(rows, &format!("client.{}", tag(client)));
            push(rows, &format!("call.{method}"));
            if trace.is_some() {
                trace_rows(rows);
            }
        }
        Op::CallUntilRefused { client, method, .. } => {
            push(rows, "idiom.unary");
            push(rows, &format!("client.{}", tag(client)));
            push(rows, &format!("call.{method}"));
        }
        Op::CallConcurrent { client, method, .. } | Op::CallEach { client, method, .. } => {
            push(rows, "idiom.unary");
            push(rows, "idiom.concurrent");
            push(rows, &format!("client.{}", tag(client)));
            push(rows, &format!("call.{method}"));
        }
        Op::Sync { function, .. } => {
            let (owner, member) = function.rows();
            push(rows, owner);
            push(rows, member);
        }
        Op::ListOpen {
            client,
            method,
            page_size,
            prefetch,
            trace,
            ..
        } => {
            push(rows, &format!("client.{}", tag(client)));
            push(rows, &format!("list.{method}"));
            if page_size.is_some() {
                push(rows, "arg.page_size");
            }
            if prefetch.is_some() {
                push(rows, "arg.prefetch");
            }
            if trace.is_some() {
                trace_rows(rows);
            }
        }
        Op::ListNext { .. } => {
            push(rows, "list_call.next");
            // The read compares whatever page arrives, whatever was recorded.
            page_rows(rows);
        }
        Op::ListFirstPage { .. } => {
            push(rows, "list_call.first_page");
            page_rows(rows);
        }
        Op::ListWithPrefetch { .. } => push(rows, "list_call.with_prefetch"),
        Op::ListResumeAt { .. } => push(rows, "list_call.resume_at"),
        Op::ListCancel { .. } => push(rows, "list_call.cancel"),
        Op::ListSpan { .. } => push(rows, "list_call.span"),
        Op::Walk {
            by, leave_after, ..
        } => {
            let (member, idiom) = match tag(by).as_str() {
                "items" => ("list_call.items", "idiom.walk_items"),
                _ => ("list_call.pages", "idiom.walk_pages"),
            };
            push(rows, member);
            push(rows, idiom);
            if leave_after.is_some() {
                push(rows, "idiom.leave");
            }
            // A walk by pages projects each page it reads, also when the
            // recorded walk was refused before its first one.
            if matches!(by, By::Pages) {
                page_rows(rows);
            }
        }
        _ => {}
    }
}

/// The rows of the ops that open a batch or a watch and end a task.
fn session_rows(rows: &mut Vec<String>, op: &Op, golden: Option<&Value>) {
    match op {
        Op::BatchOpen { .. } => {
            push(rows, "client.widgets");
            push(rows, "batch.batch_get_widgets");
        }
        Op::BatchRead { .. } => {
            push(rows, "batch_item.ok");
            if golden.is_some_and(has_refused_outcome) {
                push(rows, "batch_item.error");
                push(rows, "error.call");
            }
        }
        Op::WatchOpen { .. } => {
            push(rows, "client.events");
            push(rows, "watch.watch");
        }
        Op::WatchNext { .. } => push(rows, "idiom.stream_next"),
        Op::WatchCollect { leave_after, .. } => {
            push(rows, "idiom.stream_collect");
            if leave_after.is_some() {
                push(rows, "idiom.leave");
            }
        }
        Op::Join { .. } => push(rows, "idiom.join"),
        Op::Release { gc, .. } => {
            if *gc {
                push(rows, "idiom.gc");
            }
        }
        Op::Wait { .. } => push(rows, "idiom.wait"),
        Op::HostFault { .. } => push(rows, FAULT_ROW),
        _ => {}
    }
}

/// The rows of the ops that expect an outcome, which name no member.
fn expect_rows(rows: &mut Vec<String>, op: &Op) {
    match op {
        Op::ExpectPages { .. } | Op::ExpectItems { .. } => push(rows, "page.items"),
        Op::ExpectPage { has_next, .. } => {
            push(rows, "page.items");
            if has_next.is_some() {
                push(rows, "page.has_next");
            }
        }
        Op::ExpectFromCache { .. } => push(rows, "page.from_cache"),
        Op::ExpectBatch { .. } => push(rows, "batch_item.ok"),
        Op::ExpectError { check, .. } => {
            match check.class.as_deref() {
                Some("page") => push(rows, "error.list_failed"),
                Some("undecodable") => push(rows, "error.undecodable"),
                _ => push(rows, "error.call"),
            }
            if check.code.is_some()
                || check.platform.is_some()
                || check.kind.is_some()
                || check.pages.is_some()
                || check.items.is_some()
                || check.wait_ms.is_some()
                || check.retryable.is_some()
                || check.emitter.is_some()
                || check.connect.is_some()
            {
                push(rows, "error.detail");
            }
            if check.says.is_some() {
                push(rows, "error.format");
                push(rows, "formatted.text");
            }
            if check.code.as_deref() == Some("locale_not_loaded") {
                // The typed refusal of a locale that is not loaded.
                push(rows, "catalog.not_loaded");
            }
        }
        Op::ExpectSpan { .. } => push(rows, "list_call.span"),
        Op::ExpectCache { client, method, .. } => {
            push(rows, &format!("client.{}", tag(client)));
            push(rows, &format!("list.{method}"));
            push(rows, "idiom.walk_pages");
            push(rows, "list_call.pages");
            push(rows, "page.from_cache");
        }
        _ => {}
    }
}

/// The rows an op needs of a target, in render order.
///
/// # Errors
/// An `expect.surface` whose member the file does not know or whose kind
/// differs from the member's.
pub(crate) fn required_rows(
    members: &Members,
    op: &Op,
    golden: Option<&Value>,
) -> anyhow::Result<Vec<String>> {
    rows_joining(members, op, golden, None)
}

/// The rows of `op`; a join also needs those of the `spawned` read it takes,
/// which its golden outcome projects.
fn rows_joining(
    members: &Members,
    op: &Op,
    golden: Option<&Value>,
    spawned: Option<&Op>,
) -> anyhow::Result<Vec<String>> {
    let mut rows: Vec<String> = Vec::new();
    if let Some(facet) = op.object_facet() {
        // An object op renders with its facet's row alone; a target without it
        // is `unsupported`, red, never skipped.
        push(&mut rows, &format!("object.{facet}"));
    }
    if let Some(facet) = op.fleet_facet() {
        // A fleet op renders with its facet's row alone; a target without it
        // is `unsupported`, red, never skipped.
        push(&mut rows, &format!("fleet.{facet}"));
    }
    if let Some(facet) = op.host_facet() {
        // A host-capability op renders with its facet's row alone; a target
        // without it is `unsupported`, red, never skipped.
        if matches!(op, Op::HostRemember { .. }) {
            // The export is a member of the widgets client, called as a unary.
            push(&mut rows, "idiom.unary");
            push(&mut rows, "client.widgets");
        }
        push(&mut rows, &format!("host.{facet}"));
    }
    if let Some(facet) = op.browser_facet() {
        // A browser-host op renders with its facet's row, after the client
        // the store exports belong to.
        if matches!(
            op,
            Op::BrowserRecall { .. } | Op::BrowserRememberDraft { .. } | Op::BrowserDraft { .. }
        ) {
            push(&mut rows, "client.widgets");
        }
        push(&mut rows, &format!("browser.{facet}"));
    }
    if let Some(facet) = op.catalog_facet() {
        // A catalog op renders with its facet's row alone; a target without it
        // is `unsupported`, red, never skipped.
        push(&mut rows, &format!("catalog.{facet}"));
        if matches!(op, Op::CatalogRender { .. }) {
            // A render of a locale makes it renderable first, where the target
            // has a load step.
            push(&mut rows, "catalog.load");
        }
    }
    call_rows(&mut rows, op);
    session_rows(&mut rows, op, golden);
    expect_rows(&mut rows, op);
    match op {
        Op::Spawn { run, .. } => {
            push(&mut rows, "idiom.spawn");
            for key in required_rows(members, run, None)? {
                push(&mut rows, &key);
            }
        }
        Op::Join { .. } => {
            if golden.is_some_and(|golden| golden["kind"] == "abandoned") {
                // An abandoned call is told from a refused one by its class.
                push(&mut rows, "error.call");
            }
            if let Some(run) = spawned {
                for key in required_rows(members, run, golden)? {
                    push(&mut rows, &key);
                }
            }
        }
        Op::ExpectSurface { member, kind } => {
            let known = members
                .surface_member(member)
                .ok_or_else(|| anyhow!("`expect.surface` names `{member}`, which is unknown"))?;
            ensure!(
                &known.kind == kind,
                "`expect.surface` says `{member}` is `{kind}`; the members file says `{}`",
                known.kind
            );
            push(&mut rows, &known.row);
        }
        _ => {}
    }
    if let Some(golden) = golden {
        golden_rows(&mut rows, golden);
    }
    Ok(rows)
}

fn trace_rows(rows: &mut Vec<String>) {
    push(rows, "arg.trace");
    push(rows, "trace.type");
    push(rows, "trace.traceparent");
}

/// The rows the golden projection of an outcome needs.
fn golden_rows(rows: &mut Vec<String>, golden: &Value) {
    if has_page(golden) {
        page_rows(rows);
    }
    let mut classes = Vec::new();
    if refusal_classes(golden, &mut classes) {
        for class in &classes {
            match class.as_str() {
                "page" => push(rows, "error.list_failed"),
                "undecodable" => push(rows, "error.undecodable"),
                _ => push(rows, "error.call"),
            }
        }
        for key in [
            "error.detail",
            "error.format",
            "formatted.text",
            "formatted.hint",
        ] {
            push(rows, key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_bones_sdk_testkit::program::{Client, ErrorExpect, SyncFn};
    use serde_json::json;

    const FILE: &str = r#"
schema = "bones.sdk.members.v1"
surface = "sdk-call"
targets = ["kotlin"]
owed_targets = [{ target = "python", owed = "A2", issue = 332 }]

[surface_member]
list = { row = "list.list", kind = "list", sig = "s", src = "C1" }

[kotlin."open"]
member = "ApiBonesSdk"
sig = "s"
src = "C1"

[kotlin."client.widgets"]
member = "widgetsClient"
sig = "s"
src = "C1"

[kotlin."call.get_widget"]
member = "getWidget"
sig = "s"
src = "C1"

[kotlin."idiom.unary"]
owed = "A3"
issue = 242
proposed = "runBlocking"
gap = "no idiom row"

[kotlin."list.list"]
member = "list"
sig = "s"
src = "C1"
"#;

    fn members() -> Members {
        Members::parse(FILE).expect("a valid file")
    }

    fn get_widget(trace: Option<&str>) -> Op {
        Op::Call {
            id: "o1".into(),
            sdk: "o0".into(),
            client: Client::Widgets,
            method: "get_widget".into(),
            args: json!({"id": "w1"}),
            trace: trace.map(str::to_owned),
        }
    }

    fn refused(text: &str) -> anyhow::Error {
        Members::parse(text).expect_err("an invalid file")
    }

    fn with(table: &str) -> String {
        FILE.replace("[kotlin.\"open\"]", &format!("{table}\n[kotlin.\"open\"]"))
    }

    #[test]
    fn a_valid_file_lists_its_targets_and_cells() {
        let members = members();
        assert_eq!(members.targets().collect::<Vec<_>>(), ["kotlin"]);
        assert!(matches!(
            members.cell("kotlin", "open"),
            Cell::Locked { ref member, .. } if member == "ApiBonesSdk"
        ));
        assert!(matches!(
            members.cell("kotlin", "idiom.unary"),
            Cell::Owed(Owed { issue: 242, .. })
        ));
        assert_eq!(members.cell("kotlin", "idiom.gc"), Cell::Missing);
        assert_eq!(members.cell("swift", "open"), Cell::Missing);
        assert!(members.surface_member("list").is_some());
        assert!(members.surface_member("nope").is_none());
    }

    #[test]
    fn an_unknown_row_key_is_an_error() {
        let text =
            with("[kotlin.\"call.get_gadget\"]\nmember = \"m\"\nsig = \"s\"\nsrc = \"C1\"\n");
        assert!(format!("{:#}", refused(&text)).contains("call.get_gadget"));
    }

    #[test]
    fn an_owed_row_must_name_an_issue() {
        let none = with("[kotlin.\"idiom.wait\"]\nowed = \"A3\"\nproposed = \"p\"\ngap = \"g\"\n");
        assert!(format!("{:#}", refused(&none)).contains("tracking issue"));
        let zero = with(
            "[kotlin.\"idiom.wait\"]\nowed = \"A3\"\nissue = 0\nproposed = \"p\"\ngap = \"g\"\n",
        );
        assert!(format!("{:#}", refused(&zero)).contains("tracking issue"));
    }

    #[test]
    fn a_row_is_locked_or_owed_never_neither_or_both() {
        let neither = with("[kotlin.\"idiom.wait\"]\n");
        assert!(format!("{:#}", refused(&neither)).contains("neither"));
        let both = with(
            "[kotlin.\"idiom.wait\"]\nmember = \"m\"\nsig = \"s\"\nsrc = \"C1\"\nowed = \"A3\"\nissue = 1\nproposed = \"p\"\ngap = \"g\"\n",
        );
        assert!(format!("{:#}", refused(&both)).contains("both"));
        let partial = with("[kotlin.\"idiom.wait\"]\nmember = \"m\"\n");
        assert!(format!("{:#}", refused(&partial)).contains("lacks"));
        let half = with("[kotlin.\"idiom.wait\"]\nowed = \"A3\"\nissue = 1\n");
        assert!(format!("{:#}", refused(&half)).contains("lacks"));
    }

    #[test]
    fn a_foreign_file_is_refused() {
        assert!(
            refused(&FILE.replace("members.v1", "members.v9"))
                .to_string()
                .contains("schema")
        );
        assert!(
            refused(&FILE.replace("\"sdk-call\"", "\"sdk-other\""))
                .to_string()
                .contains("surface")
        );
        assert!(
            refused(&FILE.replace(
                "targets = [\"kotlin\"]",
                "targets = [\"kotlin\", \"swift\"]"
            ))
            .to_string()
            .contains("no table")
        );
        let extra =
            format!("{FILE}\n[swift.\"open\"]\nmember = \"m\"\nsig = \"s\"\nsrc = \"C1\"\n");
        assert!(refused(&extra).to_string().contains("does not declare"));
        let bad_surface = FILE.replace("row = \"list.list\"", "row = \"list.nope\"");
        assert!(refused(&bad_surface).to_string().contains("list.nope"));
    }

    #[test]
    fn a_locked_row_resolves_and_an_owed_row_is_unsupported() {
        let members = members();
        let ok = members
            .resolve("kotlin", &get_widget(None), None, None)
            .unwrap();
        // `idiom.unary` is owed, so the call stops there.
        let stopped = ok.unsupported.expect("the call is unsupported");
        assert_eq!(stopped.row, "idiom.unary");
        assert!(stopped.reason.contains("owed to A3 (issue #242)"));
        assert_eq!(ok.rows.len(), 0);
        let open = members
            .resolve(
                "kotlin",
                &Op::Open {
                    id: "o0".into(),
                    base: api_bones_sdk_testkit::program::Base::Server,
                    default_page_size: None,
                },
                None,
                None,
            )
            .unwrap();
        assert_eq!(open.unsupported, None);
        assert!(open.rows.iter().all(|row| row.key != "client.widgets"));
        let constructor = open.rows.iter().find(|row| row.key == "open");
        assert_eq!(
            constructor.map(|row| row.member.as_str()),
            Some("ApiBonesSdk")
        );
    }

    #[test]
    fn a_missing_row_is_unsupported_too() {
        let members = members();
        let gc = members
            .resolve("kotlin", &Op::Release { gc: true }, None, None)
            .unwrap();
        assert_eq!(
            gc.unsupported.unwrap().reason,
            "kotlin has no row \"idiom.gc\""
        );
        let release = members
            .resolve("kotlin", &Op::Release { gc: false }, None, None)
            .unwrap();
        assert_eq!(release, Resolution::default());
        let fault = members
            .resolve(
                "kotlin",
                &Op::HostFault {
                    hook: "h".into(),
                    form: api_bones_sdk_testkit::program::FaultForm::Channel,
                },
                None,
                None,
            )
            .unwrap();
        assert_eq!(fault.unsupported.unwrap().row, FAULT_ROW);
    }

    #[test]
    fn the_client_module_members_file_gives_typescript_both_rows_and_no_other_target() {
        let module = Members::parse(include_str!(
            "../../../docs/sdkspec-sdk-client-module.members.toml"
        ))
        .unwrap();
        assert_eq!(module.targets().collect::<Vec<_>>(), ["typescript"]);
        let (owner, member) = SyncFn::Doubled.rows();
        for key in [owner, member] {
            assert!(
                matches!(module.cell("typescript", key), Cell::Locked { .. }),
                "{key}"
            );
            assert!(matches!(module.cell("kotlin", key), Cell::Missing), "{key}");
        }
        assert_eq!(module.surface_member("doubled").unwrap().row, member);
    }

    #[test]
    fn the_members_file_of_the_docs_parses_with_every_row_locked() {
        let members =
            Members::parse(include_str!("../../../docs/sdkspec-sdk-call.members.toml")).unwrap();
        let targets: Vec<&str> = members.targets().collect();
        assert_eq!(
            targets,
            ["dart", "go", "kotlin", "python", "swift", "typescript"]
        );
        for target in targets {
            let missing: Vec<&str> = KNOWN_ROWS
                .iter()
                .copied()
                .filter(|key| {
                    !key.starts_with("object.")
                        && !key.starts_with("fleet.")
                        && !key.starts_with("host.")
                        && !key.starts_with("browser.")
                        && !key.starts_with("catalog.")
                        && !key.starts_with("module.")
                        // Only a target that passes baggage per call has it.
                        && *key != "trace.baggage"
                        // Only the wasm target loads a module before it opens.
                        && *key != "open.before_init"
                })
                .filter(|key| matches!(members.cell(target, key), Cell::Missing))
                .collect();
            let closed = target == "typescript";
            // Dart's per-client open waits on its own lock.
            let expected: &[&str] = match target {
                "dart" => &[
                    "open.widgets",
                    "open.numbers",
                    "open.events",
                    "list_call.close",
                    "idiom.scoped_close",
                ],
                _ if closed => &["list_call.close", "idiom.scoped_close"],
                _ => &[],
            };
            assert_eq!(missing, expected, "{target}");
            assert!(
                KNOWN_ROWS
                    .iter()
                    .all(|key| !matches!(members.cell(target, key), Cell::Owed(_))),
                "{target} owes a row"
            );
        }
        assert!(members.surface_member("list_widget_parts").is_some());
    }

    #[test]
    fn a_call_under_baggage_takes_its_rows_only_where_the_target_locks_them() {
        let members = Members::load(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../docs/sdkspec-sdk-call.members.toml"),
        )
        .unwrap();
        for (name, op) in [
            (
                "list.open",
                serde_json::json!({
                    "op": "list.open", "id": "o2", "sdk": "o1", "client": "numbers",
                    "method": "list", "args": {}
                }),
            ),
            (
                "batch.open",
                serde_json::json!({
                    "op": "batch.open", "id": "o2", "sdk": "o1", "ids": ["a", "b"]
                }),
            ),
            (
                "watch.open",
                serde_json::json!({
                    "op": "watch.open", "id": "o2", "sdk": "o1", "ticks": 2
                }),
            ),
        ] {
            let op: Op = serde_json::from_value(op).unwrap();
            for (target, rows) in [("kotlin", 4), ("typescript", 0)] {
                let mut resolution = Resolution::default();
                members.carry_baggage(target, &op, &mut resolution);
                members.carry_baggage(target, &op, &mut resolution);
                assert_eq!(resolution.rows.len(), rows, "{name} {target}");
            }
        }
    }

    #[test]
    fn an_op_that_sends_no_request_of_its_own_takes_no_baggage_rows() {
        let members = Members::load(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../docs/sdkspec-sdk-call.members.toml"),
        )
        .unwrap();
        let op: Op = serde_json::from_value(serde_json::json!({
            "op": "batch.read", "id": "o3", "of": "o2"
        }))
        .unwrap();
        let mut resolution = Resolution::default();
        members.carry_baggage("kotlin", &op, &mut resolution);
        assert_eq!(resolution.rows, Vec::<Row>::new());
    }

    #[test]
    fn every_known_row_is_unique() {
        let mut sorted = KNOWN_ROWS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), KNOWN_ROWS.len());
    }

    #[test]
    fn a_client_opened_alone_needs_its_member_and_its_open() {
        let op = Op::OpenClient {
            id: "o0".into(),
            base: api_bones_sdk_testkit::program::Base::Server,
            client: Client::Widgets,
        };
        let rows = required_rows(&members(), &op, None).unwrap();
        assert_eq!(rows, ["client.widgets", "open.widgets"]);
    }

    #[test]
    fn a_call_needs_its_client_its_method_and_a_trace_when_it_names_one() {
        let members = members();
        let plain = required_rows(&members, &get_widget(None), None).unwrap();
        assert_eq!(plain, ["idiom.unary", "client.widgets", "call.get_widget"]);
        let traced = required_rows(&members, &get_widget(Some("00-a-b-01")), None).unwrap();
        assert_eq!(
            &traced[3..],
            ["arg.trace", "trace.type", "trace.traceparent"]
        );
    }

    #[test]
    fn a_spawn_needs_the_rows_of_the_op_it_runs() {
        let members = members();
        let spawn = Op::Spawn {
            id: "o2".into(),
            run: Box::new(get_widget(None)),
        };
        let rows = required_rows(&members, &spawn, None).unwrap();
        assert_eq!(rows[0], "idiom.spawn");
        assert!(rows.contains(&"call.get_widget".to_owned()));
        assert_eq!(rows.iter().filter(|r| *r == "idiom.unary").count(), 1);
    }

    #[test]
    fn a_join_needs_the_rows_of_the_read_it_takes() {
        let members = members();
        let join = Op::Join {
            id: "o3".into(),
            of: "o2".into(),
        };
        let read = Op::ListNext {
            id: "o1".into(),
            of: "l".into(),
        };
        assert_eq!(
            required_rows(&members, &join, None).unwrap(),
            ["idiom.join"]
        );
        let abandoned = json!({"kind": "abandoned"});
        assert_eq!(
            required_rows(&members, &join, Some(&abandoned)).unwrap(),
            ["idiom.join", "error.call"]
        );
        let page = json!({"kind": "page", "page": {"items": [1]}});
        let rows = rows_joining(&members, &join, Some(&page), Some(&read)).unwrap();
        assert_eq!(rows[0], "idiom.join");
        assert!(rows.contains(&"list_call.next".to_owned()));
        assert!(rows.contains(&"page.items".to_owned()));
    }

    #[test]
    fn a_walk_names_how_it_walks_and_how_it_leaves() {
        let members = members();
        let walk = |by: &str, leave_after: Option<u32>| -> Op {
            serde_json::from_value(json!({
                "op": "walk", "id": "o3", "of": "o2", "by": by,
                "leave_after": leave_after, "scoped": "none"
            }))
            .expect("a walk op")
        };
        assert_eq!(
            required_rows(&members, &walk("pages", None), None).unwrap(),
            [
                "list_call.pages",
                "idiom.walk_pages",
                "page.items",
                "page.has_next",
                "page.from_cache",
                "page.revision"
            ]
        );
        assert_eq!(
            required_rows(&members, &walk("items", Some(3)), None).unwrap(),
            ["list_call.items", "idiom.walk_items", "idiom.leave"]
        );
    }

    #[test]
    fn a_walk_by_pages_refused_before_its_first_page_still_has_the_page_rows() {
        let members = members();
        let walk: Op = serde_json::from_value(json!({
            "op": "walk", "id": "o3", "of": "o2", "by": "pages", "scoped": "none"
        }))
        .expect("a walk op");
        let refused = json!({"kind": "walk", "items": [], "pages": [], "over": false,
            "refusal": {"class": "page", "formatted": {}}});
        let rows = required_rows(&members, &walk, Some(&refused)).unwrap();
        for key in [
            "page.items",
            "page.has_next",
            "page.from_cache",
            "page.revision",
        ] {
            assert_eq!(rows.iter().filter(|row| *row == key).count(), 1, "{key}");
        }
    }

    #[test]
    fn a_batch_with_a_refused_item_needs_the_rows_of_the_refusal() {
        let members = members();
        let read: Op = serde_json::from_value(json!({"op": "batch.read", "id": "o3", "of": "o2"}))
            .expect("a batch read op");
        let plain = json!({"kind": "values", "of": [{"kind": "value"}]});
        assert_eq!(
            required_rows(&members, &read, Some(&plain)).unwrap(),
            ["batch_item.ok"]
        );
        let refused = json!({"kind": "values", "of": [{"kind": "refused"}]});
        assert_eq!(
            required_rows(&members, &read, Some(&refused)).unwrap(),
            ["batch_item.ok", "batch_item.error", "error.call"]
        );
    }

    #[test]
    fn the_golden_projection_adds_the_rows_it_reads() {
        let members = members();
        let walk = Op::ExpectOver { of: "o3".into() };
        let page = json!({"pages": [{"items": [1], "has_next": false, "from_cache": false,
            "revision": true}]});
        let rows = required_rows(&members, &walk, Some(&page)).unwrap();
        assert_eq!(
            rows,
            [
                "page.items",
                "page.has_next",
                "page.from_cache",
                "page.revision"
            ]
        );
        let none = json!({"pages": [], "items": [], "over": true, "refusal": null});
        assert_eq!(
            required_rows(&members, &walk, Some(&none)).unwrap(),
            Vec::<String>::new()
        );
        let refusal = json!([{"class": "page", "code": "X", "formatted": {"en": {"text": "t", "hint": "h"}}}]);
        let rows = required_rows(&members, &walk, Some(&refusal)).unwrap();
        assert_eq!(
            rows,
            [
                "error.list_failed",
                "error.detail",
                "error.format",
                "formatted.text",
                "formatted.hint"
            ]
        );
        let undecodable = json!({"class": "undecodable", "formatted": {}});
        let call = json!({"class": "call", "formatted": {}});
        assert!(
            required_rows(&members, &walk, Some(&undecodable))
                .unwrap()
                .contains(&"error.undecodable".to_owned())
        );
        assert!(
            required_rows(&members, &walk, Some(&call))
                .unwrap()
                .contains(&"error.call".to_owned())
        );
        assert_eq!(
            required_rows(&members, &walk, Some(&json!("x"))).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_error_expectation_needs_the_class_it_names() {
        let members = members();
        let expect = |check: ErrorExpect| Op::ExpectError {
            of: "o1".into(),
            check,
        };
        let class = |class: &str| ErrorExpect {
            class: Some(class.into()),
            ..ErrorExpect::default()
        };
        assert_eq!(
            required_rows(&members, &expect(class("page")), None).unwrap(),
            ["error.list_failed"]
        );
        assert_eq!(
            required_rows(&members, &expect(class("undecodable")), None).unwrap(),
            ["error.undecodable"]
        );
        let detailed = ErrorExpect {
            code: Some("CANCELED".into()),
            says: Some("stop".into()),
            ..ErrorExpect::default()
        };
        assert_eq!(
            required_rows(&members, &expect(detailed), None).unwrap(),
            [
                "error.call",
                "error.detail",
                "error.format",
                "formatted.text"
            ]
        );
    }

    #[test]
    fn a_surface_expectation_follows_the_members_file() {
        let members = members();
        let surface = |member: &str, kind: &str| Op::ExpectSurface {
            member: member.into(),
            kind: kind.into(),
        };
        assert_eq!(
            required_rows(&members, &surface("list", "list"), None).unwrap(),
            ["list.list"]
        );
        let unknown = required_rows(&members, &surface("nope", "list"), None).unwrap_err();
        assert!(unknown.to_string().contains("unknown"));
        let kind = required_rows(&members, &surface("list", "stream"), None).unwrap_err();
        assert!(kind.to_string().contains("`list`"));
    }

    #[test]
    fn the_list_ops_name_their_rows() {
        let members = members();
        let rows = |op: Op| required_rows(&members, &op, None).unwrap();
        assert_eq!(
            rows(Op::ListNext {
                id: "a".into(),
                of: "b".into()
            }),
            [
                "list_call.next",
                "page.items",
                "page.has_next",
                "page.from_cache",
                "page.revision"
            ]
        );
        assert_eq!(
            rows(Op::ListFirstPage {
                id: "a".into(),
                of: "b".into()
            }),
            [
                "list_call.first_page",
                "page.items",
                "page.has_next",
                "page.from_cache",
                "page.revision"
            ]
        );
        assert_eq!(
            rows(Op::ListWithPrefetch {
                of: "b".into(),
                pages: 1
            }),
            ["list_call.with_prefetch"]
        );
        assert_eq!(
            rows(Op::ListCancel { of: "b".into() }),
            ["list_call.cancel"]
        );
        assert_eq!(
            rows(Op::ListSpan {
                id: "a".into(),
                of: "b".into()
            }),
            ["list_call.span"]
        );
    }

    #[test]
    fn the_remaining_ops_name_their_rows() {
        let members = members();
        let rows = |op: Op| required_rows(&members, &op, None).unwrap();
        assert_eq!(rows(Op::Wait { ms: 5 }), ["idiom.wait"]);
        assert_eq!(
            rows(Op::Join {
                id: "a".into(),
                of: "b".into()
            }),
            ["idiom.join"]
        );
        assert_eq!(
            rows(Op::BatchOpen {
                id: "a".into(),
                sdk: "s".into(),
                ids: vec![]
            }),
            ["client.widgets", "batch.batch_get_widgets"]
        );
        assert_eq!(
            rows(Op::WatchOpen {
                id: "a".into(),
                sdk: "s".into(),
                ticks: 2
            }),
            ["client.events", "watch.watch"]
        );
        assert_eq!(
            rows(Op::WatchNext {
                id: "a".into(),
                of: "b".into()
            }),
            ["idiom.stream_next"]
        );
        assert_eq!(
            rows(Op::WatchCollect {
                id: "a".into(),
                of: "b".into(),
                leave_after: Some(1)
            }),
            ["idiom.stream_collect", "idiom.leave"]
        );
        assert_eq!(
            rows(Op::ExpectFromCache {
                of: "b".into(),
                is: api_bones_sdk_testkit::program::Cached::All
            }),
            ["page.from_cache"]
        );
        assert_eq!(
            rows(Op::ExpectSpan {
                of: "b".into(),
                is: api_bones_sdk_testkit::program::SpanIs::Present
            }),
            ["list_call.span"]
        );
        assert_eq!(
            rows(Op::ExpectPage {
                of: "b".into(),
                numbers: None,
                has_next: Some(true)
            }),
            ["page.items", "page.has_next"]
        );
        assert_eq!(rows(Op::HostAnonymous), Vec::<String>::new());
        assert_eq!(rows(Op::GateAwaitHeld), Vec::<String>::new());
    }

    #[test]
    fn a_list_open_names_each_argument_it_passes() {
        let members = members();
        let open = Op::ListOpen {
            id: "o2".into(),
            sdk: "o0".into(),
            client: Client::Numbers,
            method: "list".into(),
            args: json!({}),
            page_size: Some(2),
            prefetch: Some(1),
            trace: Some("00-a-b-01".into()),
        };
        assert_eq!(
            required_rows(&members, &open, None).unwrap(),
            [
                "client.numbers",
                "list.list",
                "arg.page_size",
                "arg.prefetch",
                "arg.trace",
                "trace.type",
                "trace.traceparent"
            ]
        );
        let cache = Op::ExpectCache {
            client: Client::Numbers,
            method: "list".into(),
            args: json!({}),
            holds: true,
            who: None,
        };
        assert_eq!(
            required_rows(&members, &cache, None).unwrap(),
            [
                "client.numbers",
                "list.list",
                "idiom.walk_pages",
                "list_call.pages",
                "page.from_cache"
            ]
        );
    }

    const OBJECT_FILE: &str = r#"
schema = "bones.sdk.members.v1"
surface = "sdk-object"
targets = ["kotlin", "swift"]

[[surfaces]]
id = "sdk-object"
contract = "tests/sdk-call/features/sdk_object.feature"
targets = ["kotlin", "swift"]

[kotlin."object.open_view"]
member = "widgetsClient.openView(id)"
sig = "s"
src = "C1"

[kotlin."object.release"]
member = "close()"
sig = "s"
src = "C1"

[swift."object.open_view"]
member = "widgetsClient.openView(id: id)"
sig = "s"
src = "C1"
"#;

    fn with_objects() -> Members {
        let mut members = members();
        members.add(Members::parse(OBJECT_FILE).expect("an object members file"));
        members
    }

    fn object_ops() -> (Op, Op, Op) {
        (
            Op::ObjectOpen {
                id: "v".into(),
                sdk: "o0".into(),
                client: Client::Widgets,
                method: "open_view".into(),
                args: json!({"id": "w1"}),
                trace: None,
            },
            Op::ObjectRelease { of: "v".into() },
            Op::ObjectCall {
                id: "r".into(),
                of: "v".into(),
                method: "reload".into(),
                args: json!({}),
            },
        )
    }

    #[test]
    fn an_object_op_needs_the_row_of_its_facet_and_no_other() {
        let members = with_objects();
        let (open, release, reload) = object_ops();
        assert_eq!(
            required_rows(&members, &open, None).unwrap(),
            ["object.open_view"]
        );
        assert_eq!(
            required_rows(&members, &release, None).unwrap(),
            ["object.release"]
        );
        assert_eq!(
            required_rows(&members, &reload, None).unwrap(),
            ["object.async_method"]
        );
    }

    #[test]
    fn an_object_stream_needs_the_stream_method_row_alone() {
        let stream = Op::ObjectStream {
            id: "w".into(),
            of: "v".into(),
            objects: Vec::new(),
            method: "watch".into(),
            args: serde_json::json!({ "ticks": 3 }),
        };
        assert_eq!(
            required_rows(&with_objects(), &stream, None).unwrap(),
            ["object.stream_method"]
        );
    }

    #[test]
    fn a_stream_that_takes_an_object_needs_the_stream_pass_row_alone() {
        let stream = Op::ObjectStream {
            id: "w".into(),
            of: "sdk".into(),
            objects: vec!["v".into()],
            method: "watch_view".into(),
            args: serde_json::json!({ "ticks": 3 }),
        };
        assert_eq!(
            required_rows(&with_objects(), &stream, None).unwrap(),
            ["object.stream_pass"]
        );
    }

    #[test]
    fn an_object_op_with_no_row_for_its_target_is_unsupported() {
        let members = with_objects();
        let (open, release, reload) = object_ops();
        let kotlin = members.resolve("kotlin", &open, None, None).unwrap();
        assert_eq!(kotlin.unsupported, None);
        assert_eq!(kotlin.rows[0].member, "widgetsClient.openView(id)");
        // Swift has no release member: the ARC idiom is no row, and the lane
        // fails rather than skip.
        let swift = members.resolve("swift", &release, None, None).unwrap();
        let unsupported = swift.unsupported.expect("swift has no release row");
        assert_eq!(unsupported.row, "object.release");
        assert!(unsupported.reason.contains("swift has no row"));
        let async_method = members.resolve("kotlin", &reload, None, None).unwrap();
        assert_eq!(
            async_method.unsupported.expect("no async row").row,
            "object.async_method"
        );
    }

    #[test]
    fn the_object_file_adds_rows_and_targets_to_the_call_file() {
        let mut members = members();
        let before = members.targets().count();
        let mut other = Members::parse(OBJECT_FILE).unwrap();
        // A target only the object file declares is added.
        other.targets.insert("go".into(), BTreeMap::new());
        members.add(other);
        assert_eq!(members.targets().count(), before + 2);
        assert!(matches!(
            members.cell("kotlin", "object.release"),
            Cell::Locked { .. }
        ));
        assert!(matches!(
            members.cell("kotlin", "open"),
            Cell::Locked { .. }
        ));
        assert_eq!(members.cell("go", "object.release"), Cell::Missing);
    }

    #[test]
    fn a_file_of_another_surface_is_still_refused() {
        let error = Members::parse(&OBJECT_FILE.replace("\"sdk-object\"\n", "\"sdk-list\"\n"))
            .expect_err("a foreign surface");
        assert!(error.to_string().contains("sdk-list"));
    }

    #[test]
    fn the_node_transport_file_locks_the_bare_host_row_of_every_target_it_declares() {
        let fleet = Members::parse(include_str!(
            "../../../docs/sdkspec-node-transport.members.toml"
        ))
        .expect("the node-transport members file");
        let targets: Vec<&str> = fleet.targets().collect();
        assert_eq!(targets, ["kotlin", "swift", "typescript"]);
        for target in targets {
            assert!(
                matches!(fleet.cell(target, "fleet.bare"), Cell::Locked { .. }),
                "{target}"
            );
        }
        let mut members = members();
        members.add(fleet);
        let bare = members
            .resolve("typescript", &Op::FleetBare, None, None)
            .expect("fleet.bare resolves");
        assert_eq!(bare.unsupported, None);
        assert_eq!(
            bare.rows
                .iter()
                .map(|row| (row.key.as_str(), row.member.as_str()))
                .collect::<Vec<_>>(),
            [("fleet.bare", "openSdk")]
        );
    }

    const HOST_FILE: &str = include_str!("../../../docs/sdkspec-browser-host.members.toml");

    #[test]
    fn the_browser_host_file_is_of_the_host_capability_surface_and_locks_its_rows() {
        let host = Members::parse(HOST_FILE).expect("the browser-host members file");
        let targets: Vec<&str> = host.targets().collect();
        assert_eq!(targets, ["kotlin", "swift", "typescript"]);
        for target in &targets {
            for key in ["host.remember", "host.bare"] {
                assert!(
                    matches!(host.cell(target, key), Cell::Locked { .. }),
                    "{target}.{key}"
                );
            }
        }
        for key in [
            "browser.recall",
            "browser.remember_draft",
            "browser.draft",
            "browser.open_session",
            "browser.who_am_i",
            "browser.host_io",
        ] {
            assert!(
                matches!(host.cell("typescript", key), Cell::Locked { .. }),
                "typescript.{key}"
            );
            assert_eq!(host.cell("kotlin", key), Cell::Missing, "kotlin.{key}");
        }
        assert!(!Members::is_native_surface(HOST_FILE));
    }

    #[test]
    fn a_host_op_needs_its_host_row_and_a_browser_op_its_browser_row() {
        let mut members = members();
        members.add(Members::parse(HOST_FILE).expect("the browser-host members file"));
        let remember = Op::HostRemember {
            id: "o2".into(),
            sdk: "o1".into(),
            widget: "w1".into(),
        };
        assert_eq!(
            required_rows(&members, &remember, None).unwrap(),
            ["idiom.unary", "client.widgets", "host.remember"]
        );
        assert_eq!(
            required_rows(&members, &Op::HostBare, None).unwrap(),
            ["host.bare"]
        );
        let recall = Op::BrowserRecall {
            id: "o3".into(),
            sdk: "o1".into(),
            widget: "w1".into(),
        };
        assert_eq!(
            required_rows(&members, &recall, None).unwrap(),
            ["client.widgets", "browser.recall"]
        );
        let open = |in_memory_store| Op::BrowserOpen {
            id: "o1".into(),
            tab: "A".into(),
            base: api_bones_sdk_testkit::program::BrowserBase::None,
            in_memory_store,
        };
        assert_eq!(
            required_rows(&members, &open(false), None).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            required_rows(&members, &open(true), None).unwrap(),
            ["browser.host_io"]
        );
        let session = Op::BrowserOpenSession {
            id: "o4".into(),
            sdk: "o1".into(),
        };
        assert_eq!(
            required_rows(&members, &session, None).unwrap(),
            ["browser.open_session"]
        );
        let bare = members
            .resolve("kotlin", &Op::HostBare, None, None)
            .unwrap();
        assert_eq!(bare.unsupported, None);
        assert_eq!(bare.rows[0].member, "FfiHost");
        let kotlin_recall = members.resolve("kotlin", &recall, None, None).unwrap();
        assert_eq!(
            kotlin_recall.unsupported.expect("no browser row").row,
            "browser.recall"
        );
    }

    #[test]
    fn the_catalog_file_locks_render_and_load_of_every_target_and_not_loaded_of_typescript() {
        let catalog = Members::parse(include_str!(
            "../../../docs/sdkspec-sdk-error-catalogs.members.toml"
        ))
        .expect("the catalog members file");
        let targets: Vec<&str> = catalog.targets().collect();
        assert_eq!(targets, ["kotlin", "swift", "typescript"]);
        for target in &targets {
            for key in ["catalog.render", "catalog.load"] {
                assert!(
                    matches!(catalog.cell(target, key), Cell::Locked { .. }),
                    "{target}.{key}"
                );
            }
        }
        assert!(matches!(
            catalog.cell("typescript", "catalog.not_loaded"),
            Cell::Locked { .. }
        ));
        assert!(matches!(
            catalog.cell("kotlin", "catalog.not_loaded"),
            Cell::Missing
        ));
    }

    #[test]
    fn a_catalog_op_needs_its_facet_row_and_a_refusal_for_a_locale_not_loaded_needs_the_typed_one()
    {
        let mut members = members();
        members.add(
            Members::parse(include_str!(
                "../../../docs/sdkspec-sdk-error-catalogs.members.toml"
            ))
            .expect("the catalog members file"),
        );
        let render = Op::CatalogRender {
            id: "o2".into(),
            of: "o1".into(),
            locale: "fr".into(),
            time_zone: None,
        };
        let load = Op::CatalogLoad {
            locale: "fr".into(),
        };
        let chunks = Op::CatalogChunks { id: "o3".into() };
        assert_eq!(
            required_rows(&members, &render, None).unwrap(),
            ["catalog.render", "catalog.load"]
        );
        assert_eq!(
            required_rows(&members, &load, None).unwrap(),
            ["catalog.load"]
        );
        assert_eq!(
            required_rows(&members, &chunks, None).unwrap(),
            Vec::<String>::new()
        );
        let refused = Op::ExpectError {
            of: "o2".into(),
            check: ErrorExpect {
                class: Some("format".into()),
                code: Some("locale_not_loaded".into()),
                ..ErrorExpect::default()
            },
        };
        let rows = required_rows(&members, &refused, None).unwrap();
        assert!(rows.contains(&"catalog.not_loaded".to_owned()), "{rows:?}");
        let render_ts = members.resolve("typescript", &render, None, None).unwrap();
        assert_eq!(render_ts.unsupported, None);
        assert_eq!(
            render_ts
                .rows
                .iter()
                .map(|row| row.member.as_str())
                .collect::<Vec<_>>(),
            ["formatError", "loadErrorCatalog"]
        );
        let load_kotlin = members.resolve("kotlin", &load, None, None).unwrap();
        assert_eq!(load_kotlin.unsupported, None);
        assert_eq!(load_kotlin.rows[0].member, "none");
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The compiler: Gherkin text and the step table in, a [`Program`] out.
//!
//! Compilation is pure. A step that matches no row, or more than one, is an
//! error; so is a row that builds an op its kind does not allow. [`Regs`] hold
//! what the steps of one scenario refer to by description ("the list", "the
//! pending read", "the opened SDK") and resolve it to op ids, so no emitter
//! ever sees a description.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::program::{
    Base, BrowserBase, Identity, Kind, Op, OpId, OpKind, PROGRAM_SCHEMA, Program, ScenarioProgram,
    StepProgram,
};
use crate::table::{Pattern, Row, rows};

/// The step keywords of Gherkin.
pub const KEYWORDS: [&str; 5] = ["Given", "When", "Then", "And", "But"];

/// The tags, without their `@`, that would skip a scenario or a feature. The
/// contract has no skip: a feature carrying one does not compile.
pub const SKIP_TAGS: [&str; 3] = ["wip", "skip", "ignore"];

/// The features the table does not compile: the object, credential-object,
/// client-constructor, client-identity, cookie-jar, error-violation, plan-refusal, typed-error, list-collect,
/// host-interface, host-navigation, static-object, root-member,
/// object-property, call-env, client-header, source-refusal, enum-name, opener-size and test-only contracts, whose stateful handles,
/// caller-implemented interfaces and test-only exports are driven through
/// literal steps (the Rust lane through its cucumber targets, the TypeScript
/// lane through `tests/sdk-call/typescript`, and for `sdk_host_interface` and
/// `sdk_test_only` through the Rust cucumber target over its wire). No program
/// is compiled for them, no golden is recorded and no generator plans them.
pub const LITERAL_STEP_FEATURES: [&str; 32] = [
    "sdk_client_constructor",
    "sdk_client_constructor_fault",
    "sdk_client_identity",
    "sdk_client_identity_fault",
    "sdk_cookie_jar",
    "sdk_enum_names",
    "sdk_credential_peers",
    "sdk_error_violations",
    "sdk_plan_refusal",
    "sdk_host_interface",
    "sdk_host_interface_fault",
    "sdk_host_navigation",
    "sdk_list_collect",
    "sdk_npm_bin",
    "sdk_opener_size",
    "sdk_peer_opener",
    "sdk_peer_refusal",
    "sdk_root_members",
    "sdk_runtime_sql",
    "sdk_object_property",
    "sdk_call_env",
    "sdk_static_object",
    "sdk_source_refusal",
    "sdk_client_header",
    "sdk_locale",
    "sdk_locale_fault",
    "sdk_object",
    "sdk_object_credential",
    "sdk_object_hold",
    "sdk_object_release",
    "sdk_test_only",
    "sdk_typed_errors",
];

/// Why a feature does not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// No row matches the step text.
    Unmatched(String),
    /// More than one row matches the step text.
    Ambiguous(String, Vec<&'static str>),
    /// A row cannot lower its step: the text names something no earlier step
    /// set up, or a capture is malformed.
    Build(String),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unmatched(text) => write!(f, "no row matches the step `{text}`"),
            Self::Ambiguous(text, patterns) => {
                write!(f, "the step `{text}` matches {patterns:?}")
            }
            Self::Build(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for CompileError {}

/// What the server does to the request it holds at the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    /// The caller is switched to another subject of the same organization.
    Switch(String),
    /// The credential source answers another `authorization`.
    Bearer(String),
}

/// A spawned read the steps call "the pending read".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// The `spawn` outcome.
    pub id: OpId,
    /// Whether the read is held at the gate, and so must be released.
    pub gated: bool,
}

/// The SDK a tab of the browser lane holds, and how it was opened, so a reload
/// of the page can open the same one again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSdk {
    /// The `browser.open` outcome.
    pub id: OpId,
    /// The base address it was opened at.
    pub base: BrowserBase,
    /// Whether the session passed an in-memory durable store.
    pub in_memory_store: bool,
}

/// The registers of one scenario.
#[derive(Debug, Default)]
pub struct Regs {
    pub(crate) counter: usize,
    /// The SDK the calls of the scenario go through, once opened.
    pub sdk: Option<OpId>,
    /// The SDK the scenario opened on purpose ("the opened SDK").
    pub opened: Option<OpId>,
    /// The SDK opened at another address of the server.
    pub alt: Option<OpId>,
    /// The page size the numbers client defaults to.
    pub default_page_size: Option<u32>,
    /// "The list".
    pub list: Option<OpId>,
    /// The span the list exposed when it was opened.
    pub list_span: Option<OpId>,
    /// Who the caller was when the list was opened.
    pub list_owner: Option<Identity>,
    /// "The first page".
    pub first_page: Option<OpId>,
    /// "The watch".
    pub watch: Option<OpId>,
    /// "The batch".
    pub batch: Option<OpId>,
    /// "The pending read".
    pub pending: Option<Pending>,
    /// The latest outcome that can be a refusal.
    pub last: Option<OpId>,
    /// The latest outcome that is a value, a batch or a list of them.
    pub value: Option<OpId>,
    /// How many ticks the events server streams.
    pub ticks: u32,
    /// The latest static answer.
    pub answer: Option<OpId>,
    /// The `traceparent` of the caller's trace.
    pub trace: Option<String>,
    /// The caller now.
    pub caller: Option<Identity>,
    /// Every caller whose walk filled the revision cache, in order.
    pub cache_owners: Vec<Identity>,
    /// What the server does to the request it holds.
    pub trigger: Option<Trigger>,
    /// Whether the step being lowered is a `When`.
    pub in_when: bool,
    /// The views the steps opened, in order: "the view" is the first.
    pub views: Vec<OpId>,
    /// "The label" of the view, once a step read it.
    pub label: Option<OpId>,
    /// "The reloaded view".
    pub reloaded: Option<OpId>,
    /// The calls one step made together, each judged on its own.
    pub calls: Vec<OpId>,
    /// The tab of the browser lane the ops run in; none outside that lane.
    pub tab: Option<String>,
    /// The SDK each tab holds, by the tab's name.
    pub tab_sdks: BTreeMap<String, TabSdk>,
    /// The session the latest `browser.open_session` opened.
    pub session: Option<OpId>,
}

impl Regs {
    /// A fresh op id.
    pub fn fresh(&mut self) -> OpId {
        self.counter += 1;
        format!("o{}", self.counter)
    }

    /// The caller now.
    ///
    /// # Errors
    /// When no step named a caller.
    pub fn who(&self) -> Result<Identity, CompileError> {
        self.caller
            .clone()
            .ok_or_else(|| CompileError::Build("no step named the caller before this one".into()))
    }

    /// The SDK of the scenario, opened at the server when no step opened it.
    pub fn sdk(&mut self, ops: &mut Vec<Op>) -> OpId {
        if let Some(sdk) = &self.sdk {
            return sdk.clone();
        }
        let id = self.fresh();
        ops.push(Op::Open {
            id: id.clone(),
            base: Base::Server,
            default_page_size: self.default_page_size,
        });
        self.sdk = Some(id.clone());
        id
    }

    /// Pushes `op`, an op with an outcome that can be a refusal, and makes it
    /// "the latest". When the server holds a trigger, the op runs while the
    /// request is held: spawn, await the gate, act, release, join.
    ///
    /// # Errors
    /// When the trigger needs a caller no step named.
    pub fn place(&mut self, ops: &mut Vec<Op>, op: Op) -> Result<OpId, CompileError> {
        let trigger = if self.in_when {
            self.trigger.take()
        } else {
            None
        };
        let outcome = match trigger {
            None => op.id().map(str::to_owned).unwrap_or_default(),
            Some(trigger) => {
                let pending = self.fresh();
                let joined = self.fresh();
                let who = self.who()?;
                ops.push(Op::Spawn {
                    id: pending.clone(),
                    run: Box::new(op),
                });
                ops.push(Op::GateAwaitHeld);
                ops.push(match trigger {
                    Trigger::Switch(subject) => Op::HostCaller {
                        subject,
                        org: who.org,
                        bearer: None,
                    },
                    Trigger::Bearer(bearer) => Op::HostCaller {
                        subject: who.subject,
                        org: who.org,
                        bearer: Some(bearer),
                    },
                });
                ops.push(Op::GateRelease);
                ops.push(Op::Join {
                    id: joined.clone(),
                    of: pending,
                });
                self.last = Some(joined.clone());
                return Ok(joined);
            }
        };
        ops.push(op);
        self.last = Some(outcome.clone());
        Ok(outcome)
    }

    /// The register `of`, or the error naming what is missing.
    ///
    /// # Errors
    /// When the register is empty.
    pub fn need(register: &Option<OpId>, what: &str) -> Result<OpId, CompileError> {
        register
            .clone()
            .ok_or_else(|| CompileError::Build(format!("no earlier step set up {what}")))
    }
}

/// One scenario of a parsed feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The title.
    pub title: String,
    /// The [`slug`] of the title, numbered where rows of one outline collide.
    pub slug: String,
    /// The line of the `Scenario:` keyword, one-based.
    pub line: usize,
    /// `(keyword, text)` of each step.
    pub steps: Vec<(String, String)>,
}

/// The cells of an `Examples:` table line. As in Gherkin, `\|` is a pipe
/// within a cell, `\\` a backslash and `\n` a line break; any other backslash
/// is kept as written.
fn table_cells(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars().skip(1);
    while let Some(c) = chars.next() {
        match c {
            '|' => cells.push(std::mem::take(&mut cell).trim().to_owned()),
            '\\' => match chars.next() {
                Some('n') => cell.push('\n'),
                Some(escaped @ ('|' | '\\')) => cell.push(escaped),
                Some(other) => cell.extend(['\\', other]),
                None => cell.push('\\'),
            },
            c => cell.push(c),
        }
    }
    cells
}

/// The scenarios of a feature file: its tags, comments and prose are skipped.
/// The steps of the `Background:` open every scenario of the feature.
/// A `Scenario Outline:` expands into one scenario per row of its `Examples:`
/// table, each `<column>` replaced by the row's cell.
#[must_use]
pub fn parse_feature(text: &str) -> Vec<Parsed> {
    let mut scenarios: Vec<Parsed> = Vec::new();
    // The table of each outline: its header and its rows, by scenario index.
    let mut tables: BTreeMap<usize, (Vec<String>, Vec<Vec<String>>)> = BTreeMap::new();
    let mut in_examples = false;
    let mut background: Vec<(String, String)> = Vec::new();
    let mut in_background = false;
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.starts_with("Background:") {
            in_background = true;
            continue;
        }
        let title = line
            .strip_prefix("Scenario:")
            .map(|title| (title, false))
            .or_else(|| {
                line.strip_prefix("Scenario Outline:")
                    .map(|title| (title, true))
            });
        if let Some((title, outline)) = title {
            in_examples = false;
            in_background = false;
            scenarios.push(Parsed {
                title: title.trim().to_owned(),
                slug: slug(title),
                line: index + 1,
                steps: Vec::new(),
            });
            if outline {
                tables.insert(scenarios.len() - 1, (Vec::new(), Vec::new()));
            }
            continue;
        }
        if in_background {
            for keyword in KEYWORDS {
                if let Some(step) = line.strip_prefix(keyword).and_then(|r| r.strip_prefix(' ')) {
                    background.push((keyword.to_owned(), step.trim().to_owned()));
                }
            }
            continue;
        }
        let Some(current) = scenarios.last_mut() else {
            continue;
        };
        if line.starts_with("Examples:") {
            in_examples = true;
            continue;
        }
        if in_examples && line.starts_with('|') {
            let cells = table_cells(line);
            if let Some((header, rows)) = tables.get_mut(&(scenarios.len() - 1)) {
                if header.is_empty() {
                    *header = cells;
                } else {
                    rows.push(cells);
                }
            }
            continue;
        }
        for keyword in KEYWORDS {
            if let Some(step) = line.strip_prefix(keyword).and_then(|r| r.strip_prefix(' ')) {
                current
                    .steps
                    .push((keyword.to_owned(), step.trim().to_owned()));
            }
        }
    }
    for scenario in &mut scenarios {
        scenario.steps.splice(0..0, background.iter().cloned());
    }
    let mut expanded = Vec::new();
    for (index, scenario) in scenarios.into_iter().enumerate() {
        let Some((header, rows)) = tables.remove(&index) else {
            expanded.push(scenario);
            continue;
        };
        let mut taken = BTreeMap::new();
        for row in rows {
            let fill = |text: &str| {
                header
                    .iter()
                    .zip(&row)
                    .fold(text.to_owned(), |text, (name, cell)| {
                        text.replace(&format!("<{name}>"), cell)
                    })
            };
            let title = format!("{} [{}]", scenario.title, row.join(", "));
            expanded.push(Parsed {
                slug: row_slug(&title, &mut taken),
                title,
                line: scenario.line,
                steps: scenario
                    .steps
                    .iter()
                    .map(|(keyword, step)| (keyword.clone(), fill(step)))
                    .collect(),
            });
        }
    }
    expanded
}

/// Whether `tag` (without its `@`) names a language rather than a behaviour:
/// `<word>-only` or `not-<word>`.
fn is_language_tag(tag: &str) -> bool {
    (tag.len() > "-only".len() && tag.ends_with("-only"))
        || (tag.len() > "not-".len() && tag.starts_with("not-"))
}

/// Refuses a feature whose tags skip something or select a language. Scope
/// comes from [`scope`] alone; a feature, scenario or rule carries no
/// language tag.
///
/// # Errors
/// When a tag would skip a scenario or a feature, or is of the form
/// `@<word>-only` or `@not-<word>`; the message names the tag and the line.
pub fn refuse_tags(text: &str) -> Result<(), CompileError> {
    for (index, line) in text.lines().map(str::trim).enumerate() {
        if !line.starts_with('@') {
            continue;
        }
        for tag in line
            .split_whitespace()
            .filter_map(|tag| tag.strip_prefix('@'))
        {
            if SKIP_TAGS.contains(&tag) {
                return Err(CompileError::Build(format!(
                    "line {}: `@{tag}` skips what it tags; nothing in the contract is skipped",
                    index + 1
                )));
            }
            if is_language_tag(tag) {
                return Err(CompileError::Build(format!(
                    "line {}: language tag @{tag} is not a selector; scope comes from SPEC.md and the members file",
                    index + 1
                )));
            }
        }
    }
    Ok(())
}

/// The targets whose lane runs the feature at `feature_path`: the targets of
/// the one `SPEC.md` `sdk_surfaces` stanza whose `contract` is the feature,
/// united with the targets of every members-file surface entry whose
/// `contract` is the feature. `members_files` are the texts of the
/// `docs/sdkspec-*.members.toml` files.
///
/// A members file without `[[surfaces]]` declares one entry: its `surface`,
/// the `SPEC.md` contract of that surface, and its top-level `targets`.
///
/// # Errors
/// `orphan feature`, `two surfaces own <F>`, `members surface <id> has no
/// SPEC.md stanza` and `members contract differs from SPEC.md for <id>`.
pub fn scope(
    feature_path: &str,
    spec_md: &str,
    members_files: &[&str],
) -> Result<BTreeSet<String>, CompileError> {
    let stanzas = spec_stanzas(spec_md)?;
    let owners: Vec<&SpecStanza> = stanzas
        .iter()
        .filter(|stanza| stanza.contract == feature_path)
        .collect();
    let mut targets: BTreeSet<String> = BTreeSet::new();
    match owners.as_slice() {
        [] => {
            return Err(CompileError::Build(format!(
                "{feature_path}: orphan feature; no SPEC.md sdk_surfaces stanza names it as its contract"
            )));
        }
        [one] => targets.extend(one.targets.iter().cloned()),
        _ => {
            return Err(CompileError::Build(format!(
                "{feature_path}: two surfaces own {feature_path}"
            )));
        }
    }
    for file in members_files {
        for entry in members_surfaces(file) {
            let Some(stanza) = stanzas.iter().find(|stanza| stanza.id == entry.id) else {
                return Err(CompileError::Build(format!(
                    "members surface {} has no SPEC.md stanza",
                    entry.id
                )));
            };
            if entry.contract.as_deref().unwrap_or(&stanza.contract) != stanza.contract {
                return Err(CompileError::Build(format!(
                    "members contract differs from SPEC.md for {}",
                    entry.id
                )));
            }
            if stanza.contract == feature_path {
                targets.extend(entry.targets);
            }
        }
    }
    Ok(targets)
}

/// One `SPEC.md` `sdk_surfaces` stanza, reduced to what scope reads.
struct SpecStanza {
    id: String,
    contract: String,
    targets: Vec<String>,
}

/// One surface a members file declares.
struct MembersSurface {
    id: String,
    contract: Option<String>,
    targets: Vec<String>,
}

fn unquote(value: &str) -> String {
    value
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .to_owned()
}

/// The YAML front matter of a `SPEC.md`: the text between a leading `---` line
/// and the next one. A text without the fence is YAML throughout.
fn front_matter(spec_md: &str) -> &str {
    let Some(rest) = spec_md.strip_prefix("---\n") else {
        return spec_md;
    };
    match rest.find("\n---") {
        Some(end) => &rest[..=end],
        None => rest,
    }
}

/// The stanzas of the top-level `sdk_surfaces:` mapping of `SPEC.md`. A target
/// is a key of the stanza's `targets` mapping, whether its value is written in
/// block or flow style.
fn spec_stanzas(spec_md: &str) -> Result<Vec<SpecStanza>, CompileError> {
    let document: serde_yaml::Value = serde_yaml::from_str(front_matter(spec_md))
        .map_err(|why| CompileError::Build(format!("SPEC.md front matter is not YAML: {why}")))?;
    let text = |value: &serde_yaml::Value| value.as_str().map(str::to_owned);
    let Some(surfaces) = document
        .get("sdk_surfaces")
        .and_then(serde_yaml::Value::as_mapping)
    else {
        return Ok(Vec::new());
    };
    Ok(surfaces
        .iter()
        .filter_map(|(id, stanza)| {
            Some(SpecStanza {
                id: text(id)?,
                contract: stanza.get("contract").and_then(text).unwrap_or_default(),
                targets: stanza
                    .get("targets")
                    .and_then(serde_yaml::Value::as_mapping)
                    .map(|targets| targets.keys().filter_map(text).collect())
                    .unwrap_or_default(),
            })
        })
        .collect())
}

fn toml_list(value: &str) -> Vec<String> {
    value
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(unquote)
        .filter(|item| !item.is_empty())
        .collect()
}

/// The surfaces a members file declares: its `[[surfaces]]` entries, or the
/// one its top-level `surface` and `targets` keys stand for.
fn members_surfaces(text: &str) -> Vec<MembersSurface> {
    let mut entries: Vec<MembersSurface> = Vec::new();
    let mut top = MembersSurface {
        id: String::new(),
        contract: None,
        targets: Vec::new(),
    };
    let mut in_entry = false;
    let mut in_top = true;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_top = false;
            in_entry = line == "[[surfaces]]";
            if in_entry {
                entries.push(MembersSurface {
                    id: String::new(),
                    contract: None,
                    targets: Vec::new(),
                });
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let target = if in_entry {
            entries.last_mut()
        } else if in_top {
            Some(&mut top)
        } else {
            None
        };
        let Some(target) = target else { continue };
        match (key, in_entry) {
            ("id", true) | ("surface", false) => target.id = unquote(value),
            ("contract", true) => target.contract = Some(unquote(value)),
            ("targets", _) => target.targets = toml_list(value),
            _ => {}
        }
    }
    if entries.is_empty() && !top.id.is_empty() {
        entries.push(top);
    }
    entries
}

/// A title as an identifier: lower case, one underscore between words.
#[must_use]
pub fn slug(title: &str) -> String {
    title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("_")
}

/// The slug of an outline row's `title`. A row whose title differs from an
/// earlier row's only in what [`slug`] drops takes the next free number, so no
/// two such rows share a golden file, on any filesystem. Rows of one title keep
/// one slug and stay refused as duplicates.
fn row_slug(title: &str, taken: &mut BTreeMap<String, String>) -> String {
    let plain = slug(title);
    let mut name = plain.clone();
    let mut next = 2;
    while taken.get(&name).is_some_and(|held| held != title) {
        name = format!("{plain}_{next}");
        next += 1;
    }
    taken.insert(name.clone(), title.to_owned());
    name
}

/// The result of compiling a feature.
#[derive(Debug)]
pub struct Compiled {
    /// The program.
    pub program: Program,
    /// Which row (index into [`rows`]) built each step, scenario by scenario.
    pub used: Vec<Vec<usize>>,
}

/// The When block of each of `steps`, given as `(keyword, text)`: a `When`
/// opens the next block, `And`/`But` stay in the running one, `Given` and
/// `Then` end it.
fn when_blocks(steps: &[(String, String)]) -> Vec<Option<usize>> {
    let mut next = 0;
    let mut running = None;
    steps
        .iter()
        .map(|(keyword, _)| {
            match keyword.as_str() {
                "When" => {
                    running = Some(next);
                    next += 1;
                }
                "Given" | "Then" => running = None,
                _ => {}
            }
            running
        })
        .collect()
}

/// Compiles the feature `text` named `feature`.
///
/// # Errors
/// When a step matches no row or several, or a row cannot lower it.
pub fn compile_feature(feature: &str, text: &str) -> Result<Compiled, CompileError> {
    let table = rows();
    let patterns = table
        .iter()
        .map(|row| Pattern::new(row.pattern))
        .collect::<Result<Vec<_>, _>>()?;
    let mut scenarios = Vec::new();
    let mut used = Vec::new();
    for parsed in parse_feature(text) {
        let mut regs = Regs::default();
        let mut steps = Vec::new();
        let mut rows_used = Vec::new();
        let mut blocks = when_blocks(&parsed.steps).into_iter();
        for (keyword, step) in &parsed.steps {
            regs.in_when = keyword == "When";
            let found: Vec<(usize, crate::table::Captures)> = patterns
                .iter()
                .enumerate()
                .filter_map(|(index, pattern)| pattern.captures(step).map(|c| (index, c)))
                .collect();
            let (index, captures) = match found.as_slice() {
                [] => return Err(CompileError::Unmatched(step.clone())),
                [one] => one.clone(),
                many => {
                    return Err(CompileError::Ambiguous(
                        step.clone(),
                        many.iter().map(|(i, _)| table[*i].pattern).collect(),
                    ));
                }
            };
            let row: &Row = &table[index];
            let ops = (row.build)(&captures, &mut regs)?;
            steps.push(StepProgram {
                text: step.clone(),
                kind: row.kind,
                when_block: blocks.next().flatten(),
                ops,
            });
            rows_used.push(index);
        }
        scenarios.push(ScenarioProgram {
            slug: parsed.slug,
            title: parsed.title,
            line: parsed.line,
            steps,
        });
        used.push(rows_used);
    }
    Ok(Compiled {
        program: Program {
            schema: PROGRAM_SCHEMA.to_owned(),
            feature: feature.to_owned(),
            scenarios,
        },
        used,
    })
}

/// Whether `op` is a call into the SDK rather than a wait, a release, or the
/// spawn, abandonment or join of another op.
fn is_sdk_call(op: &Op) -> bool {
    op.kind() == OpKind::Sdk
        && !matches!(
            op,
            Op::Wait { .. }
                | Op::Release { .. }
                | Op::Spawn { .. }
                | Op::CallAbort { .. }
                | Op::Join { .. }
        )
}

/// Whether a step of `kind` may build `op`. Gates are legal anywhere; an sdk
/// step may also forget what a cache-filling walk did (fixture and host),
/// switch the caller while the server holds a request, and act on a tab of the
/// browser lane or judge what its origins saw around the call it makes.
fn allowed(kind: Kind, op: &Op) -> bool {
    match (kind, op.kind()) {
        (_, OpKind::Gate)
        | (Kind::Fixture, OpKind::Fixture)
        | (Kind::Host, OpKind::Host)
        | (Kind::Sdk, OpKind::Sdk | OpKind::Expect) => true,
        (Kind::Host, OpKind::Expect) => {
            matches!(
                op,
                Op::ExpectHost { .. } | Op::ExpectTracer { .. } | Op::ExpectSpansOmit { .. }
            )
        }
        (Kind::Sdk, OpKind::Fixture) => is_forget(op),
        (Kind::Sdk, OpKind::Host) => matches!(
            op,
            Op::HostForget
                | Op::HostBaggage { text: None }
                | Op::HostCaller { .. }
                | Op::BrowserTab { .. }
                | Op::BrowserIn { .. }
                | Op::BrowserExpect { .. }
        ),
        _ => false,
    }
}

/// Whether a fixture op only forgets what the fixture saw.
fn is_forget(op: &Op) -> bool {
    matches!(op, Op::Fixture { json } if json["op"] == "forget")
}

/// The fixture ops that judge what the server saw.
const OBSERVATIONS: &[&str] = &[
    "count",
    "page_size",
    "budget",
    "no_budget",
    "budget_shrinks",
    "traceparent_valid",
    "traceparent_in",
    "baggage",
    "no_baggage",
    "second_count",
    "page_sizes",
    "alt_connections",
    "credential",
    "credentials",
    "anonymous",
    "seen",
    "aborted",
];

/// Whether `op` observes what the fixture or the host counted.
fn observes(op: &Op) -> bool {
    match op {
        Op::Fixture { json } => json["op"]
            .as_str()
            .is_some_and(|name| OBSERVATIONS.contains(&name)),
        Op::ExpectHost { .. } | Op::ExpectTracer { .. } | Op::ExpectSpansOmit { .. } => true,
        _ => false,
    }
}

/// The ways `compiled` breaks the validator; empty when it is sound.
#[must_use]
pub fn validate(compiled: &Compiled) -> Vec<String> {
    let table = rows();
    let mut problems = Vec::new();
    let mut seen = vec![false; table.len()];
    for (scenario, rows_used) in compiled.program.scenarios.iter().zip(&compiled.used) {
        for index in rows_used {
            seen[*index] = true;
        }
        for step in &scenario.steps {
            for op in &step.ops {
                if !allowed(step.kind, op) {
                    problems.push(format!(
                        "{}: `{}` is a {:?} step that builds {:?}",
                        scenario.slug,
                        step.text,
                        step.kind,
                        op.kind()
                    ));
                }
            }
        }
        let ops: Vec<&Op> = scenario.steps.iter().flat_map(|s| s.ops.iter()).collect();
        if !ops.iter().any(|op| is_sdk_call(op)) {
            problems.push(format!("{}: no sdk op", scenario.slug));
        }
        if let Some(cache) = ops
            .iter()
            .position(|op| matches!(op, Op::ExpectCache { .. }))
        {
            if ops[cache..].iter().any(|op| observes(op)) {
                problems.push(format!(
                    "{}: an observation follows expect.cache, which sends requests",
                    scenario.slug
                ));
            }
        }
    }
    for (index, row) in table.iter().enumerate() {
        if !seen[index] {
            problems.push(format!("unused row `{}`", row.pattern));
        }
    }
    problems
}

/// The ways one feature `compiled` breaks the validator, leaving out the rows
/// of the table it does not use: whether every row is used is a property of
/// the whole corpus, not of one feature.
#[must_use]
pub fn validate_feature(compiled: &Compiled) -> Vec<String> {
    validate(compiled)
        .into_iter()
        .filter(|problem| !problem.starts_with("unused row"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_when_block_runs_from_its_when_to_the_next_given_or_then() {
        let steps: Vec<(String, String)> = [
            "Given", "When", "And", "But", "Then", "And", "When", "When", "Given", "And",
        ]
        .map(|keyword| (keyword.to_owned(), String::new()))
        .into();
        let (a, b, c) = (Some(0), Some(1), Some(2));
        assert_eq!(
            when_blocks(&steps),
            [None, a, a, a, None, None, b, c, None, None]
        );
    }
    use crate::program::HostSessionMember;

    const SDK_CALL: &str = include_str!("../../tests/sdk-call/features/sdk_call.feature");
    const SDK_OBJECT: &str = include_str!("../../tests/sdk-call/features/sdk_object.feature");
    const SDK_HOST_CAPABILITY: &str =
        include_str!("../../tests/sdk-call/features/sdk_host_capability.feature");
    const SDK_BROWSER_HOST: &str =
        include_str!("../../tests/sdk-browser/features/sdk_browser_host.feature");
    const SDK_FLEET_IDENTITY: &str =
        include_str!("../../tests/sdk-call/features/sdk_fleet_identity.feature");
    const SDK_CLIENT_MODULE: &str =
        include_str!("../../tests/sdk-call/features/sdk_client_module.feature");
    const SDK_OBJECT_HOLD: &str =
        include_str!("../../tests/sdk-call/features/sdk_object_hold.feature");
    const SDK_OBJECT_RELEASE: &str =
        include_str!("../../tests/sdk-call/features/sdk_object_release.feature");
    const SDK_ERROR_CATALOGS: &str =
        include_str!("../../tests/sdk-call/features/sdk_error_catalogs.feature");
    const SDK_ERROR_CATALOGS_LOADING: &str =
        include_str!("../../tests/sdk-call/features/sdk_error_catalogs_loading.feature");

    #[test]
    fn a_feature_parses_into_scenarios_and_steps() {
        let parsed = parse_feature(
            "Feature: f\n  prose Given not a step\n  @tag\n  Scenario: A b-c\n    Given x\n    And y z\n    # Then no\n    When w\n",
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "A b-c");
        assert_eq!(parsed[0].line, 4);
        assert_eq!(
            parsed[0].steps,
            vec![
                ("Given".to_owned(), "x".to_owned()),
                ("And".to_owned(), "y z".to_owned()),
                ("When".to_owned(), "w".to_owned()),
            ]
        );
        assert_eq!(slug("A part-cursor, the 1st!"), "a_part_cursor_the_1st");
    }

    #[test]
    fn outline_rows_that_would_share_a_golden_are_numbered() {
        let parsed = parse_feature(
            "Scenario Outline: o\n  When <v>\n  Examples:\n    | v   |\n    | bag |\n    | Bag |\n    | BAG |\n    | Bag |\n    | box |\n",
        );
        let slugs: Vec<&str> = parsed.iter().map(|row| row.slug.as_str()).collect();
        assert_eq!(slugs, ["o_bag", "o_bag_2", "o_bag_3", "o_bag_2", "o_box"]);
    }

    #[test]
    fn the_background_opens_every_scenario() {
        let parsed = parse_feature(
            "Feature: f\n  Background:\n    Given b\n    And c\n\n  Scenario: One\n    When x\n\n  Scenario Outline: Two\n    When <v>\n    Examples:\n      | v |\n      | y |\n",
        );
        assert_eq!(parsed.len(), 2);
        for scenario in &parsed {
            assert_eq!(
                scenario.steps[..2],
                [
                    ("Given".to_owned(), "b".to_owned()),
                    ("And".to_owned(), "c".to_owned()),
                ]
            );
        }
        assert_eq!(parsed[0].steps.len(), 3);
        assert_eq!(parsed[1].steps[2], ("When".to_owned(), "y".to_owned()));
    }

    #[test]
    fn a_language_tag_is_refused_with_its_line() {
        for (text, tag) in [
            ("@library @ts-sdk-only\nFeature: F\n", "ts-sdk-only"),
            ("Feature: F\n  @swift-only\n  Scenario: S\n", "swift-only"),
            ("Feature: F\n  @not-rust\n  Scenario: S\n", "not-rust"),
        ] {
            let error = refuse_tags(text).unwrap_err();
            assert!(
                matches!(&error, CompileError::Build(why)
                    if why.contains(&format!("@{tag} is not a selector")) && why.contains("line ")),
                "{error}"
            );
        }
        assert_eq!(refuse_tags("@library @sdk-call\nFeature: F\n"), Ok(()));
    }

    #[test]
    fn a_skip_tag_on_a_feature_or_a_scenario_is_an_error() {
        for text in [
            "@wip\nFeature: F\n",
            "@library @skip\nFeature: F\n",
            "Feature: F\n  @ignore\n  Scenario: S\n",
            "Feature: F\n  @sdk-call @wip\n  Scenario: S\n",
        ] {
            let error = refuse_tags(text).unwrap_err();
            assert!(matches!(error, CompileError::Build(why) if why.contains("skips")));
        }
    }

    const SPEC: &str = "sdk_languages: [rust]\nsdk_surfaces:\n  alpha:\n    contract: f/a.feature\n    l2_methods:\n      x: 1\n    targets:\n      rust:\n        delivery: package\n      typescript:\n        delivery: package\n  beta:\n    contract: f/b.feature\n    targets:\n      typescript:\n        delivery: package\n  gamma:\n    contract: f/dup.feature\n    targets:\n      rust:\n        delivery: package\n  delta:\n    contract: f/dup.feature\n    targets:\n      rust:\n        delivery: package\ninternal_behavior_owners:\n  - feature: f/zzz.feature\n";

    fn set(targets: &[&str]) -> BTreeSet<String> {
        targets.iter().map(|t| (*t).to_owned()).collect()
    }

    #[test]
    fn scope_is_the_union_of_spec_and_members() {
        let implicit = "schema = \"bones.sdk.members.v1\"\nsurface = \"alpha\"\ntargets = [\"kotlin\", \"typescript\"]\n[kotlin.\"x.y\"]\nmember = \"m\"\n";
        assert_eq!(
            scope("f/a.feature", SPEC, &[implicit]),
            Ok(set(&["rust", "typescript", "kotlin"]))
        );
        assert_eq!(
            scope("f/b.feature", SPEC, &[implicit]),
            Ok(set(&["typescript"]))
        );
        let explicit = "surface = \"alpha\"\ntargets = [\"go\"]\n[[surfaces]]\nid = \"beta\"\ncontract = \"f/b.feature\"\ntargets = [\"dart\", \"go\"]\n[go.\"x.y\"]\nmember = \"m\"\n";
        assert_eq!(
            scope("f/b.feature", SPEC, &[explicit]),
            Ok(set(&["typescript", "dart", "go"]))
        );
        assert_eq!(
            scope("f/a.feature", SPEC, &[explicit]),
            Ok(set(&["rust", "typescript"]))
        );
    }

    #[test]
    fn spec_stanzas_read_block_and_flow_style_targets() {
        let spec = "---\nservice: x\nsdk_surfaces:\n  block:\n    contract: f/block.feature\n    targets:\n      rust:\n        delivery: package\n      \"typescript\":\n        delivery: package\n  flow:\n    contract: \"f/flow.feature\"\n    targets:\n      rust: {delivery: package, packages: [a, b]}\n      kotlin: {delivery: member}\n  bare:\n    contract: f/bare.feature\n---\n# body\nsdk_surfaces: not yaml: [\n";
        let stanzas = spec_stanzas(spec).unwrap();
        let view: Vec<(&str, &str, Vec<&str>)> = stanzas
            .iter()
            .map(|s| {
                (
                    s.id.as_str(),
                    s.contract.as_str(),
                    s.targets.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            view,
            vec![
                ("block", "f/block.feature", vec!["rust", "typescript"]),
                ("flow", "f/flow.feature", vec!["rust", "kotlin"]),
                ("bare", "f/bare.feature", vec![]),
            ]
        );
        assert_eq!(
            scope("f/flow.feature", spec, &[]),
            Ok(set(&["rust", "kotlin"]))
        );
    }

    #[test]
    fn spec_stanzas_refuse_invalid_yaml_and_tolerate_a_missing_mapping() {
        let error = spec_stanzas("sdk_surfaces: [\n").err().unwrap();
        assert!(matches!(error, CompileError::Build(why) if why.contains("not YAML")));
        assert!(spec_stanzas("service: x\n").unwrap().is_empty());
        assert!(spec_stanzas("---\nservice: x\n").unwrap().is_empty());
    }

    #[test]
    fn scope_refuses_orphans_double_owners_and_bad_members() {
        let why = |result: Result<BTreeSet<String>, CompileError>| match result {
            Err(CompileError::Build(why)) => why,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert!(why(scope("f/zzz.feature", SPEC, &[])).contains("orphan feature"));
        assert!(why(scope("f/dup.feature", SPEC, &[])).contains("two surfaces own f/dup.feature"));
        let unknown =
            "[[surfaces]]\nid = \"nope\"\ncontract = \"f/a.feature\"\ntargets = [\"go\"]\n";
        assert!(
            why(scope("f/a.feature", SPEC, &[unknown]))
                .contains("members surface nope has no SPEC.md stanza")
        );
        let differs =
            "[[surfaces]]\nid = \"beta\"\ncontract = \"f/a.feature\"\ntargets = [\"go\"]\n";
        assert!(
            why(scope("f/a.feature", SPEC, &[differs]))
                .contains("members contract differs from SPEC.md for beta")
        );
    }

    #[test]
    fn a_step_no_row_matches_is_refused() {
        let error = compile_feature("f", "Scenario: s\n  Given nothing like it\n").unwrap_err();
        assert_eq!(error, CompileError::Unmatched("nothing like it".into()));
    }

    #[test]
    fn a_step_that_needs_an_earlier_step_says_which() {
        let error = compile_feature(
            "f",
            "Scenario: s\n  Then every request the server saw carried the caller's credential\n",
        )
        .unwrap_err();
        assert!(matches!(error, CompileError::Build(why) if why.contains("caller")));
    }

    fn lowered(steps: &str) -> Vec<Op> {
        compile_feature("f", &format!("Scenario: s\n{steps}"))
            .expect("every step has a row")
            .program
            .scenarios
            .remove(0)
            .steps
            .into_iter()
            .flat_map(|step| step.ops)
            .collect()
    }

    #[test]
    fn leaving_a_list_is_proven_by_one_more_read() {
        let ops = lowered(
            "  Given the SDK caller is \"ada\" of organization \"acme\"\n  When the caller walks the numbers list by items and leaves after 2 items\n  Then the list gives nothing after the caller left\n",
        );
        assert!(matches!(
            &ops[ops.len() - 2..],
            [Op::ListNext { of: read, .. }, Op::ExpectOver { of: over }] if read == over
        ));
    }

    #[test]
    fn a_watch_is_proven_over_by_one_more_read() {
        for step in [
            "the watch gives nothing after the caller left",
            "the watch has ended",
        ] {
            let ops = lowered(&format!(
                "  Given the SDK caller is \"ada\" of organization \"acme\"\n  When the caller watches the events through the SDK and leaves after 1 ticks\n  Then {step}\n"
            ));
            assert!(
                matches!(
                    &ops[ops.len() - 2..],
                    [Op::WatchNext { of: read, .. }, Op::ExpectOver { of: over }] if read == over
                ),
                "{step}: {ops:?}"
            );
        }
    }

    #[test]
    fn the_callers_written_credential_is_sent_in_the_fixtures_grammar() {
        let ops = lowered(
            "  Given the SDK caller is \"ada\" of organization \"acme\"\n  Then the requests the server saw carried the credentials \"Bearer caller,Bearer refreshed\" in order\n",
        );
        assert!(matches!(
            ops.last(),
            Some(Op::Fixture { json }) if json["eq"]
                == serde_json::json!(["Bearer bones:ada:acme", "Bearer refreshed"])
        ));
    }

    #[test]
    fn a_filled_revision_cache_has_an_sdk_of_its_own_and_a_filled_session_keeps_it() {
        let opens = |step: &str| {
            lowered(&format!(
                "  Given the SDK caller is \"ada\" of organization \"acme\"\n  And {step}\n  And {step}\n"
            ))
            .iter()
            .filter(|op| matches!(op, Op::Open { .. }))
            .count()
        };
        assert_eq!(opens("the revision cache holds the numbers list"), 2);
        assert_eq!(
            opens("the revision cache holds the parts of the widget \"w1\""),
            2
        );
        assert_eq!(opens("the caller's session holds the numbers list"), 1);
    }

    #[test]
    fn the_sdk_call_feature_compiles_and_validates() {
        let compiled = compile_feature("sdk_call", SDK_CALL).expect("every step has a row");
        assert_eq!(compiled.program.scenarios.len(), 125);
        let problems = validate_feature(&compiled);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn a_feature_is_not_judged_on_the_rows_it_leaves_unused() {
        let mut compiled = compile_feature("sdk_call", SDK_CALL).expect("every step has a row");
        assert!(
            validate(&compiled)
                .iter()
                .any(|problem| problem.starts_with("unused row `"))
        );
        assert_eq!(validate_feature(&compiled), Vec::<String>::new());
        let slug = compiled.program.scenarios[0].slug.clone();
        for step in &mut compiled.program.scenarios[0].steps {
            step.ops.clear();
        }
        assert_eq!(validate_feature(&compiled), [format!("{slug}: no sdk op")]);
    }

    #[test]
    fn the_object_features_compile_validate_and_use_every_row_with_the_rest() {
        let compiled = [
            compile_feature("sdk_call", SDK_CALL),
            compile_feature("sdk_object", SDK_OBJECT),
            compile_feature("sdk_object_release", SDK_OBJECT_RELEASE),
            compile_feature("sdk_error_catalogs", SDK_ERROR_CATALOGS),
            compile_feature("sdk_error_catalogs_loading", SDK_ERROR_CATALOGS_LOADING),
            compile_feature("sdk_host_capability", SDK_HOST_CAPABILITY),
            compile_feature("sdk_browser_host", SDK_BROWSER_HOST),
            compile_feature("sdk_fleet_identity", SDK_FLEET_IDENTITY),
            compile_feature("sdk_client_module", SDK_CLIENT_MODULE),
            compile_feature("sdk_object_hold", SDK_OBJECT_HOLD),
        ]
        .map(|compiled| compiled.expect("every step has a row"));
        assert_eq!(compiled[1].program.scenarios.len(), 8);
        assert_eq!(compiled[2].program.scenarios.len(), 6);
        // 6 plain scenarios and the 29 locales of the outline.
        assert_eq!(compiled[3].program.scenarios.len(), 35);
        // 4 plain scenarios and the 28 non-English locales of the outline.
        assert_eq!(compiled[4].program.scenarios.len(), 32);
        assert_eq!(compiled[5].program.scenarios.len(), 1);
        assert_eq!(compiled[6].program.scenarios.len(), 13);
        assert_eq!(compiled[7].program.scenarios.len(), 2);
        assert_eq!(compiled[8].program.scenarios.len(), 3);
        assert_eq!(compiled[9].program.scenarios.len(), 3);
        let table = rows();
        let mut used = vec![false; table.len()];
        for one in &compiled {
            for index in one.used.iter().flatten() {
                used[*index] = true;
            }
            let problems = validate_feature(one);
            assert!(problems.is_empty(), "{problems:#?}");
        }
        let unused: Vec<&str> = table
            .iter()
            .zip(&used)
            .filter(|(_, used)| !**used)
            .map(|(row, _)| row.pattern)
            .collect();
        assert!(unused.is_empty(), "{unused:#?}");
    }

    #[test]
    fn an_object_scenario_lowers_to_object_ops_and_judges_each_answer() {
        let ops = lowered(
            "  Given the caller is anonymous\n  And the widgets server has the widget \"w1\" named \"Anvil\" of kind \"tool\"\n  When the caller opens the view of the widget \"w1\" through the SDK\n  Then the label of the view reads \"Anvil (tool)\"\n  And the view is not of the kind \"toy\"\n",
        );
        let names: Vec<String> = ops
            .iter()
            .map(|op| op.head().expect("an op serialises").op)
            .collect();
        assert_eq!(
            names,
            [
                "host.anonymous",
                "fixture",
                "open",
                "object.open",
                "object.sub",
                "object.call",
                "expect.static",
                "object.call",
                "expect.static",
            ]
        );
        assert!(matches!(
            &ops[8],
            Op::ExpectStatic { eq, .. } if eq == &serde_json::json!(false)
        ));
    }

    #[test]
    fn letting_go_of_a_view_while_its_reload_is_pending_releases_between_spawn_and_join() {
        let ops = lowered(
            "  Given the caller is anonymous\n  And the caller has opened the view of the widget \"w1\" through the SDK\n  When the caller reloads the view and lets go of it while the reload is pending\n  Then the reload answers a view named \"Anvil\"\n",
        );
        assert!(matches!(
            &ops[3..6],
            [Op::Spawn { run, .. }, Op::ObjectRelease { .. }, Op::Join { .. }]
                if matches!(run.as_ref(), Op::ObjectCall { method, .. } if method == "reload")
        ));
    }

    #[test]
    fn a_watch_that_takes_a_view_streams_from_the_sdk_with_the_view_as_its_object() {
        let ops = lowered(
            "  Given the caller is anonymous\n  And the events server streams 3 ticks\n  And the caller has opened the view of the widget \"w1\" through the SDK\n  And the caller has opened a watch that takes the view through the SDK\n  When the caller reads the next tick of the watch\n",
        );
        assert!(matches!(
            &ops[2..6],
            [
                Op::Open { id: sdk, .. },
                Op::ObjectOpen { id: view, .. },
                Op::ObjectStream { id, of, objects, method, .. },
                Op::WatchNext { of: read, .. },
            ] if of == sdk && objects == std::slice::from_ref(view) && method == "watch_view" && read == id
        ));
    }

    #[test]
    fn a_watch_of_a_view_is_read_by_the_watch_ops_and_closing_it_is_judged() {
        let ops = lowered(
            "  Given the caller is anonymous\n  And the events server streams 3 ticks\n  And the caller has opened the view of the widget \"w1\" through the SDK\n  And the caller has watched the view and left after 1 ticks\n  And the caller has opened a watch of the view through the SDK\n  When the caller closes the watches of the view\n  And the caller reads the next tick of the watch\n",
        );
        let names: Vec<String> = ops
            .iter()
            .map(|op| op.head().expect("an op serialises").op)
            .collect();
        assert_eq!(
            names,
            [
                "host.anonymous",
                "fixture",
                "open",
                "object.open",
                "object.stream",
                "watch.collect",
                "object.stream",
                "object.call",
                "expect.no_error",
                "watch.next",
            ]
        );
        assert!(matches!(
            (&ops[6], &ops[9]),
            (Op::ObjectStream { id, .. }, Op::WatchNext { of, .. }) if id == of
        ));
    }

    #[test]
    fn a_step_about_the_view_before_one_is_opened_says_so() {
        let error = compile_feature("f", "Scenario: s\n  When the caller lets go of the view\n")
            .unwrap_err();
        assert!(matches!(error, CompileError::Build(why) if why.contains("the view")));
        let error = compile_feature(
            "f",
            "Scenario: s\n  Then each of the three calls is refused with the code \"X\"\n",
        )
        .unwrap_err();
        assert!(matches!(error, CompileError::Build(why) if why.contains("calls")));
    }

    #[test]
    fn an_outline_expands_into_one_scenario_per_example_row() {
        let parsed = parse_feature(
            "Scenario Outline: o\n  When the caller loads the error catalog \"<locale>\"\n\n  Examples:\n    | locale |\n    | fr |\n    | de |\n\nScenario: s\n  When the caller loads the error catalog \"it\"\n",
        );
        let titles: Vec<&str> = parsed.iter().map(|p| p.title.as_str()).collect();
        assert_eq!(titles, ["o [fr]", "o [de]", "s"]);
        assert_eq!(
            parsed[0].steps[0].1,
            "the caller loads the error catalog \"fr\""
        );
        assert_eq!(
            parsed[1].steps[0].1,
            "the caller loads the error catalog \"de\""
        );
        assert_eq!(parsed[2].steps.len(), 1);
    }

    const REFUSED: &str = "  Given the caller is anonymous\n  And the widgets server refuses the widget \"w1\" as \"WIDGET_LOCKED\" with the holder \"ada\"\n  When the caller gets the widget \"w1\" through the SDK\n";

    #[test]
    fn a_rendering_lowers_to_a_render_of_the_refusal_judged_by_its_text_and_hint() {
        let ops = lowered(&format!(
            "{REFUSED}  Then the refusal renders in \"en\" in the time zone \"Asia/Tokyo\" as \"T\" with no hint\n  And the refusal renders in \"fr\" as \"U\" with the hint \"H\"\n"
        ));
        let renders: Vec<&Op> = ops
            .iter()
            .filter(|op| matches!(op, Op::CatalogRender { .. }))
            .collect();
        assert_eq!(renders.len(), 2);
        let Op::CatalogRender {
            of,
            locale,
            time_zone,
            ..
        } = renders[0]
        else {
            unreachable!()
        };
        assert_eq!(
            (locale.as_str(), time_zone.as_deref()),
            ("en", Some("Asia/Tokyo"))
        );
        assert!(
            ops.iter()
                .any(|op| matches!(op, Op::Call { id, .. } if id == of)),
            "the render names the refused call"
        );
        assert!(matches!(
            renders[1],
            Op::CatalogRender { locale, time_zone: None, .. } if locale == "fr"
        ));
        assert!(ops.iter().any(|op| matches!(
            op,
            Op::ExpectValue { fields, .. }
                if fields == &serde_json::json!({"text": "T", "hint": null})
        )));
        assert!(ops.iter().any(|op| matches!(
            op,
            Op::ExpectValue { fields, .. }
                if fields == &serde_json::json!({"text": "U", "hint": "H"})
        )));
    }

    #[test]
    fn a_catalog_title_is_judged_against_the_fixture_catalog_not_a_literal() {
        let ops = lowered(&format!(
            "{REFUSED}  Then the refusal renders in \"de\" as the catalog title of \"WIDGET_LOCKED\" with the holder \"ada\"\n"
        ));
        assert!(ops.iter().any(|op| matches!(
            op,
            Op::ExpectValue { fields, .. }
                if fields == &serde_json::json!({"text": {"$catalog_title": {
                    "code": "WIDGET_LOCKED", "locale": "de", "args": {"holder": "ada"},
                }}})
        )));
    }

    #[test]
    fn a_locale_not_loaded_is_a_format_refusal_with_its_rule() {
        let ops = lowered(&format!(
            "{REFUSED}  Then rendering the refusal in \"de\" is refused with the rule \"locale_not_loaded\"\n"
        ));
        let [
            ..,
            Op::CatalogRender { id, .. },
            Op::ExpectError { of, check },
        ] = ops.as_slice()
        else {
            panic!("a render then its refusal: {ops:#?}");
        };
        assert_eq!(id, of);
        assert_eq!(check.class.as_deref(), Some("format"));
        assert_eq!(check.code.as_deref(), Some("locale_not_loaded"));
    }

    #[test]
    fn a_load_is_one_op_and_a_concurrent_load_is_two_spawned_loads_joined() {
        let ops = lowered("  When the caller loads the error catalog \"fr\"\n");
        assert!(matches!(ops.as_slice(), [Op::CatalogLoad { locale }] if locale == "fr"));
        let ops = lowered(
            "  Given the caller is loading the error catalog \"de\"\n  When the caller loads the error catalog \"de\" while that load is pending\n",
        );
        let spawned = ops
            .iter()
            .filter(|op| {
                matches!(op, Op::Spawn { run, .. }
                if matches!(run.as_ref(), Op::CatalogLoad { locale } if locale == "de"))
            })
            .count();
        assert_eq!(spawned, 2);
        assert_eq!(
            ops.iter()
                .filter(|op| matches!(op, Op::Join { .. }))
                .count(),
            2
        );
        assert_eq!(
            ops.iter()
                .filter(|op| matches!(op, Op::ExpectNoError { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn the_chunk_steps_read_the_imports_and_judge_them_whole() {
        let ops = lowered(
            "  When the caller loads the error catalog \"fr\"\n  Then the catalog chunks imported are the \"bones\" and \"svc\" chunks of \"fr\" and nothing else\n  And no catalog chunk was imported\n  And each catalog chunk of \"de\" was imported once\n",
        );
        let judged: Vec<&serde_json::Value> = ops
            .iter()
            .filter_map(|op| match op {
                Op::ExpectStatic { eq, .. } => Some(eq),
                _ => None,
            })
            .collect();
        assert_eq!(
            judged,
            [
                &serde_json::json!({"bones/fr": 1, "svc/fr": 1}),
                &serde_json::json!({}),
                &serde_json::json!({
                    "bones/de": 1, "api-bones-test-service/de": 1,
                }),
            ]
        );
        assert_eq!(
            ops.iter()
                .filter(|op| matches!(op, Op::CatalogChunks { .. }))
                .count(),
            3
        );
    }

    #[test]
    fn a_rendering_before_any_refusal_says_so() {
        let error = compile_feature(
            "f",
            "Scenario: s\n  Given the caller is anonymous\n  Then the refusal renders in \"en\" as \"T\" with no hint\n",
        )
        .unwrap_err();
        assert!(matches!(error, CompileError::Build(why) if why.contains("refused")));
        let error = compile_feature(
            "f",
            "Scenario: s\n  Then rendering the refusal in \"de\" is refused with the rule \"locale_not_loaded\"\n",
        )
        .unwrap_err();
        assert!(matches!(error, CompileError::Build(why) if why.contains("refused")));
    }

    #[test]
    fn an_examples_cell_holds_an_escaped_pipe_and_backslash() {
        let parsed = parse_feature(
            "Scenario Outline: o\n  Given the pages \"<pages>\" and \"<rest>\"\n  Examples:\n    | pages    | rest      |\n    | 1,2\\|3   | a\\\\b\\nc\\d |\n",
        );
        assert_eq!(
            parsed[0].steps[0].1,
            "the pages \"1,2|3\" and \"a\\b\nc\\d\""
        );
    }

    #[test]
    fn the_program_is_stable_across_compiles() {
        let a = compile_feature("sdk_call", SDK_CALL).unwrap().program;
        let b = compile_feature("sdk_call", SDK_CALL).unwrap().program;
        assert_eq!(a.sha256(), b.sha256());
    }

    #[test]
    fn the_validator_refuses_a_scenario_without_an_sdk_op_and_a_late_observation() {
        let mut compiled = compile_feature(
            "f",
            "Scenario: s\n  Given the SDK caller is \"ada\" of organization \"acme\"\n",
        )
        .unwrap();
        let problems = validate(&compiled);
        assert!(problems.iter().any(|p| p.contains("no sdk op")));
        compiled.program.scenarios[0].steps[0]
            .ops
            .push(Op::ExpectCache {
                client: crate::program::Client::Numbers,
                method: "list".into(),
                args: serde_json::json!({}),
                holds: false,
                who: None,
            });
        compiled.program.scenarios[0].steps[0]
            .ops
            .push(Op::ExpectHost {
                told: Some(0),
                refreshed: None,
            });
        let problems = validate(&compiled);
        assert!(problems.iter().any(|p| p.contains("follows expect.cache")));
    }

    #[test]
    fn a_compile_error_says_what_it_refused() {
        assert_eq!(
            CompileError::Unmatched("a step".into()).to_string(),
            "no row matches the step `a step`"
        );
        assert_eq!(
            CompileError::Ambiguous("a step".into(), vec!["x", "y"]).to_string(),
            "the step `a step` matches [\"x\", \"y\"]"
        );
        assert_eq!(CompileError::Build("why".into()).to_string(), "why");
    }

    fn caller(subject: &str) -> Identity {
        Identity {
            subject: subject.to_owned(),
            org: "acme".to_owned(),
        }
    }

    #[test]
    fn op_ids_are_fresh_and_the_registers_name_what_is_missing() {
        let mut regs = Regs::default();
        assert_eq!(regs.fresh(), "o1");
        assert_eq!(regs.fresh(), "o2");
        assert_eq!(
            regs.who(),
            Err(CompileError::Build(
                "no step named the caller before this one".into()
            ))
        );
        regs.caller = Some(caller("ada"));
        assert_eq!(regs.who(), Ok(caller("ada")));
        assert_eq!(
            Regs::need(&None, "the list"),
            Err(CompileError::Build(
                "no earlier step set up the list".into()
            ))
        );
        assert_eq!(
            Regs::need(&Some("l".into()), "the list"),
            Ok("l".to_owned())
        );
    }

    #[test]
    fn the_sdk_is_opened_once_with_the_default_page_size_and_then_reused() {
        let mut regs = Regs {
            default_page_size: Some(4),
            ..Regs::default()
        };
        let mut ops = Vec::new();
        let first = regs.sdk(&mut ops);
        let again = regs.sdk(&mut ops);
        assert_eq!(first, again);
        assert_eq!(
            ops,
            vec![Op::Open {
                id: first,
                base: Base::Server,
                default_page_size: Some(4),
            }]
        );
    }

    fn a_call() -> Op {
        Op::Wait { ms: 1 }
    }

    #[test]
    fn a_placed_op_is_the_latest_outcome_and_runs_in_place_without_a_trigger() {
        let mut regs = Regs::default();
        let mut ops = Vec::new();
        let op = Op::ListNext {
            id: "n".into(),
            of: "l".into(),
        };
        assert_eq!(regs.place(&mut ops, op.clone()), Ok("n".to_owned()));
        assert_eq!(ops, vec![op]);
        assert_eq!(regs.last.as_deref(), Some("n"));

        let mut ops = Vec::new();
        let unnamed = regs.place(&mut ops, a_call());
        assert_eq!(unnamed, Ok(String::new()));

        regs.in_when = false;
        regs.trigger = Some(Trigger::Bearer("tok".into()));
        regs.place(&mut ops, a_call()).expect("places");
        assert!(regs.trigger.is_some(), "a trigger waits for a When step");
    }

    #[test]
    fn a_trigger_makes_the_op_run_while_the_server_holds_its_request() {
        for (trigger, who) in [
            (Trigger::Bearer("tok".into()), ("ada", Some("tok"))),
            (Trigger::Switch("bob".into()), ("bob", None)),
        ] {
            let mut regs = Regs {
                in_when: true,
                caller: Some(caller("ada")),
                trigger: Some(trigger),
                ..Regs::default()
            };
            let mut ops = Vec::new();
            let op = Op::ListNext {
                id: "n".into(),
                of: "l".into(),
            };
            let joined = regs.place(&mut ops, op.clone()).expect("places");
            assert_eq!(joined, "o2");
            assert_eq!(regs.last.as_deref(), Some("o2"));
            assert!(regs.trigger.is_none());
            assert_eq!(
                ops,
                vec![
                    Op::Spawn {
                        id: "o1".into(),
                        run: Box::new(op),
                    },
                    Op::GateAwaitHeld,
                    Op::HostCaller {
                        subject: who.0.into(),
                        org: "acme".into(),
                        bearer: who.1.map(str::to_owned),
                    },
                    Op::GateRelease,
                    Op::Join {
                        id: "o2".into(),
                        of: "o1".into(),
                    },
                ]
            );
        }
    }

    #[test]
    fn a_trigger_without_a_caller_is_a_compile_error() {
        let mut regs = Regs {
            in_when: true,
            trigger: Some(Trigger::Switch("bob".into())),
            ..Regs::default()
        };
        assert_eq!(
            regs.place(&mut Vec::new(), a_call()),
            Err(CompileError::Build(
                "no step named the caller before this one".into()
            ))
        );
    }

    #[test]
    fn each_step_kind_may_build_only_its_own_ops() {
        let forget = Op::Fixture {
            json: serde_json::json!({"op": "forget"}),
        };
        let count = Op::Fixture {
            json: serde_json::json!({"op": "count"}),
        };
        let open = Op::Open {
            id: "o".into(),
            base: Base::Server,
            default_page_size: None,
        };
        let expect = Op::ExpectNoError { of: "o".into() };
        let host_expect = Op::ExpectHost {
            told: None,
            refreshed: None,
        };
        let tracer = Op::ExpectTracer {
            spans: vec![],
            all_ended: None,
            carried: None,
        };
        assert!(allowed(Kind::Fixture, &count));
        assert!(allowed(Kind::Fixture, &Op::GateRelease));
        assert!(allowed(Kind::Sdk, &Op::GateHold { nth: 1 }));
        assert!(allowed(Kind::Sdk, &open));
        assert!(allowed(Kind::Sdk, &expect));
        assert!(allowed(Kind::Sdk, &forget));
        assert!(!allowed(Kind::Sdk, &count));
        assert!(allowed(Kind::Sdk, &Op::HostForget));
        assert!(allowed(
            Kind::Sdk,
            &Op::HostCaller {
                subject: "a".into(),
                org: "b".into(),
                bearer: None,
            }
        ));
        assert!(!allowed(Kind::Sdk, &Op::HostAnonymous));
        assert!(allowed(Kind::Host, &Op::HostAnonymous));
        assert!(allowed(Kind::Host, &Op::FleetBare));
        assert!(!allowed(Kind::Sdk, &Op::FleetBare));
        assert!(allowed(Kind::Host, &host_expect));
        assert!(allowed(Kind::Host, &tracer));
        assert!(!allowed(Kind::Host, &expect));
        assert!(!allowed(Kind::Host, &open));
        assert!(!allowed(Kind::Fixture, &open));
        assert!(!allowed(Kind::Fixture, &Op::HostAnonymous));
    }

    #[test]
    fn host_and_browser_ops_are_built_only_by_the_steps_that_own_them() {
        let sdk_only = [
            Op::HostRemember {
                id: "r".into(),
                sdk: "o".into(),
                widget: "w1".into(),
            },
            Op::BrowserOpen {
                id: "o".into(),
                tab: "A".into(),
                base: BrowserBase::Page,
                in_memory_store: false,
            },
            Op::BrowserOpenBff {
                id: "o".into(),
                tab: "A".into(),
            },
            Op::BrowserOpenNaming {
                id: "o".into(),
                tab: "A".into(),
                member: HostSessionMember::CookieJar,
            },
            Op::BrowserRecall {
                id: "r".into(),
                sdk: "o".into(),
                widget: "w1".into(),
            },
            Op::BrowserRememberDraft {
                sdk: "o".into(),
                text: "t".into(),
            },
            Op::BrowserDraft {
                id: "d".into(),
                sdk: "o".into(),
            },
            Op::BrowserOpenSession {
                id: "s".into(),
                sdk: "o".into(),
            },
            Op::BrowserWhoAmI {
                id: "w".into(),
                sdk: "o".into(),
            },
        ];
        for op in &sdk_only {
            assert!(allowed(Kind::Sdk, op), "{op:?}");
            assert!(!allowed(Kind::Host, op), "{op:?}");
            assert!(!allowed(Kind::Fixture, op), "{op:?}");
        }
        assert!(allowed(Kind::Host, &Op::HostBare));
        assert!(!allowed(Kind::Sdk, &Op::HostBare));
        assert!(!allowed(Kind::Fixture, &Op::HostBare));
        let both = [
            Op::BrowserTab {
                tab: "A".into(),
                action: crate::program::TabAction::Open,
            },
            Op::BrowserIn { tab: "A".into() },
            Op::BrowserExpect {
                claim: crate::program::BrowserClaim::NoStoredKey,
            },
        ];
        for op in &both {
            assert!(allowed(Kind::Host, op), "{op:?}");
            assert!(allowed(Kind::Sdk, op), "{op:?}");
            assert!(!allowed(Kind::Fixture, op), "{op:?}");
        }
    }

    #[test]
    fn a_host_without_a_store_refuses_the_remembering_export_by_its_capability() {
        let compiled = compile_feature("sdk_host_capability", SDK_HOST_CAPABILITY)
            .expect("every step has a row");
        let ops: Vec<&Op> = compiled.program.scenarios[0]
            .steps
            .iter()
            .flat_map(|step| step.ops.iter())
            .collect();
        assert!(ops.iter().any(|op| matches!(op, Op::HostBare)));
        assert!(
            ops.iter()
                .any(|op| matches!(op, Op::HostRemember { widget, .. } if widget == "w1"))
        );
        assert!(ops.iter().any(|op| matches!(
            op,
            Op::ExpectError { check, .. } if check.capability.as_deref() == Some("storage")
        )));
        assert!(
            validate(&compiled)
                .iter()
                .all(|p| p.starts_with("unused row"))
        );
    }

    #[test]
    fn a_browser_scenario_opens_a_tab_remembers_and_recalls_in_its_page() {
        let compiled =
            compile_feature("sdk_browser_host", SDK_BROWSER_HOST).expect("every step has a row");
        let scenario = &compiled.program.scenarios[1];
        assert_eq!(
            scenario.title,
            "A remembered value outlives a reload of the page"
        );
        let ops: Vec<&Op> = scenario
            .steps
            .iter()
            .flat_map(|step| step.ops.iter())
            .collect();
        assert!(ops.iter().any(|op| matches!(op, Op::BrowserTab { .. })));
        assert!(ops.iter().any(|op| matches!(op, Op::BrowserOpen { .. })));
        assert!(ops.iter().any(|op| matches!(op, Op::HostRemember { .. })));
        assert!(ops.iter().any(|op| matches!(op, Op::BrowserRecall { .. })));
        assert!(ops.iter().any(|op| matches!(op, Op::BrowserExpect { .. })));
        assert!(
            validate(&compiled)
                .iter()
                .all(|p| p.starts_with("unused row"))
        );
    }

    #[test]
    fn only_a_call_is_an_sdk_call_and_only_a_count_is_an_observation() {
        assert!(!is_sdk_call(&Op::HostForget));
        assert!(!is_sdk_call(&Op::Wait { ms: 1 }));
        assert!(!is_sdk_call(&Op::Release { gc: false }));
        assert!(!is_sdk_call(&Op::CallAbort { of: "p".into() }));
        assert!(is_sdk_call(&Op::ListCancel { of: "l".into() }));
        assert!(is_forget(&Op::Fixture {
            json: serde_json::json!({"op": "forget"})
        }));
        assert!(!is_forget(&Op::GateRelease));
        let seen = |name: &str| {
            observes(&Op::Fixture {
                json: serde_json::json!({"op": name}),
            })
        };
        assert!(seen("count"));
        assert!(seen("aborted"));
        assert!(!seen("forget"));
        assert!(!observes(&Op::Fixture {
            json: serde_json::json!({})
        }));
        assert!(observes(&Op::ExpectHost {
            told: None,
            refreshed: None
        }));
        assert!(!observes(&Op::GateRelease));
    }

    #[test]
    fn the_validator_names_a_step_that_builds_another_kinds_op() {
        let program = Program {
            schema: PROGRAM_SCHEMA.to_owned(),
            feature: "f".to_owned(),
            scenarios: vec![ScenarioProgram {
                slug: "s".to_owned(),
                title: "S".to_owned(),
                line: 1,
                steps: vec![StepProgram {
                    when_block: None,
                    text: "the server is up".to_owned(),
                    kind: Kind::Fixture,
                    ops: vec![Op::Open {
                        id: "o1".into(),
                        base: Base::Server,
                        default_page_size: None,
                    }],
                }],
            }],
        };
        let problems = validate(&Compiled {
            program,
            used: vec![vec![]],
        });
        assert!(
            problems
                .contains(&"s: `the server is up` is a Fixture step that builds Sdk".to_owned()),
            "{problems:#?}"
        );
        assert!(problems.iter().any(|p| p.starts_with("unused row `")));
    }
}

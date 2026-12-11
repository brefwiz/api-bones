// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The target-neutral core of the native test emitters.
//!
//! The core turns the features of the sdk-call surface into a [`Suite`]: each
//! scenario compiled to its program by the testkit, each op joined to the
//! golden outcome the direct lane recorded for it and to the members the target
//! names for it (`docs/sdkspec-sdk-call.members.toml`). An [`Emitter`] renders a
//! suite in one language; the core renders nothing but the census manifest.
//!
//! Values reach a suite from two places only: the ops, which the testkit
//! compiled from the Gherkin, and the goldens. Members reach it from one: the
//! members file. A target that lacks a member an op needs does not skip the op:
//! the op carries `unsupported`, and the emitter renders a test that records it
//! and goes red.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, anyhow, bail, ensure};
use api_bones_sdk_model::{Model, Return, Wire};
use api_bones_sdk_testkit::canary;
use api_bones_sdk_testkit::catalog::{self, CATALOG_EMITTER};
use api_bones_sdk_testkit::census::v2::{
    ManifestOp, ManifestScenario, idiom_of, render_manifest_scoped,
};
use api_bones_sdk_testkit::compile::{
    CompileError, LITERAL_STEP_FEATURES, Parsed, compile_feature, parse_feature, refuse_tags,
    scope, validate_feature,
};
use api_bones_sdk_testkit::golden::{self, GOLDEN_SCHEMA, Golden, RECORDER};
use api_bones_sdk_testkit::program::{
    Client, ListItem, Op, OpKind, ScenarioProgram, call_flags, list_item, sha256_hex,
};
use serde_json::Value;

use super::members::{Members, Row, Unsupported};

/// A file an emitter writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Generated {
    /// Relative to the target's `generated` directory.
    pub path: PathBuf,
    /// The whole file.
    pub text: String,
}

/// One language's rendering of a [`Suite`].
///
/// An emitter reads members from the ops' [`Planned::rows`] and nowhere else.
/// It renders an op whose [`Planned::unsupported`] is set as a statement that
/// records the op as unsupported and fails the test; it never skips it. Its
/// templates hold no literals of a member, a value or an outcome.
pub(crate) trait Emitter {
    /// The key of the target in the members file: `kotlin`, `typescript`.
    fn target(&self) -> &'static str;

    /// The files of the suite, as a pure function of `suite`.
    ///
    /// # Errors
    /// When the suite holds something the emitter cannot render.
    fn emit(&self, suite: &Suite) -> anyhow::Result<Vec<Generated>>;

    /// The exports of the Layer 2 crate the calls of the suite name; none when
    /// the emitter reads no model.
    fn model(&self) -> Option<&Model> {
        None
    }
}

/// One op of a scenario with everything a template needs of it.
#[derive(Debug, Clone)]
pub(crate) struct Planned {
    /// The position among the ops of the scenario, from zero.
    pub index: usize,
    /// The op as compiled.
    pub op: Op,
    /// The name of the op on the wire: `call`, `expect.pages`.
    pub name: String,
    /// What the op is.
    pub kind: OpKind,
    /// The idiom of the manifest the op exercises.
    pub idiom: Option<&'static str>,
    /// The members the op needs, in render order. Complete only when
    /// [`Self::unsupported`] is `None`.
    pub rows: Vec<Row>,
    /// The outcome the direct lane recorded for the op, or for the op an
    /// expectation judges. For an op of a feature the direct lane did not
    /// record this is a synthesized outcome that only tells an emitter the
    /// shape of the outcome; see [`Self::recorded`].
    pub golden: Option<Value>,
    /// Whether [`Self::golden`] was recorded by the direct lane. An emitter
    /// asserts a golden of a recorded op only: no synthesized outcome is
    /// compared with what the target gave, and no locale is formatted for an
    /// op the lane never saw.
    pub recorded: bool,
    /// Why the target cannot render the op.
    pub unsupported: Option<Unsupported>,
    /// The kind the members file gives the member an `expect.surface` names.
    pub declared: Option<String>,
    /// What the items of the list a list op opens, reads or walks are judged by.
    pub item: Option<&'static ListItem>,
    /// The op a join waits for: the one its spawn started.
    pub spawned: Option<Op>,
    /// The `baggage` text the caller is inside when the op runs.
    pub baggage: Option<String>,
}

/// One step of a scenario.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    /// The position among the steps of the scenario, from zero.
    pub index: usize,
    /// The text as authored.
    pub text: String,
    /// The When block of the step, when it is in one.
    pub when_block: Option<usize>,
    /// The ops the step lowers to.
    pub ops: Vec<Planned>,
}

/// One scenario of a feature.
#[derive(Debug, Clone)]
pub(crate) struct Scenario {
    /// The feature file's stem.
    pub feature: String,
    /// The title as an identifier: lower case words joined by underscores.
    pub slug: String,
    /// The title as authored.
    pub title: String,
    /// The index of the op that must go red, for a canary.
    pub canary: Option<usize>,
    /// The steps.
    pub steps: Vec<Step>,
}

impl Scenario {
    /// Every op of the scenario in program order.
    pub(crate) fn ops(&self) -> impl Iterator<Item = &Planned> {
        self.steps.iter().flat_map(|step| step.ops.iter())
    }
}

/// The scenarios of one feature file.
#[derive(Debug, Clone)]
pub(crate) struct Feature {
    /// The file's stem.
    pub name: String,
    /// The scenarios in file order.
    pub scenarios: Vec<Scenario>,
}

/// Everything an emitter renders.
#[derive(Debug, Clone)]
pub(crate) struct Suite {
    /// The hash of the programs of every feature, as the direct lane hashes
    /// them.
    pub program_sha256: String,
    /// The hash of the golden files read.
    pub golden_set_sha256: String,
    /// The features in name order.
    pub features: Vec<Feature>,
    /// For each feature the lane runs, the targets whose scope holds it.
    pub scope: BTreeMap<String, Vec<String>>,
}

/// Where a feature's language scope is read from: the text of `SPEC.md` and
/// of every members file, and the repository-relative directory the features
/// sit in (a surface's `contract` is `<contract_dir>/<file>`). `model` is the
/// Layer 2 crate whose exports the calls name: a feature no direct lane
/// recorded gets the response message of each call from it. `catalogs` are the
/// `(locale, JSON)` error catalogs of that crate: an expected catalog title is
/// read from them.
#[derive(Debug, Clone)]
pub(crate) struct ScopeSource {
    pub spec_md: String,
    pub members: Vec<String>,
    pub contract_dir: String,
    pub model: Model,
    pub catalogs: Vec<(String, String)>,
}

impl Suite {
    /// Every scenario in feature then file order.
    pub(crate) fn scenarios(&self) -> impl Iterator<Item = &Scenario> {
        self.features
            .iter()
            .flat_map(|feature| feature.scenarios.iter())
    }

    /// The scenarios as the census manifest lists them.
    pub(crate) fn census(&self) -> Vec<ManifestScenario> {
        self.scenarios()
            .map(|scenario| {
                let blocked: Vec<(Option<usize>, &Op)> = scenario
                    .steps
                    .iter()
                    .flat_map(|step| step.ops.iter().map(move |p| (step.when_block, &p.op)))
                    .collect();
                let mut calls = call_flags(&blocked).into_iter();
                ManifestScenario {
                    feature: scenario.feature.clone(),
                    slug: scenario.slug.clone(),
                    title: scenario.title.clone(),
                    ops: scenario
                        .steps
                        .iter()
                        .flat_map(|step| step.ops.iter().map(move |planned| (step, planned)))
                        .map(|(step, planned)| ManifestOp {
                            op: planned.name.clone(),
                            kind: manifest_kind(planned.kind),
                            idiom: planned.idiom.map(str::to_owned),
                            step: step.index,
                            when_block: step.when_block,
                            call: calls.next().unwrap_or_default(),
                        })
                        .collect(),
                    canary: scenario.canary,
                }
            })
            .collect()
    }

    /// `census-manifest.json`: what every suite of the target must execute.
    ///
    /// # Errors
    /// When the manifest cannot be written: a scenario without an sdk op, a
    /// canary that does not end in an expectation, a duplicate slug.
    pub(crate) fn manifest(&self) -> anyhow::Result<String> {
        render_manifest_scoped(&self.census(), &self.scope)
            .map_err(|error| anyhow!("census manifest: {error}"))
    }
}

fn manifest_kind(kind: OpKind) -> api_bones_sdk_testkit::census::v2::OpKind {
    use api_bones_sdk_testkit::census::v2::OpKind as Census;
    match kind {
        OpKind::Sdk => Census::Sdk,
        OpKind::Host => Census::Host,
        OpKind::Expect => Census::Expect,
        OpKind::Fixture | OpKind::Gate => Census::Fixture,
    }
}

/// Whether `golden` is the recording of `program` as it compiles now.
fn check_golden(
    golden: &Golden,
    feature: &str,
    sha256: &str,
    program: &ScenarioProgram,
) -> anyhow::Result<()> {
    ensure!(
        golden.schema == GOLDEN_SCHEMA,
        "the golden is `{}`, not `{GOLDEN_SCHEMA}`",
        golden.schema
    );
    ensure!(
        golden.recorded_by == RECORDER,
        "the golden was recorded by `{}`, not `{RECORDER}`",
        golden.recorded_by
    );
    ensure!(
        golden.feature == feature,
        "the golden is of feature `{}`",
        golden.feature
    );
    ensure!(
        golden.program_sha256 == sha256,
        "the golden was recorded from another program; record it again with SDK_CALL_GOLDEN=record"
    );
    ensure!(
        golden.steps.len() == program.steps.len(),
        "the golden has {} steps, the scenario {}",
        golden.steps.len(),
        program.steps.len()
    );
    for (at, (recorded, compiled)) in golden.steps.iter().zip(&program.steps).enumerate() {
        ensure!(
            recorded.ops == compiled.ops,
            "step {at} `{}` lowers to other ops than the golden recorded",
            compiled.text
        );
    }
    Ok(())
}

/// The directory of a Layer 2 crate that holds its error catalogs.
const CATALOGS: &str = "catalogs/errors";

/// What every scenario of one feature is planned against.
struct Plan<'a> {
    feature: &'a str,
    sha256: &'a str,
    members: &'a Members,
    target: &'a str,
    /// The exports the calls of a feature without goldens are judged against.
    model: &'a Model,
    /// The `(locale, JSON)` error catalogs an expected catalog title is read
    /// from.
    catalogs: &'a [(String, String)],
    /// Whether the direct lane recorded the feature: only a feature whose
    /// scope holds `rust` has goldens. Otherwise outcomes are synthesized from
    /// the program and no golden is read or written.
    recorded: bool,
}

/// The outcomes of `program` where no golden exists, by op id, in the shape
/// the direct lane records them: `opened` for an open, a refusal for a call a
/// `catalog.render` renders or for a call or a render an `expect.error`
/// judges, the formatted error for any other render, else the value of the
/// message the method of the call answers with.
///
/// The outcomes tell an emitter the shape of what an op gives. The direct lane
/// never saw them: an emitter asserts none of them (see [`Planned::recorded`]).
///
/// A refusal carries the code the `expect.error` states, else the code the
/// last `refuse_widget` fixture before the call sets up.
///
/// # Errors
/// When a call names a client or method `model` lacks, or one whose answer is
/// no message.
fn synthesized_outcomes(
    program: &ScenarioProgram,
    model: &Model,
) -> anyhow::Result<BTreeMap<String, Value>> {
    let ops = || program.steps.iter().flat_map(|step| step.ops.iter());
    let stated: BTreeMap<&str, Option<&str>> = ops()
        .filter_map(|op| match op {
            Op::ExpectError { of, check } => Some((of.as_str(), check.code.as_deref())),
            _ => None,
        })
        .collect();
    let rendered: BTreeSet<&str> = ops()
        .filter_map(|op| match op {
            Op::CatalogRender { of, .. } => Some(of.as_str()),
            _ => None,
        })
        .collect();
    let mut set_up: Option<&str> = None;
    let mut outcomes = BTreeMap::new();
    for op in ops() {
        if let Op::Fixture { json } = op
            && json.get("op").and_then(Value::as_str) == Some("refuse_widget")
        {
            set_up = json.get("code").and_then(Value::as_str);
        }
        let Some(id) = op.id() else { continue };
        let outcome = match op {
            Op::Open { .. } | Op::OpenClient { .. } => serde_json::json!({"kind": "opened"}),
            Op::Call { .. } | Op::CatalogRender { .. }
                if stated.contains_key(id) || rendered.contains(id) =>
            {
                let code = stated
                    .get(id)
                    .copied()
                    .flatten()
                    .or(set_up)
                    .unwrap_or_default();
                serde_json::json!({"kind": "refused", "refusal": {"code": code}})
            }
            Op::CatalogRender { .. } => {
                serde_json::json!({"kind": "value", "message": "bones.sdk.v1.FormattedError"})
            }
            Op::Call { client, method, .. } => answer_of(model, *client, method)?,
            _ => serde_json::json!({"kind": "unit"}),
        };
        outcomes.insert(id.to_owned(), outcome);
    }
    Ok(outcomes)
}

/// The outcome of a call that succeeds: the value of the message `method` of
/// `client` answers with, or a unit when it answers nothing.
fn answer_of(model: &Model, client: Client, method: &str) -> anyhow::Result<Value> {
    let Ok(Value::String(slug)) = serde_json::to_value(client) else {
        bail!("the client of the call `{method}` does not serialise");
    };
    let ty = format!("{}Client", pascal(&slug));
    let export = model
        .clients
        .iter()
        .filter(|candidate| candidate.ty == ty)
        .flat_map(|candidate| &candidate.exports)
        .find(|export| export.method == method)
        .ok_or_else(|| anyhow!("the model has no export `{ty}::{method}`"))?;
    let (Return::Result { ok: answer, .. } | Return::Value(answer)) = &export.ret else {
        bail!("`{ty}::{method}` answers with no message");
    };
    Ok(match answer {
        Wire::Empty => serde_json::json!({"kind": "unit"}),
        message => serde_json::json!({"kind": "value", "message": message.full_name()}),
    })
}

/// The kind the members file gives the member an `expect.surface` names.
fn declared_kind(members: &Members, op: &Op) -> Option<String> {
    match op {
        Op::ExpectSurface { member, .. } => members
            .surface_member(member)
            .map(|known| known.kind.clone()),
        _ => None,
    }
}

/// What the items of the list `op` opens, reads or walks are judged by. A list
/// op opens the list once; the ops after it name it by `of`, and a join reads
/// the list its spawned read read.
fn list_item_of<'a>(
    op: &'a Op,
    lists: &mut BTreeMap<&'a str, &'static ListItem>,
    spawned: &BTreeMap<&'a str, &'a Op>,
) -> Option<&'static ListItem> {
    match op {
        Op::ListOpen { id, method, .. } => {
            let item = list_item(method)?;
            lists.insert(id.as_str(), item);
            Some(item)
        }
        Op::Spawn { run, .. } => read_item(run, lists),
        Op::Join { of, .. } => spawned
            .get(of.as_str())
            .and_then(|run| read_item(run, lists)),
        _ => read_item(op, lists),
    }
}

/// What the items of the list a read or a walk reads are judged by.
fn read_item(op: &Op, lists: &BTreeMap<&str, &'static ListItem>) -> Option<&'static ListItem> {
    match op {
        Op::ListNext { of, .. } | Op::ListFirstPage { of, .. } | Op::Walk { of, .. } => {
            lists.get(of.as_str()).copied()
        }
        _ => None,
    }
}

/// The op whose rows are resolved. A canary expects a wrong kind of a surface
/// member, which the generated suite refutes when it runs; its rows are those
/// of the member as declared.
fn resolvable<'a>(op: &'a Op, declared: Option<&str>, is_canary: bool) -> Cow<'a, Op> {
    match (op, declared) {
        (Op::ExpectSurface { member, .. }, Some(kind)) if is_canary => {
            Cow::Owned(Op::ExpectSurface {
                member: member.clone(),
                kind: kind.to_owned(),
            })
        }
        _ => Cow::Borrowed(op),
    }
}

/// `op` with the catalog title its expected text names read from `catalogs`, or
/// `None` when the text names none.
///
/// An expected title no catalog resolves fails the generation: the suite is
/// never given the marker to compare with the formatted text.
///
/// # Errors
/// When the marker names a locale or a code `catalogs` lack, or an argument that
/// is not text.
fn with_catalog_title(catalogs: &[(String, String)], op: &Op) -> anyhow::Result<Option<Op>> {
    let rows: Vec<(&str, &str, &str)> = catalogs
        .iter()
        .map(|(locale, json)| (CATALOG_EMITTER, locale.as_str(), json.as_str()))
        .collect();
    catalog::with_catalog_title(op, &rows).map_err(|error| anyhow!(error))
}

/// The error catalogs of the Layer 2 crate in `krate` as `(locale, JSON)`, in
/// locale order: the `<locale>.json` files of its `catalogs/errors`, which its
/// build embeds as the rows of its `ERROR_CATALOGS`. A file whose stem holds a
/// `.` is a sidecar, not a catalog. A crate with no such directory has none.
///
/// # Errors
/// When the directory or a catalog cannot be read.
pub(crate) fn read_catalogs(krate: &Path) -> anyhow::Result<Vec<(String, String)>> {
    let dir = krate.join(CATALOGS);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut catalogs = Vec::new();
    for entry in
        std::fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))?
    {
        let path = entry
            .with_context(|| format!("cannot read {}", dir.display()))?
            .path();
        let locale = match path.file_stem().and_then(|stem| stem.to_str()) {
            Some(stem)
                if path.extension().is_some_and(|ext| ext == "json") && !stem.contains('.') =>
            {
                stem.to_owned()
            }
            _ => continue,
        };
        let json = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        catalogs.push((locale, json));
    }
    catalogs.sort();
    Ok(catalogs)
}

/// The index of the canary's last op of `count`, which is an expectation.
fn canary_op(steps: &[Step], count: usize) -> anyhow::Result<usize> {
    let last = count
        .checked_sub(1)
        .ok_or_else(|| anyhow!("the canary has no op"))?;
    let designated = steps
        .iter()
        .flat_map(|step| step.ops.iter())
        .nth(last)
        .map(|planned| planned.kind);
    ensure!(
        designated == Some(OpKind::Expect),
        "the canary does not end in an expectation"
    );
    Ok(last)
}

/// One scenario, joined to its golden and to the members of the target.
fn plan_scenario(
    plan: &Plan<'_>,
    written: &Parsed,
    is_canary: bool,
    program: &ScenarioProgram,
    golden: Option<&Golden>,
) -> anyhow::Result<Scenario> {
    ensure!(
        program.slug.starts_with(|c: char| c.is_ascii_lowercase()),
        "the title `{}` does not begin with a letter",
        program.title
    );
    ensure!(
        written.steps.len() == program.steps.len(),
        "the scenario has {} steps and compiles to {}",
        written.steps.len(),
        program.steps.len()
    );
    let made;
    let recorded = golden.is_some();
    let outcomes: BTreeMap<&str, &Value> = if let Some(golden) = golden {
        check_golden(golden, plan.feature, plan.sha256, program)?;
        golden
            .steps
            .iter()
            .flat_map(|step| step.outcome.iter())
            .map(|(id, value)| (id.as_str(), value))
            .collect()
    } else {
        made = synthesized_outcomes(program, plan.model)?;
        made.iter()
            .map(|(id, value)| (id.as_str(), value))
            .collect()
    };
    let mut index = 0;
    let mut lists: BTreeMap<&str, &'static ListItem> = BTreeMap::new();
    let mut spawned: BTreeMap<&str, &Op> = BTreeMap::new();
    let mut baggage: Option<String> = None;
    let mut steps = Vec::with_capacity(program.steps.len());
    for (at, (authored, compiled)) in written.steps.iter().zip(&program.steps).enumerate() {
        let mut ops = Vec::with_capacity(compiled.ops.len());
        for op in &compiled.ops {
            let head = op.head().context("an op does not serialise")?;
            let golden = head
                .outcome()
                .and_then(|id| outcomes.get(id))
                .map(|value| (*value).clone());
            let declared = declared_kind(plan.members, op);
            let resolved = resolvable(op, declared.as_deref(), is_canary);
            if let Op::Spawn { id, run } = op {
                spawned.insert(id.as_str(), run);
            }
            let joined = match op {
                Op::Join { of, .. } | Op::CallAbort { of } => spawned.get(of.as_str()).copied(),
                _ => None,
            };
            if let Op::HostBaggage { text } = op {
                baggage.clone_from(text);
            }
            let mut resolution =
                plan.members
                    .resolve(plan.target, &resolved, golden.as_ref(), joined)?;
            if baggage.is_some() {
                plan.members.carry_baggage(plan.target, op, &mut resolution);
            }
            let item = list_item_of(op, &mut lists, &spawned);
            let titled = with_catalog_title(plan.catalogs, op)
                .with_context(|| format!("step {at} `{}`", authored.1))?;
            ops.push(Planned {
                index,
                op: titled.unwrap_or_else(|| op.clone()),
                name: head.op,
                kind: op.kind(),
                idiom: idiom_of(op),
                rows: resolution.rows,
                golden,
                recorded,
                unsupported: resolution.unsupported,
                declared,
                item,
                spawned: joined.cloned(),
                baggage: baggage.clone(),
            });
            index += 1;
        }
        steps.push(Step {
            index: at,
            text: authored.1.clone(),
            when_block: compiled.when_block,
            ops,
        });
    }
    let canary = is_canary.then(|| canary_op(&steps, index)).transpose()?;
    Ok(Scenario {
        feature: plan.feature.to_owned(),
        slug: program.slug.clone(),
        title: program.title.clone(),
        canary,
        steps,
    })
}

/// One feature file, planned; the second value is the hash of its program.
///
/// `goldens` holds the golden of each scenario by slug.
///
/// # Errors
/// When a step matches no row of the table or several, the validator finds the
/// program unsound, a scenario has no golden or one of another program, or an
/// `expect.surface` names a member the members file does not know.
pub(crate) fn plan_feature(
    stem: &str,
    text: &str,
    goldens: &BTreeMap<String, Golden>,
    members: &Members,
    target: &str,
    source: &ScopeSource,
) -> anyhow::Result<(Feature, String)> {
    let contract = format!("{}/{stem}.feature", source.contract_dir);
    let members_texts: Vec<&str> = source.members.iter().map(String::as_str).collect();
    let recorded = scope(&contract, &source.spec_md, &members_texts)
        .map_err(|error| anyhow!("{stem}: {error}"))?
        .contains("rust");
    let authored = parse_feature(text);
    let compiled = compile_feature(stem, text).map_err(|error| anyhow!("{stem}: {error}"))?;
    let problems = validate_feature(&compiled);
    ensure!(problems.is_empty(), "{stem}: {}", problems.join("; "));
    let sha256 = compiled.program.sha256();
    let plan = Plan {
        feature: stem,
        sha256: &sha256,
        members,
        target,
        model: &source.model,
        catalogs: &source.catalogs,
        recorded,
    };
    let feature = plan_program(
        &plan,
        &authored,
        &compiled.program.scenarios,
        goldens,
        false,
    )?;
    Ok((feature, sha256))
}

/// The canaries cut from the contract's feature `source`, planned; the second
/// value is the hash of their program. No feature file holds them and the
/// direct lane records no golden of them: each one's golden is cut from that of
/// its source scenario, among `recorded`.
///
/// The validator judges a whole feature of the contract, so it does not judge
/// them.
///
/// # Errors
/// When `source` lacks what a canary is cut from, a source scenario has no
/// golden or one that differs, or [`plan_scenario`] fails.
pub(crate) fn plan_canaries(
    source: &str,
    recorded: &BTreeMap<String, Golden>,
    members: &Members,
    target: &str,
) -> anyhow::Result<(Feature, String)> {
    let stem = canary::FEATURE;
    let named = |error: CompileError| anyhow!("{stem}: {error}");
    let text = canary::text(source).map_err(named)?;
    let compiled = canary::compile(source).map_err(named)?;
    let sha256 = compiled.program.sha256();
    let mut goldens = BTreeMap::new();
    for (form, program) in canary::ALL.into_iter().zip(&compiled.program.scenarios) {
        let from = canary::row(form).source;
        let kept = recorded
            .get(from)
            .ok_or_else(|| anyhow!("{stem}/{}: no golden of `{from}`", program.slug))?;
        let cut = canary::golden(program, kept, &sha256).map_err(|error| anyhow!(error))?;
        goldens.insert(program.slug.clone(), cut);
    }
    let model = Model::default();
    let plan = Plan {
        feature: stem,
        sha256: &sha256,
        members,
        target,
        model: &model,
        catalogs: &[],
        recorded: true,
    };
    let scenarios = &compiled.program.scenarios;
    let feature = plan_program(&plan, &parse_feature(&text), scenarios, &goldens, true)?;
    Ok((feature, sha256))
}

/// Every scenario of one program, joined to its golden.
fn plan_program(
    plan: &Plan<'_>,
    authored: &[Parsed],
    programs: &[ScenarioProgram],
    goldens: &BTreeMap<String, Golden>,
    is_canary: bool,
) -> anyhow::Result<Feature> {
    let stem = plan.feature;
    ensure!(
        authored.len() == programs.len(),
        "{stem}: {} scenarios parse and {} compile",
        authored.len(),
        programs.len()
    );
    let mut scenarios: Vec<Scenario> = Vec::with_capacity(authored.len());
    for (written, program) in authored.iter().zip(programs) {
        ensure!(
            scenarios.iter().all(|known| known.slug != program.slug),
            "{stem}: two scenarios are named `{}`",
            program.slug
        );
        let golden = if plan.recorded {
            Some(
                goldens
                    .get(&program.slug)
                    .ok_or_else(|| anyhow!("{stem}/{}: no golden", program.slug))?,
            )
        } else {
            None
        };
        scenarios.push(
            plan_scenario(plan, written, is_canary, program, golden)
                .with_context(|| format!("{stem}/{}", program.slug))?,
        );
    }
    Ok(Feature {
        name: stem.to_owned(),
        scenarios,
    })
}

/// Reads the features under `features`, the goldens under `goldens` and plans
/// the suite of `target`.
///
/// # Errors
/// When the target is not in the members file, a directory or file cannot be
/// read, no feature remains, or [`plan_feature`] fails.
pub(crate) fn load(
    features: &Path,
    goldens: &Path,
    members: &Members,
    target: &str,
    source: &ScopeSource,
) -> anyhow::Result<Suite> {
    ensure!(
        members.targets().any(|known| known == target),
        "`{target}` is not a target of the members file"
    );
    let mut files: Vec<PathBuf> = std::fs::read_dir(features)
        .with_context(|| format!("cannot read {}", features.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "feature"))
        .collect();
    files.sort();
    let mut planned = Vec::new();
    // By feature name, the order the direct lane hashes them in.
    let mut hashes: BTreeMap<String, String> = BTreeMap::new();
    let mut golden_lines: Vec<String> = Vec::new();
    let mut features_scope: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in files {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        refuse_tags(&text).map_err(|error| anyhow!("{}: {error}", path.display()))?;
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| anyhow!("{} has no name", path.display()))?
            .to_owned();
        let contract = format!("{}/{stem}.feature", source.contract_dir);
        let members_texts: Vec<&str> = source.members.iter().map(String::as_str).collect();
        let targets = scope(&contract, &source.spec_md, &members_texts)
            .map_err(|error| anyhow!("{}: {error}", path.display()))?;
        if !targets.contains(target) || LITERAL_STEP_FEATURES.contains(&stem.as_str()) {
            continue;
        }
        let has_golden = targets.contains("rust");
        features_scope.insert(stem.clone(), targets.into_iter().collect());
        let mut recorded = BTreeMap::new();
        for written in parse_feature(&text).into_iter().filter(|_| has_golden) {
            let name = written.slug;
            let file = golden::path(goldens, &stem, &name);
            let bytes = std::fs::read(&file).with_context(|| {
                format!(
                    "cannot read {}; record it with SDK_CALL_GOLDEN=record",
                    file.display()
                )
            })?;
            golden_lines.push(format!("{stem}/{name}:{}\n", sha256_hex(&bytes)));
            let parsed: Golden = serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is not a golden", file.display()))?;
            recorded.insert(name, parsed);
        }
        let (feature, sha256) = plan_feature(&stem, &text, &recorded, members, target, source)?;
        hashes.insert(stem.clone(), sha256);
        planned.push(feature);
        if stem == canary::SOURCE {
            let (canaries, sha256) = plan_canaries(&text, &recorded, members, target)?;
            hashes.insert(canaries.name.clone(), sha256);
            planned.push(canaries);
        }
    }
    ensure!(
        !planned.is_empty(),
        "{} holds no feature a native suite carries",
        features.display()
    );
    planned.sort_by(|a, b| a.name.cmp(&b.name));
    golden_lines.sort();
    let hashes = hashes.iter().fold(String::new(), |mut lines, (stem, sha)| {
        let _ = writeln!(lines, "{stem}:{sha}");
        lines
    });
    Ok(Suite {
        program_sha256: sha256_hex(hashes.as_bytes()),
        golden_set_sha256: sha256_hex(golden_lines.concat().as_bytes()),
        features: planned,
        scope: features_scope,
    })
}

/// Fills the `@KEY@` placeholders of `template`.
///
/// A key is upper case letters, digits and underscores; any other `@` is text.
///
/// # Errors
/// When the template names a key `values` lacks, or `values` holds a key the
/// template never names.
pub(crate) fn fill(template: &str, values: &[(&str, &str)]) -> anyhow::Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut used = vec![false; values.len()];
    let mut rest = template;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let length = tail
            .bytes()
            .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
            .count();
        if length > 0 && tail.as_bytes().get(length) == Some(&b'@') {
            let key = &tail[..length];
            let Some(found) = values.iter().position(|(name, _)| *name == key) else {
                bail!("the template names `@{key}@`, which no value fills");
            };
            out.push_str(values[found].1);
            used[found] = true;
            rest = &tail[length + 1..];
        } else {
            out.push('@');
            rest = tail;
        }
    }
    out.push_str(rest);
    if let Some(unused) = used.iter().position(|seen| !seen) {
        bail!("the value `{}` fills no placeholder", values[unused].0);
    }
    Ok(out)
}

/// A slug as an upper camel case identifier: `a_part_cursor` is `APartCursor`.
pub(crate) fn pascal(slug: &str) -> String {
    slug.split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect()
}

/// A slug as a lower camel case identifier: `a_part_cursor` is `aPartCursor`.
pub(crate) fn camel(slug: &str) -> String {
    let upper = pascal(slug);
    let mut chars = upper.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_ascii_lowercase().to_string() + chars.as_str()
    })
}

/// A path an emitter may write: relative, without `..`.
///
/// # Errors
/// When the path is absolute, empty or climbs out of the directory.
pub(crate) fn contained(path: &Path) -> anyhow::Result<()> {
    ensure!(
        path.components().next().is_some()
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "`{}` is not a path inside the generated directory",
        path.display()
    );
    Ok(())
}

/// A small members file, feature and golden set the tests of the core and of
/// the command share.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub(crate) const MEMBERS: &str = r#"
schema = "bones.sdk.members.v1"
surface = "sdk-call"
targets = ["kotlin"]

[surface_member]

[kotlin."open"]
member = "ApiBonesSdk"
sig = "s"
src = "C1"

[kotlin."client.widgets"]
member = "widgetsClient"
sig = "s"
src = "C1"

[kotlin."idiom.unary"]
member = "runBlocking"
sig = "s"
src = "C1"

[kotlin."call.get_widget"]
member = "getWidget"
sig = "s"
src = "C1"

[kotlin."page.items"]
owed = "A3"
issue = 242
proposed = "p"
gap = "g"
"#;

    pub(crate) const FEATURE: &str = concat!(
        "Feature: F\n",
        "\n",
        "  Scenario: The value of a response can be refuted\n",
        "    Given the widgets server has the widget \"w1\" named \"Anvil\"\n",
        "    And the SDK caller is \"ada\" of organization \"acme\"\n",
        "    When the caller gets the widget \"w1\" through the SDK\n",
        "    Then the response is the widget \"w1\" named \"Anvil\"\n",
        "\n",
        "  Scenario: The value of a response is read\n",
        "    Given the widgets server has the widget \"w1\" named \"Anvil\"\n",
        "    And the SDK caller is \"ada\" of organization \"acme\"\n",
        "    When the caller gets the widget \"w1\" through the SDK\n",
        "    Then the response is the widget \"w1\" named \"Anvil\"\n",
    );

    /// The exports the calls of `FEATURE` name.
    pub(crate) const CLIENTS: &str = r#"
        #[client(surface = "s", proto = generated::contract::v1)]
        impl WidgetsClient {
            #[export]
            pub async fn get_widget(
                &self, id: String,
            ) -> Result<generated::contract::v1::Widget, Error> { body() }
            #[export]
            pub async fn ping(&self) -> Result<(), Error> { body() }
        }
    "#;

    /// What the direct lane would record for the compiled feature.
    pub(crate) fn goldens(text: &str) -> BTreeMap<String, Golden> {
        let compiled = compile_feature("f", text).expect("compiles");
        super::super::unit_goldens::unit_goldens(&compiled.program)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{CLIENTS, FEATURE, MEMBERS, goldens};
    use super::*;
    use api_bones_sdk_testkit::census::v2::manifest_idioms;
    use api_bones_sdk_testkit::program::PROGRAM_SCHEMA;
    use serde_json::json;

    fn members() -> Members {
        Members::parse(MEMBERS).expect("a valid members file")
    }

    /// A scope source in which `f.feature` is run by kotlin and rust, and
    /// each `(name, targets)` of `extra` is a surface of those targets.
    fn source(extra: &[(&str, &[&str])]) -> ScopeSource {
        let mut spec = String::from("sdk_surfaces:\n");
        let mut all = vec![("f", &["rust", "kotlin"][..])];
        all.extend_from_slice(extra);
        for (name, targets) in all {
            write!(
                spec,
                "  s-{name}:\n    contract: features/{name}.feature\n    targets:\n"
            )
            .expect("a string");
            for target in targets {
                write!(spec, "      {target}:\n        delivery: package\n").expect("a string");
            }
        }
        ScopeSource {
            spec_md: spec,
            members: Vec::new(),
            contract_dir: "features".into(),
            model: model(),
            catalogs: Vec::new(),
        }
    }

    fn model() -> Model {
        Model::from_source(CLIENTS).expect("a model")
    }

    fn plan(text: &str) -> anyhow::Result<(Feature, String)> {
        plan_feature(
            "f",
            text,
            &goldens(text),
            &members(),
            "kotlin",
            &source(&[]),
        )
    }

    fn op(value: Value) -> Op {
        serde_json::from_value(value).expect("an op")
    }

    fn kotlin_only_source() -> ScopeSource {
        ScopeSource {
            spec_md: "sdk_surfaces:\n  s-f:\n    contract: features/f.feature\n    targets:\n      kotlin:\n        delivery: package\n".into(),
            members: Vec::new(),
            contract_dir: "features".into(),
            model: model(),
            catalogs: Vec::new(),
        }
    }

    #[test]
    fn a_feature_without_a_rust_target_is_planned_without_goldens() {
        let none = BTreeMap::new();
        let (feature, sha256) = plan_feature(
            "f",
            FEATURE,
            &none,
            &members(),
            "kotlin",
            &kotlin_only_source(),
        )
        .unwrap();
        let (recorded, same) = plan(FEATURE).unwrap();
        assert_eq!(sha256, same);
        assert_eq!(feature.scenarios.len(), recorded.scenarios.len());
        let call = feature.scenarios[1]
            .ops()
            .find(|p| p.name == "call")
            .unwrap();
        assert_eq!(call.golden.as_ref().unwrap()["kind"], "value");
        assert!(
            feature
                .scenarios
                .iter()
                .flat_map(Scenario::ops)
                .all(|p| !p.recorded),
            "an outcome the lane never saw is no golden"
        );
        assert!(
            recorded
                .scenarios
                .iter()
                .flat_map(Scenario::ops)
                .all(|p| p.recorded),
            "an outcome the lane recorded is a golden"
        );
    }

    #[test]
    fn a_feature_with_a_rust_target_still_needs_its_goldens() {
        let error = plan_feature(
            "f",
            FEATURE,
            &BTreeMap::new(),
            &members(),
            "kotlin",
            &source(&[]),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("no golden"));
    }

    /// The catalog of the fixture service in French, as its build embeds it.
    const FRENCH: &str = r#"{"api-bones-test-service.errors.WIDGET_LOCKED.title": "Widget verrouillé par {holder}"}"#;

    /// A feature only a lane that loads catalogs runs: the direct lane records
    /// nothing of it, so the catalog is the only source of the expected title.
    fn titled(locale: &str) -> String {
        concat!(
            "Feature: F\n",
            "\n",
            "  Background:\n",
            "    Given the caller is anonymous\n",
            "\n",
            "  Scenario: A catalog title is expected\n",
            "    Given the widgets server refuses the widget \"w1\" as \"WIDGET_LOCKED\" with the holder \"ada\"\n",
            "    And the caller loads the error catalog \"<locale>\"\n",
            "    When the caller gets the widget \"w1\" through the SDK\n",
            "    Then the refusal renders in \"<locale>\" as the catalog title of \"WIDGET_LOCKED\" with the holder \"ada\"\n",
        )
        .replace("<locale>", locale)
    }

    fn plan_titled(locale: &str, catalogs: &[(&str, &str)]) -> anyhow::Result<Feature> {
        let mut source = kotlin_only_source();
        source.catalogs = catalogs
            .iter()
            .map(|(locale, json)| ((*locale).to_owned(), (*json).to_owned()))
            .collect();
        plan_feature(
            "f",
            &titled(locale),
            &BTreeMap::new(),
            &members(),
            "kotlin",
            &source,
        )
        .map(|(feature, _)| feature)
    }

    #[test]
    fn an_expected_catalog_title_is_the_title_of_the_catalog_at_generation() {
        let feature = plan_titled("fr", &[("fr", FRENCH)]).unwrap();
        let scenario = &feature.scenarios[0];
        let expected: Vec<&Value> = scenario
            .ops()
            .filter_map(|p| match &p.op {
                Op::ExpectValue { fields, .. } => Some(fields),
                _ => None,
            })
            .collect();
        assert_eq!(expected.len(), 1);
        assert_eq!(expected[0]["text"], "Widget verrouillé par ada");
        for p in scenario.ops() {
            let wire = serde_json::to_string(&p.op).unwrap();
            assert!(!wire.contains("$catalog_title"), "{wire}");
        }
        assert!(scenario.ops().all(|p| !p.recorded));
    }

    #[test]
    fn an_expected_catalog_title_no_catalog_resolves_fails_generation_naming_its_scenario_step_and_locale()
     {
        for (catalogs, locale) in [
            (vec![("fr", FRENCH)], "de"),
            (vec![("fr", "{}")], "fr"),
            (Vec::new(), "fr"),
        ] {
            let error = format!("{:#}", plan_titled(locale, &catalogs).unwrap_err());
            let named = [
                "f/a_catalog_title_is_expected".to_owned(),
                format!("the refusal renders in \"{locale}\" as the catalog title of"),
                format!("`{locale}`"),
            ];
            for part in named {
                assert!(error.contains(&part), "`{part}` is not in: {error}");
            }
        }
    }

    #[test]
    fn the_catalogs_of_a_crate_are_its_locale_files_in_locale_order() {
        let dir =
            std::env::temp_dir().join(format!("sdk-gen-core-catalogs-{}", std::process::id()));
        let errors = dir.join(CATALOGS);
        std::fs::create_dir_all(&errors).unwrap();
        for (name, text) in [
            ("fr.json", "{\"a\": 1}"),
            ("en.json", "{\"b\": 2}"),
            ("fr.sources.json", "{\"sidecar\": true}"),
            ("README.md", "not a catalog"),
        ] {
            std::fs::write(errors.join(name), text).unwrap();
        }
        let read = read_catalogs(&dir);
        let none = read_catalogs(&dir.join("absent"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            read.unwrap(),
            vec![
                ("en".to_owned(), "{\"b\": 2}".to_owned()),
                ("fr".to_owned(), "{\"a\": 1}".to_owned()),
            ]
        );
        assert_eq!(none.unwrap(), Vec::new());
    }

    /// The second scenario of [`FEATURE`] and the id of its call.
    fn program_and_call() -> (ScenarioProgram, String) {
        let compiled = compile_feature("f", FEATURE).unwrap();
        let program = compiled.program.scenarios[1].clone();
        let call = program
            .steps
            .iter()
            .flat_map(|step| step.ops.iter())
            .find_map(|op| matches!(op, Op::Call { .. }).then(|| op.id().unwrap().to_owned()))
            .unwrap();
        (program, call)
    }

    #[test]
    fn outcomes_are_synthesized_from_the_program() {
        let (mut program, call) = program_and_call();
        let opened = program
            .steps
            .iter()
            .flat_map(|step| step.ops.iter())
            .find_map(|op| matches!(op, Op::Open { .. }).then(|| op.id().unwrap().to_owned()))
            .unwrap();
        let plain = synthesized_outcomes(&program, &model()).unwrap();
        assert_eq!(plain[&opened], json!({"kind": "opened"}));
        assert_eq!(
            plain[&call],
            json!({"kind": "value", "message": "contract.v1.Widget"})
        );
        let open = op(json!({"op": "open", "id": "n1", "base": "server"}));
        let refusal = op(json!({"op": "expect.error", "of": call, "code": "PERMISSION_DENIED"}));
        let last = program.steps.last_mut().unwrap();
        last.ops.push(open);
        last.ops.push(refusal);
        let made = synthesized_outcomes(&program, &model()).unwrap();
        assert_eq!(made["n1"], json!({"kind": "opened"}));
        assert_eq!(
            made[&call],
            json!({"kind": "refused", "refusal": {"code": "PERMISSION_DENIED"}})
        );
    }

    #[test]
    fn a_rendered_call_is_refused_with_the_code_its_fixture_sets_up() {
        let (mut program, call) = program_and_call();
        let first = program.steps.first_mut().unwrap();
        first.ops.insert(
            0,
            op(json!({"op": "fixture", "json": {"op": "refuse_widget", "id": "w1", "code": "WIDGET_LOCKED"}})),
        );
        let last = program.steps.last_mut().unwrap();
        last.ops.push(op(
            json!({"op": "catalog.render", "id": "r1", "of": call, "locale": "en"}),
        ));
        let made = synthesized_outcomes(&program, &model()).unwrap();
        assert_eq!(
            made[&call],
            json!({"kind": "refused", "refusal": {"code": "WIDGET_LOCKED"}})
        );
        assert_eq!(
            made["r1"],
            json!({"kind": "value", "message": "bones.sdk.v1.FormattedError"}),
            "a render no expect.error names is the formatted error, not a unit"
        );
    }

    #[test]
    fn a_render_an_expect_error_names_is_refused_with_the_stated_code() {
        let (mut program, call) = program_and_call();
        let last = program.steps.last_mut().unwrap();
        last.ops.push(op(
            json!({"op": "catalog.render", "id": "r1", "of": call, "locale": "de"}),
        ));
        last.ops.push(op(
            json!({"op": "expect.error", "of": "r1", "code": "locale_not_loaded"}),
        ));
        let made = synthesized_outcomes(&program, &model()).unwrap();
        assert_eq!(
            made["r1"],
            json!({"kind": "refused", "refusal": {"code": "locale_not_loaded"}})
        );
    }

    #[test]
    fn a_call_the_model_does_not_know_has_no_synthesized_outcome() {
        let compiled = compile_feature("f", FEATURE).unwrap();
        let program = compiled.program.scenarios[1].clone();
        let error = synthesized_outcomes(&program, &Model::default()).unwrap_err();
        assert!(
            format!("{error:#}").contains("WidgetsClient::get_widget"),
            "{error:#}"
        );
    }

    #[test]
    fn a_call_that_answers_nothing_is_a_unit() {
        let value = answer_of(&model(), Client::Widgets, "ping").unwrap();
        assert_eq!(value, json!({"kind": "unit"}));
        assert!(answer_of(&model(), Client::Numbers, "ping").is_err());
    }

    #[test]
    fn a_feature_is_planned_scenario_by_scenario() {
        let (feature, sha256) = plan(FEATURE).unwrap();
        assert_eq!(sha256.len(), 64);
        assert_eq!(feature.name, "f");
        let slugs: Vec<&str> = feature.scenarios.iter().map(|s| s.slug.as_str()).collect();
        assert_eq!(
            slugs,
            [
                "the_value_of_a_response_can_be_refuted",
                "the_value_of_a_response_is_read"
            ]
        );
        assert_eq!(feature.scenarios[1].steps.len(), 4);
        assert_eq!(feature.scenarios[1].steps[2].index, 2);
        let indexes: Vec<usize> = feature.scenarios[1].ops().map(|p| p.index).collect();
        assert_eq!(indexes, (0..indexes.len()).collect::<Vec<_>>());
    }

    const CONTRACT: &str = include_str!("../../../tests/sdk-call/features/sdk_call.feature");
    const CONTRACT_MEMBERS: &str = include_str!("../../../docs/sdkspec-sdk-call.members.toml");

    #[test]
    fn every_canary_of_the_contract_designates_its_wrong_expectation() {
        let members = Members::parse(CONTRACT_MEMBERS).expect("the members of the contract");
        let compiled = compile_feature(canary::SOURCE, CONTRACT).expect("compiles");
        let recorded = super::super::unit_goldens::unit_goldens(&compiled.program)
            .into_iter()
            .map(|(slug, mut golden)| {
                golden.feature = canary::SOURCE.into();
                (slug, golden)
            })
            .collect();
        let (feature, sha256) = plan_canaries(CONTRACT, &recorded, &members, "kotlin").unwrap();
        assert_eq!(sha256.len(), 64);
        assert_eq!(feature.name, canary::FEATURE);
        assert_eq!(feature.scenarios.len(), canary::ALL.len());
        for (form, scenario) in canary::ALL.into_iter().zip(&feature.scenarios) {
            let last = scenario.ops().count() - 1;
            assert_eq!(scenario.canary, Some(last), "{form:?}");
            let designated = scenario.ops().nth(last).unwrap();
            assert_eq!(designated.kind, OpKind::Expect, "{form:?}");
            assert_eq!(designated.name, canary::row(form).op, "{form:?}");
        }
        let error = plan_canaries(CONTRACT, &BTreeMap::new(), &members, "kotlin").unwrap_err();
        assert!(format!("{error:#}").contains("no golden of"), "{error:#}");
    }

    #[test]
    fn an_op_gets_its_members_its_idiom_and_its_golden() {
        let (feature, _) = plan(FEATURE).unwrap();
        let read = &feature.scenarios[1];
        let call = read.ops().find(|p| p.name == "call").unwrap();
        assert_eq!(call.idiom, Some("await"));
        assert_eq!(call.unsupported, None);
        let members: Vec<(&str, &str)> = call
            .rows
            .iter()
            .map(|row| (row.key.as_str(), row.member.as_str()))
            .collect();
        assert_eq!(
            members,
            [
                ("idiom.unary", "runBlocking"),
                ("client.widgets", "widgetsClient"),
                ("call.get_widget", "getWidget")
            ]
        );
        assert_eq!(call.golden, Some(json!({"kind": "unit"})));
        let open = read.ops().find(|p| p.name == "open").unwrap();
        assert_eq!(open.rows[0].member, "ApiBonesSdk");
        assert_eq!(open.idiom, None);
    }

    #[test]
    fn an_expectation_takes_the_golden_of_the_outcome_it_judges() {
        let (feature, _) = plan(FEATURE).unwrap();
        let expect = feature.scenarios[1]
            .ops()
            .find(|p| p.name == "expect.value")
            .unwrap();
        assert_eq!(expect.golden, Some(json!({"kind": "unit"})));
    }

    #[test]
    fn an_op_the_target_cannot_render_is_marked_and_never_dropped() {
        let without = MEMBERS.replace(
            "[kotlin.\"call.get_widget\"]\nmember = \"getWidget\"\nsig = \"s\"\nsrc = \"C1\"\n",
            "",
        );
        assert_ne!(without, MEMBERS);
        let members = Members::parse(&without).unwrap();
        let (feature, _) = plan_feature(
            "f",
            FEATURE,
            &goldens(FEATURE),
            &members,
            "kotlin",
            &source(&[]),
        )
        .unwrap();
        let read = &feature.scenarios[1];
        let call = read.ops().find(|p| p.name == "call").unwrap();
        let unsupported = call.unsupported.as_ref().expect("the call is unsupported");
        assert_eq!(unsupported.row, "call.get_widget");
        assert_eq!(call.rows.len(), 2);
        // The op is kept in place; its neighbours still render.
        let (whole, _) = plan(FEATURE).unwrap();
        assert_eq!(read.ops().count(), whole.scenarios[1].ops().count());
        assert_eq!(read.ops().filter(|p| p.unsupported.is_some()).count(), 1);
        let suite = Suite {
            program_sha256: "p".into(),
            golden_set_sha256: "g".into(),
            features: vec![feature],
            scope: BTreeMap::new(),
        };
        assert_eq!(suite.scenarios().count(), 2);
    }

    #[test]
    fn a_golden_of_another_program_or_shape_is_stale() {
        let text = FEATURE;
        let mut all = goldens(text);
        let slug = "the_value_of_a_response_is_read";
        all.get_mut(slug).unwrap().program_sha256 = "stale".into();
        let error = plan_feature("f", text, &all, &members(), "kotlin", &source(&[])).unwrap_err();
        assert!(format!("{error:#}").contains("another program"));

        let mut all = goldens(text);
        all.get_mut(slug).unwrap().steps.pop();
        let error = plan_feature("f", text, &all, &members(), "kotlin", &source(&[])).unwrap_err();
        assert!(format!("{error:#}").contains("steps"));

        let mut all = goldens(text);
        all.get_mut(slug).unwrap().steps[0].ops.clear();
        let error = plan_feature("f", text, &all, &members(), "kotlin", &source(&[])).unwrap_err();
        assert!(format!("{error:#}").contains("other ops"));

        let mut all = goldens(text);
        all.get_mut(slug).unwrap().recorded_by = "ffi".into();
        let error = plan_feature("f", text, &all, &members(), "kotlin", &source(&[])).unwrap_err();
        assert!(format!("{error:#}").contains("recorded by"));

        let mut all = goldens(text);
        all.get_mut(slug).unwrap().schema = "other".into();
        assert!(plan_feature("f", text, &all, &members(), "kotlin", &source(&[])).is_err());

        let mut all = goldens(text);
        all.get_mut(slug).unwrap().feature = "g".into();
        assert!(plan_feature("f", text, &all, &members(), "kotlin", &source(&[])).is_err());

        all.remove(slug);
        let error = plan_feature("f", text, &all, &members(), "kotlin", &source(&[])).unwrap_err();
        assert!(format!("{error:#}").contains("no golden"));
    }

    #[test]
    fn a_step_no_row_matches_is_refused() {
        let error = plan_feature(
            "f",
            "Scenario: s\n  Given nothing like it\n",
            &BTreeMap::new(),
            &members(),
            "kotlin",
            &source(&[]),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("nothing like it"));
    }

    #[test]
    fn the_manifest_lists_every_op_and_the_canary_index() {
        let (mut feature, _) = plan(FEATURE).unwrap();
        let last = feature.scenarios[0].ops().count() - 1;
        feature.scenarios[0].canary = Some(last);
        let suite = Suite {
            program_sha256: "p".into(),
            golden_set_sha256: "g".into(),
            features: vec![feature],
            scope: BTreeMap::new(),
        };
        let manifest: Value = serde_json::from_str(&suite.manifest().unwrap()).unwrap();
        assert_eq!(manifest["schema"], "bones.sdk.manifest.v2");
        assert_eq!(
            manifest["idioms"].as_array().unwrap().len(),
            manifest_idioms(&[]).len()
        );
        let scenarios = manifest["scenarios"].as_array().unwrap();
        assert_eq!(scenarios.len(), 2);
        let refuted = scenarios
            .iter()
            .find(|s| s["slug"] == "the_value_of_a_response_can_be_refuted")
            .unwrap();
        let ops = refuted["ops"].as_array().unwrap();
        assert_eq!(refuted["ops_expected"], ops.len());
        assert_eq!(refuted["canary"], ops.len() - 1);
        assert_eq!(ops.last().unwrap()["kind"], "expect");
        assert!(refuted["sdk_ops"].as_u64().unwrap() >= 1);
        // Fixture and host steps are ops of the manifest too.
        assert!(ops.iter().any(|o| o["kind"] == "fixture"));
        assert!(ops.iter().any(|o| o["kind"] == "host"));
    }

    #[test]
    fn a_manifest_without_an_sdk_op_is_refused() {
        let suite = super::super::emit::testing::suite_with_steps(vec![]);
        assert!(
            suite
                .manifest()
                .unwrap_err()
                .to_string()
                .contains("census manifest")
        );
    }

    #[test]
    fn an_op_names_the_outcome_it_makes_or_judges() {
        let make = op(json!({"op": "list.next", "id": "o3", "of": "o2"}))
            .head()
            .unwrap();
        assert_eq!(make.op, "list.next");
        assert_eq!(make.outcome(), Some("o3"));
        let judge = op(json!({"op": "expect.over", "of": "o2"})).head().unwrap();
        assert_eq!(judge.outcome(), Some("o2"));
        assert_eq!(Op::HostAnonymous.head().unwrap().outcome(), None);
    }

    #[test]
    fn a_join_judges_the_list_items_of_the_read_it_takes() {
        let open = op(json!({
            "op": "list.open", "id": "o2", "sdk": "o1", "client": "numbers",
            "method": "list", "args": {}
        }));
        let spawn = op(json!({
            "op": "spawn", "id": "o4",
            "run": {"op": "list.first_page", "id": "o5", "of": "o2"}
        }));
        let join = op(json!({"op": "join", "id": "o6", "of": "o4"}));
        let stray = op(json!({"op": "join", "id": "o7", "of": "o9"}));
        let (mut lists, mut spawned) = (BTreeMap::new(), BTreeMap::new());
        let item = list_item_of(&open, &mut lists, &spawned).expect("a list of numbers");
        let Op::Spawn { id, run } = &spawn else {
            panic!("a spawn");
        };
        spawned.insert(id.as_str(), &**run);
        let judged = list_item_of(&spawn, &mut lists, &spawned).map(|item| item.message);
        assert_eq!(judged, Some(item.message));
        let judged = list_item_of(&join, &mut lists, &spawned).map(|item| item.message);
        assert_eq!(judged, Some(item.message));
        assert!(list_item_of(&stray, &mut lists, &spawned).is_none());
    }

    #[test]
    fn a_language_tag_fails_the_load() {
        let dir = scratch("language-tag");
        let features = dir.join("features");
        std::fs::create_dir_all(&features).unwrap();
        std::fs::write(features.join("f.feature"), "@ts-sdk-only\nFeature: F\n").unwrap();
        let error = load(
            &features,
            &dir.join("golden"),
            &members(),
            "kotlin",
            &source(&[]),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("@ts-sdk-only is not a selector"));
    }

    #[test]
    fn a_skip_tag_fails_the_load() {
        let dir = scratch("skip-tag");
        let features = dir.join("features");
        std::fs::create_dir_all(&features).unwrap();
        std::fs::write(features.join("f.feature"), "@wip\nFeature: F\n").unwrap();
        let error = load(
            &features,
            &dir.join("golden"),
            &members(),
            "kotlin",
            &source(&[]),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("nothing in the contract is skipped"));
    }

    #[test]
    fn a_literal_step_feature_is_neither_planned_nor_asks_for_a_golden() {
        let dir = scratch("literal");
        let features = dir.join("features");
        let golden_root = dir.join("golden");
        std::fs::create_dir_all(&features).unwrap();
        std::fs::write(features.join("f.feature"), FEATURE).unwrap();
        for (slug, recorded) in goldens(FEATURE) {
            golden::write(&golden_root, &recorded, &slug).unwrap();
        }
        for stem in LITERAL_STEP_FEATURES {
            std::fs::write(
                features.join(format!("{stem}.feature")),
                "Feature: O\n  Scenario: Held\n    Given an object held\n",
            )
            .unwrap();
        }
        let literal = LITERAL_STEP_FEATURES.map(|stem| (stem, &["rust", "kotlin"][..]));
        let scoped = source(&literal);
        let suite = load(&features, &golden_root, &members(), "kotlin", &scoped).unwrap();
        assert_eq!(suite.scope.keys().collect::<Vec<_>>(), ["f"]);
        assert_eq!(suite.features.len(), 1);
    }

    #[test]
    fn a_template_is_filled_by_key_and_only_by_key() {
        let out = fill(
            "@Test fun @NAME@() { @BODY@ } // @2X@",
            &[("NAME", "a"), ("BODY", "@NAME@"), ("2X", "z")],
        )
        .unwrap();
        assert_eq!(out, "@Test fun a() { @NAME@ } // z");
        assert_eq!(
            fill("no keys @ here, a@b", &[]).unwrap(),
            "no keys @ here, a@b"
        );
        assert_eq!(fill("@@A@", &[("A", "x")]).unwrap(), "@x");
    }

    #[test]
    fn a_template_and_its_values_must_agree() {
        let missing = fill("@A@ @B@", &[("A", "x")]).unwrap_err();
        assert!(missing.to_string().contains("@B@"));
        let spare = fill("@A@", &[("A", "x"), ("B", "y")]).unwrap_err();
        assert!(spare.to_string().contains("`B`"));
    }

    #[test]
    fn a_slug_becomes_an_identifier() {
        assert_eq!(pascal("a_part_cursor_2"), "APartCursor2");
        assert_eq!(camel("a_part_cursor_2"), "aPartCursor2");
        assert_eq!(camel(""), "");
        assert_eq!(pascal("__x__"), "X");
    }

    #[test]
    fn a_generated_path_stays_inside_its_directory() {
        assert!(contained(Path::new("a/B.kt")).is_ok());
        assert!(contained(Path::new("../B.kt")).is_err());
        assert!(contained(Path::new("/B.kt")).is_err());
        assert!(contained(Path::new("")).is_err());
        assert!(contained(Path::new("a/../b")).is_err());
    }

    #[test]
    fn the_program_schema_is_the_one_the_goldens_are_recorded_from() {
        let compiled = compile_feature("f", FEATURE).unwrap();
        assert_eq!(compiled.program.schema, PROGRAM_SCHEMA);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tests-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_suite_is_loaded_from_features_and_goldens_on_disk() {
        let dir = scratch("load");
        let features = dir.join("features");
        let golden_root = dir.join("golden");
        std::fs::create_dir_all(&features).unwrap();
        std::fs::write(features.join("f.feature"), FEATURE).unwrap();
        std::fs::write(
            features.join("only_rust.feature"),
            "Feature: T\n  Scenario: Nothing\n    Given nothing like it\n",
        )
        .unwrap();
        for (slug, recorded) in goldens(FEATURE) {
            golden::write(&golden_root, &recorded, &slug).unwrap();
        }
        let scoped = source(&[("only_rust", &["rust"])]);
        let suite = load(&features, &golden_root, &members(), "kotlin", &scoped).unwrap();
        assert_eq!(suite.scope.keys().collect::<Vec<_>>(), ["f"]);
        assert!(
            suite
                .manifest()
                .unwrap()
                .contains("\"scope\": {\"f\": [\"kotlin\", \"rust\"]}")
        );
        assert_eq!(suite.features.len(), 1);
        assert_eq!(suite.scenarios().count(), 2);
        assert_eq!(suite.program_sha256.len(), 64);
        assert_eq!(suite.golden_set_sha256.len(), 64);
        let again = load(&features, &golden_root, &members(), "kotlin", &scoped).unwrap();
        assert_eq!(again.golden_set_sha256, suite.golden_set_sha256);
        assert_eq!(again.program_sha256, suite.program_sha256);
        // A changed golden changes the hash of the set.
        let mut changed = goldens(FEATURE);
        let first = changed.get_mut("the_value_of_a_response_is_read").unwrap();
        first.steps[0].outcome.insert("extra".into(), json!(1));
        golden::write(
            &golden_root,
            changed.get("the_value_of_a_response_is_read").unwrap(),
            "the_value_of_a_response_is_read",
        )
        .unwrap();
        let moved = load(&features, &golden_root, &members(), "kotlin", &scoped).unwrap();
        assert_ne!(moved.golden_set_sha256, suite.golden_set_sha256);
        assert!(
            format!(
                "{:#}",
                load(&features, &golden_root, &members(), "swift", &source(&[])).unwrap_err()
            )
            .contains("not a target")
        );
        std::fs::remove_file(golden::path(
            &golden_root,
            "f",
            "the_value_of_a_response_is_read",
        ))
        .unwrap();
        let missing = load(&features, &golden_root, &members(), "kotlin", &scoped).unwrap_err();
        assert!(format!("{missing:#}").contains("SDK_CALL_GOLDEN=record"));
        let empty = scratch("empty");
        std::fs::create_dir_all(empty.join("features")).unwrap();
        let none = load(
            &empty.join("features"),
            &golden_root,
            &members(),
            "kotlin",
            &source(&[]),
        )
        .unwrap_err();
        assert!(none.to_string().contains("no feature"));
        let absent = load(
            &empty.join("nope"),
            &golden_root,
            &members(),
            "kotlin",
            &source(&[]),
        )
        .unwrap_err();
        assert!(format!("{absent:#}").contains("cannot read"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }
}

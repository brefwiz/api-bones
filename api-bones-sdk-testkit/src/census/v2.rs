// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The evidence of a generated native suite and the manifest it is held to.
//!
//! Every suite, in every language, writes
//! `$BREFWIZ_SDK_EVIDENCE/sdk-provenance.jsonl` as `bones.sdk.evidence.v2`: one
//! `run` line, then an `op` line per executed operation, a `scenario` line per
//! scenario, a `canary` line per canary scenario and one `summary` line. The
//! Rust interpreter writes it through [`Recorder`]; a native host kit writes
//! the same lines. `tests/sdk-call/<lang>/census-manifest.json` lists every
//! scenario with the operations it must execute and the idioms the target must
//! have passed; [`render_manifest`] writes it from the compiled program.
//!
//! A target is green only when all eight rules hold (checked by
//! `scripts/sdk-evidence-check.py` here and by the closure runner):
//!
//! 1. `run.target` and `run.package` equal the declared target and the
//!    artifact sha is present.
//! 2. The scenarios of the evidence equal the scenarios of the manifest.
//! 3. Every scenario passed with `ops_seen == ops_expected` and `sdk_ops >= 1`.
//! 4. No operation is `fail` or `unsupported`.
//! 5. Every idiom of the manifest has at least one passing operation.
//! 6. Every canary is red at its designated operation by assertion, and
//!    nothing else failed.
//! 7. `run.manifest_sha256` is the SHA-256 of the committed manifest.
//! 8. Each When block of the manifest lists exactly one export call, and the
//!    evidence passed that operation at its index.
//!
//! Missing evidence, an empty discovery or a skip is red.

use std::fmt::{self, Write as _};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{EVIDENCE_FILE, IDIOMS, json};
use crate::program::{By, Op};

/// The schema of the evidence lines.
pub const EVIDENCE_SCHEMA: &str = "bones.sdk.evidence.v2";

/// The schema of the manifest.
pub const MANIFEST_SCHEMA: &str = "bones.sdk.manifest.v2";

/// The kind of every suite that writes this evidence.
pub const LANE_KIND: &str = "generated-native";

/// The idiom of [`IDIOMS`] only the wire of a foreign dispatcher carries: a
/// native suite abandons its own calls, so no manifest lists it.
const WIRE_ONLY: &str = "abort";

/// [`IDIOMS`] as a manifest knows them: without [`WIRE_ONLY`].
fn shared_idioms() -> impl Iterator<Item = &'static str> {
    IDIOMS.into_iter().filter(|idiom| *idiom != WIRE_ONLY)
}

/// The idioms every target must have passed besides [`IDIOMS`]: walking by
/// pages and by items, leaving early, classifying and formatting an error,
/// running calls concurrently, spawning one and reading the cache.
pub const EXTRA_IDIOMS: [&str; 8] = [
    "pages",
    "items",
    "leave",
    "error.class",
    "error.format",
    "concurrent",
    "spawn",
    "cache",
];

/// The idioms a manifest lists only when an op of its scenarios carries them:
/// releasing an object at once and letting the host collect the objects the
/// caller dropped, holding a host with no workload identity, rendering a
/// refusal from the service's error catalog and making a locale renderable,
/// then asking the call environment for a store and holding a host that
/// supplies none. The features that exercise them are not compiled into every
/// lane's suite, so a lane owes one only when its own ops carry it.
pub const SCOPED_IDIOMS: [&str; 7] = [
    "object.release",
    "object.collect",
    "fleet.bare",
    "catalog.render",
    "catalog.load",
    "host.remember",
    "host.bare",
];

/// Every idiom an op of a manifest may name: the unconditional ones, then
/// [`SCOPED_IDIOMS`].
#[must_use]
pub fn required_idioms() -> Vec<&'static str> {
    shared_idioms()
        .chain(EXTRA_IDIOMS)
        .chain(SCOPED_IDIOMS)
        .collect()
}

/// The idioms a manifest of `scenarios` lists: [`IDIOMS`], [`EXTRA_IDIOMS`],
/// and each of [`SCOPED_IDIOMS`] that an op of `scenarios` carries.
#[must_use]
pub fn manifest_idioms(scenarios: &[ManifestScenario]) -> Vec<&'static str> {
    let carried = |idiom: &str| {
        scenarios
            .iter()
            .flat_map(|scenario| &scenario.ops)
            .any(|op| op.idiom.as_deref() == Some(idiom))
    };
    shared_idioms()
        .chain(EXTRA_IDIOMS)
        .chain(SCOPED_IDIOMS.iter().copied().filter(|idiom| carried(idiom)))
        .collect()
}

/// The kind of an operation of a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    /// Sent verbatim to the fixture.
    Fixture,
    /// Answered by the host kit.
    Host,
    /// A call into the SDK under test.
    Sdk,
    /// An expectation.
    Expect,
}

impl OpKind {
    /// The name the evidence and the manifest give the kind.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fixture => "fixture",
            Self::Host => "host",
            Self::Sdk => "sdk",
            Self::Expect => "expect",
        }
    }
}

/// How an operation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpResult {
    /// It held.
    Pass,
    /// It did not hold.
    Fail,
    /// The target has no way to run it. No cell of the contract is allowed to
    /// be unsupported, so this is red.
    Unsupported,
}

impl OpResult {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Unsupported => "unsupported",
        }
    }
}

/// How an operation that went red went red.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// An expectation was not met.
    Assertion,
    /// The suite crashed.
    Crash,
    /// The suite ran out of time.
    Timeout,
    /// The target could not be loaded.
    Load,
}

impl FailureKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Assertion => "assertion",
            Self::Crash => "crash",
            Self::Timeout => "timeout",
            Self::Load => "load",
        }
    }
}

/// The `run` line: what ran, on what, against which inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    /// The surface, `sdk-call`.
    pub surface: String,
    /// The target of SPEC.md the suite proves.
    pub target: String,
    /// The package the suite consumed.
    pub package: String,
    /// The version of that package.
    pub version: String,
    /// The kind of artifact: `jar`, `npm-tarball`, ...
    pub artifact_kind: String,
    /// The SHA-256 of that artifact.
    pub artifact_sha256: String,
    /// The runtime: `jvm`, `node`, ...
    pub runtime_name: String,
    /// The version of that runtime.
    pub runtime_version: String,
    /// The operating system.
    pub os: String,
    /// The architecture.
    pub arch: String,
    /// The emulator or simulator, when there is one.
    pub device: Option<String>,
    /// The SHA-256 of the generated suite.
    pub generated_sha256: String,
    /// The SHA-256 of the program the suite was generated from.
    pub program_sha256: String,
    /// The SHA-256 of the set of goldens inlined in the suite.
    pub golden_set_sha256: String,
    /// The SHA-256 of the committed manifest.
    pub manifest_sha256: String,
    /// The commit the suite ran at.
    pub commit: String,
}

/// An executed operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpLine {
    /// Index of the step inside the scenario.
    pub step: usize,
    /// The Gherkin text of the step.
    pub step_text: String,
    /// Index of the operation inside the scenario.
    pub op_index: usize,
    /// The operation: `open`, `call`, `expect.pages`, ...
    pub op: String,
    /// The kind of the operation.
    pub op_kind: OpKind,
    /// The member of the SDK it exercised, for an `sdk` operation.
    pub member: Option<String>,
    /// The idiom it exercised, when it exercises one.
    pub idiom: Option<String>,
    /// How it ended.
    pub result: OpResult,
    /// Why it did not pass.
    pub error: Option<String>,
    /// How it went red; set only on a `fail`.
    pub failure_kind: Option<FailureKind>,
}

#[derive(Debug)]
struct ScenarioState {
    title: String,
    slug: String,
    ops_expected: usize,
    designated: Option<usize>,
    ops: Vec<OpLine>,
    canary: Option<(usize, FailureKind)>,
}

#[derive(Debug)]
struct Finished {
    state: ScenarioState,
    ms: u64,
}

#[derive(Debug, Default)]
struct State {
    open: Option<ScenarioState>,
    finished: Vec<Finished>,
}

/// Why a run is red. Every field that is not empty is a reason.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Red {
    /// `scenario: op` of each operation that failed.
    pub failed: Vec<String>,
    /// `scenario: op` of each operation the target could not run.
    pub unsupported: Vec<String>,
    /// `scenario: seen/expected` of each scenario that executed another
    /// number of operations than the manifest lists.
    pub miscounted: Vec<String>,
    /// The scenarios that called nothing of the SDK.
    pub silent: Vec<String>,
    /// The canary scenarios that were not red at their designated operation
    /// by assertion.
    pub canary: Vec<String>,
    /// `scenario: op` of each passing operation that carries a failure kind.
    pub malformed: Vec<String>,
    /// Why the evidence could not be written.
    pub evidence: Option<String>,
}

impl Red {
    fn is_green(&self) -> bool {
        self.failed.is_empty()
            && self.unsupported.is_empty()
            && self.miscounted.is_empty()
            && self.silent.is_empty()
            && self.canary.is_empty()
            && self.malformed.is_empty()
            && self.evidence.is_none()
    }
}

impl fmt::Display for Red {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut lines = Vec::new();
        for (what, list) in [
            ("operations that failed", &self.failed),
            ("operations the target cannot run", &self.unsupported),
            (
                "scenarios that executed the wrong number of operations",
                &self.miscounted,
            ),
            ("scenarios that called nothing of the SDK", &self.silent),
            (
                "canaries that were not red by assertion at their designated operation",
                &self.canary,
            ),
            (
                "passing operations that carry a failure kind",
                &self.malformed,
            ),
        ] {
            if !list.is_empty() {
                lines.push(format!("{what}: {}", list.join("; ")));
            }
        }
        if let Some(reason) = &self.evidence {
            lines.push(format!("the evidence was not written: {reason}"));
        }
        write!(f, "{}", lines.join("\n"))
    }
}

impl std::error::Error for Red {}

/// What a finished run counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// The scenarios run.
    pub declared: usize,
    /// The scenarios that passed.
    pub passed: usize,
    /// The canary scenarios run.
    pub canary_expected: usize,
    /// The canary scenarios that were red by assertion at their designated
    /// operation.
    pub canary_red_by_assertion: usize,
}

/// The evidence of one suite, collected while it runs.
#[derive(Debug, Default)]
pub struct Recorder {
    state: Mutex<State>,
}

impl ScenarioState {
    fn sdk_ops(&self) -> usize {
        self.ops
            .iter()
            .filter(|op| op.op_kind == OpKind::Sdk)
            .count()
    }

    fn canary_is_red(&self) -> bool {
        match self.designated {
            None => true,
            Some(index) => {
                matches!(self.canary, Some((failed, FailureKind::Assertion)) if failed == index)
            }
        }
    }

    fn passed(&self) -> bool {
        self.ops.len() == self.ops_expected
            && self.sdk_ops() >= 1
            && self.ops.iter().all(|op| op.result == OpResult::Pass)
            && self.canary_is_red()
    }
}

impl Recorder {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// States that the scenario `slug` starts. It must execute `ops_expected`
    /// operations. A canary names the index of its `designated` operation,
    /// the expectation that must go red.
    pub fn begin_scenario(
        &self,
        title: &str,
        slug: &str,
        ops_expected: usize,
        designated: Option<usize>,
    ) {
        let mut state = self.lock();
        if let Some(open) = state.open.take() {
            state.finished.push(Finished { state: open, ms: 0 });
        }
        state.open = Some(ScenarioState {
            title: title.to_owned(),
            slug: slug.to_owned(),
            ops_expected,
            designated,
            ops: Vec::new(),
            canary: None,
        });
    }

    /// Records an operation of the running scenario. Without a running
    /// scenario the operation belongs to none and is dropped, which the run
    /// then reports as missing.
    pub fn op(&self, line: OpLine) {
        if let Some(open) = self.lock().open.as_mut() {
            open.ops.push(line);
        }
    }

    /// Records the designated operation of a canary: `red` is how the wrong
    /// expectation went red, or none when it held. The operation passes only
    /// when it went red by assertion.
    pub fn canary_op(&self, mut line: OpLine, red: Option<FailureKind>) {
        let index = line.op_index;
        match red {
            Some(FailureKind::Assertion) => {
                line.result = OpResult::Pass;
                line.error = None;
                line.failure_kind = None;
            }
            Some(kind) => {
                line.result = OpResult::Fail;
                line.error = Some(format!(
                    "the wrong expectation went red by a {}",
                    kind.as_str()
                ));
                line.failure_kind = Some(kind);
            }
            None => {
                line.result = OpResult::Fail;
                line.error = Some("the wrong expectation passed".to_owned());
            }
        }
        if let Some(open) = self.lock().open.as_mut() {
            if let Some(kind) = red {
                open.canary = Some((index, kind));
            }
            open.ops.push(line);
        }
    }

    /// States that the running scenario ended after `ms` milliseconds.
    pub fn end_scenario(&self, ms: u64) {
        let mut state = self.lock();
        if let Some(open) = state.open.take() {
            state.finished.push(Finished { state: open, ms });
        }
    }

    /// Closes the run. The evidence is written to `directory` when given,
    /// red or not.
    ///
    /// # Errors
    ///
    /// [`Red`], naming every reason.
    pub fn finish(&self, run: &Run, directory: Option<&Path>) -> Result<Summary, Box<Red>> {
        let mut state = self.lock();
        if let Some(open) = state.open.take() {
            state.finished.push(Finished { state: open, ms: 0 });
        }
        let mut red = Red::default();
        let mut summary = Summary {
            declared: state.finished.len(),
            passed: 0,
            canary_expected: 0,
            canary_red_by_assertion: 0,
        };
        for Finished {
            state: scenario, ..
        } in &state.finished
        {
            for op in &scenario.ops {
                let at = format!("{}: {}", scenario.title, op.op);
                if op.result == OpResult::Pass && op.failure_kind.is_some() {
                    red.malformed.push(at.clone());
                }
                match op.result {
                    OpResult::Pass => {}
                    OpResult::Fail => red.failed.push(at),
                    OpResult::Unsupported => red.unsupported.push(at),
                }
            }
            if scenario.ops.len() != scenario.ops_expected {
                red.miscounted.push(format!(
                    "{}: {}/{}",
                    scenario.title,
                    scenario.ops.len(),
                    scenario.ops_expected
                ));
            }
            if scenario.sdk_ops() == 0 {
                red.silent.push(scenario.title.clone());
            }
            if scenario.designated.is_some() {
                summary.canary_expected += 1;
                if scenario.canary_is_red() {
                    summary.canary_red_by_assertion += 1;
                } else {
                    red.canary.push(scenario.title.clone());
                }
            }
            if scenario.passed() {
                summary.passed += 1;
            }
        }
        if let Some(directory) = directory
            && let Err(error) = write(directory, run, &state.finished, summary)
        {
            red.evidence = Some(error.to_string());
        }
        if red.is_green() && summary.declared > 0 {
            Ok(summary)
        } else {
            if summary.declared == 0 {
                red.silent.push("the run discovered no scenario".to_owned());
            }
            Err(Box::new(red))
        }
    }
}

fn opt(value: Option<&str>) -> String {
    value.map_or_else(|| "null".to_owned(), json)
}

fn run_line(run: &Run) -> String {
    let device = run
        .device
        .as_deref()
        .map(|device| format!(",\"device\":{}", json(device)))
        .unwrap_or_default();
    format!(
        "{{\"line\":\"run\",\"schema\":{},\"surface\":{},\"target\":{},\"lane_kind\":{},\"package\":{},\"version\":{},\"artifact\":{{\"kind\":{},\"sha256\":{}}},\"runtime\":{{\"name\":{},\"version\":{},\"os\":{},\"arch\":{}{device}}},\"generated_sha256\":{},\"program_sha256\":{},\"golden_set_sha256\":{},\"manifest_sha256\":{},\"commit\":{}}}",
        json(EVIDENCE_SCHEMA),
        json(&run.surface),
        json(&run.target),
        json(LANE_KIND),
        json(&run.package),
        json(&run.version),
        json(&run.artifact_kind),
        json(&run.artifact_sha256),
        json(&run.runtime_name),
        json(&run.runtime_version),
        json(&run.os),
        json(&run.arch),
        json(&run.generated_sha256),
        json(&run.program_sha256),
        json(&run.golden_set_sha256),
        json(&run.manifest_sha256),
        json(&run.commit),
    )
}

fn op_line(scenario: &ScenarioState, op: &OpLine) -> String {
    format!(
        "{{\"line\":\"op\",\"scenario\":{},\"slug\":{},\"step\":{},\"step_text\":{},\"op_index\":{},\"op\":{},\"op_kind\":{},\"member\":{},\"idiom\":{},\"result\":{},\"error\":{},\"failure_kind\":{}}}",
        json(&scenario.title),
        json(&scenario.slug),
        op.step,
        json(&op.step_text),
        op.op_index,
        json(&op.op),
        json(op.op_kind.as_str()),
        opt(op.member.as_deref()),
        opt(op.idiom.as_deref()),
        json(op.result.as_str()),
        opt(op.error.as_deref()),
        opt(op.failure_kind.map(FailureKind::as_str)),
    )
}

fn write(
    directory: &Path,
    run: &Run,
    finished: &[Finished],
    summary: Summary,
) -> std::io::Result<()> {
    let mut text = String::new();
    let _ = writeln!(text, "{}", run_line(run));
    for Finished {
        state: scenario,
        ms,
    } in finished
    {
        for op in &scenario.ops {
            let _ = writeln!(text, "{}", op_line(scenario, op));
        }
        let _ = writeln!(
            text,
            "{{\"line\":\"scenario\",\"scenario\":{},\"slug\":{},\"result\":{},\"ops_expected\":{},\"ops_seen\":{},\"sdk_ops\":{},\"ms\":{ms}}}",
            json(&scenario.title),
            json(&scenario.slug),
            json(if scenario.passed() { "pass" } else { "fail" }),
            scenario.ops_expected,
            scenario.ops.len(),
            scenario.sdk_ops(),
        );
        if let (Some(designated), Some((failed, kind))) = (scenario.designated, scenario.canary) {
            let _ = writeln!(
                text,
                "{{\"line\":\"canary\",\"slug\":{},\"designated_op\":{designated},\"failed_op\":{failed},\"failure_kind\":{}}}",
                json(&scenario.slug),
                json(kind.as_str()),
            );
        }
    }
    let _ = writeln!(
        text,
        "{{\"line\":\"summary\",\"declared\":{},\"passed\":{},\"canary_expected\":{},\"canary_red_by_assertion\":{}}}",
        summary.declared, summary.passed, summary.canary_expected, summary.canary_red_by_assertion
    );
    std::fs::create_dir_all(directory)?;
    std::fs::write(directory.join(EVIDENCE_FILE), text)
}

/// An operation a scenario of the manifest must execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestOp {
    /// The operation: `open`, `call`, `expect.pages`, ...
    pub op: String,
    /// The kind of the operation.
    pub kind: OpKind,
    /// The idiom it exercises, when it exercises one.
    pub idiom: Option<String>,
    /// The index of its step inside the scenario.
    pub step: usize,
    /// The When block of its step, when it is in one.
    pub when_block: Option<usize>,
    /// Whether it is the export call its When block counts.
    pub call: bool,
}

/// A scenario of the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestScenario {
    /// The feature: a feature file's stem, or `canary`.
    pub feature: String,
    /// The slug the scenario title compiles to.
    pub slug: String,
    /// The title.
    pub title: String,
    /// The operations, in program order.
    pub ops: Vec<ManifestOp>,
    /// The index of the designated operation, for a canary.
    pub canary: Option<usize>,
}

/// Why a manifest cannot be written.
#[derive(Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// Two scenarios share `feature/slug`.
    Duplicate(String),
    /// A scenario holds no `sdk` operation.
    Silent(String),
    /// The designated operation of a canary is not an `expect` operation.
    Designated(String),
    /// An operation names an idiom outside [`required_idioms`].
    Idiom(String),
    /// A When block does not hold exactly one export call.
    WhenCalls {
        /// `feature/slug`.
        at: String,
        /// The ordinal of the block in its scenario.
        block: usize,
        /// The export calls it holds.
        n: usize,
    },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Duplicate(at) => write!(f, "two scenarios are named {at}"),
            Self::Silent(at) => write!(f, "{at} holds no sdk operation"),
            Self::Designated(at) => write!(f, "{at} designates no expect operation"),
            Self::Idiom(idiom) => write!(f, "{idiom} is not an idiom the manifest requires"),
            Self::WhenCalls { at, block, n } => write!(
                f,
                "{at}: When block {block} makes {n} export calls, not exactly one"
            ),
        }
    }
}

impl std::error::Error for ManifestError {}

/// The manifest of a target as canonical JSON: scenarios sorted by
/// `feature/slug`, two-space indent, one trailing newline. The same input
/// always renders the same bytes, so a drift check is a byte comparison.
///
/// # Errors
///
/// [`ManifestError`] when two scenarios collide, a scenario calls nothing of
/// the SDK, a canary designates something that is not an expectation, or an
/// operation names an unknown idiom.
pub fn render_manifest(scenarios: &[ManifestScenario]) -> Result<String, ManifestError> {
    render_manifest_scoped(scenarios, &std::collections::BTreeMap::new())
}

/// [`render_manifest`], recording `scope`: for each feature the lane ran, the
/// targets whose scope holds it. An empty `scope` writes no `scope` key.
///
/// # Errors
///
/// As [`render_manifest`].
pub fn render_manifest_scoped(
    scenarios: &[ManifestScenario],
    scope: &std::collections::BTreeMap<String, Vec<String>>,
) -> Result<String, ManifestError> {
    let known = required_idioms();
    let idioms = manifest_idioms(scenarios);
    let mut sorted: Vec<&ManifestScenario> = scenarios.iter().collect();
    sorted.sort_by(|a, b| (&a.feature, &a.slug).cmp(&(&b.feature, &b.slug)));
    for pair in sorted.windows(2) {
        if (&pair[0].feature, &pair[0].slug) == (&pair[1].feature, &pair[1].slug) {
            return Err(ManifestError::Duplicate(format!(
                "{}/{}",
                pair[0].feature, pair[0].slug
            )));
        }
    }
    let mut out = String::from("{\n");
    let _ = writeln!(out, "  \"schema\": {},", json(MANIFEST_SCHEMA));
    let list: Vec<String> = idioms.iter().map(|idiom| json(idiom)).collect();
    let _ = writeln!(out, "  \"idioms\": [{}],", list.join(", "));
    if !scope.is_empty() {
        let entries: Vec<String> = scope
            .iter()
            .map(|(feature, targets)| {
                let targets: Vec<String> = targets.iter().map(|t| json(t)).collect();
                format!("{}: [{}]", json(feature), targets.join(", "))
            })
            .collect();
        let _ = writeln!(out, "  \"scope\": {{{}}},", entries.join(", "));
    }
    out.push_str("  \"scenarios\": [");
    for (n, scenario) in sorted.iter().enumerate() {
        let at = format!("{}/{}", scenario.feature, scenario.slug);
        let sdk_ops = scenario
            .ops
            .iter()
            .filter(|op| op.kind == OpKind::Sdk)
            .count();
        if sdk_ops == 0 {
            return Err(ManifestError::Silent(at));
        }
        if let Some(index) = scenario.canary
            && scenario.ops.get(index).map(|op| op.kind) != Some(OpKind::Expect)
        {
            return Err(ManifestError::Designated(at));
        }
        let mut calls = std::collections::BTreeMap::new();
        for op in &scenario.ops {
            if let Some(block) = op.when_block {
                *calls.entry(block).or_insert(0) += usize::from(op.call);
            }
        }
        if let Some((&block, &n)) = calls.iter().find(|&(_, &n)| n != 1) {
            return Err(ManifestError::WhenCalls { at, block, n });
        }
        let mut ops = Vec::new();
        for op in &scenario.ops {
            if let Some(idiom) = &op.idiom
                && !known.contains(&idiom.as_str())
            {
                return Err(ManifestError::Idiom(idiom.clone()));
            }
            ops.push(format!(
                "{{\"op\": {}, \"kind\": {}, \"idiom\": {}, \"step\": {}, \"when_block\": {}, \"call\": {}}}",
                json(&op.op),
                json(op.kind.as_str()),
                opt(op.idiom.as_deref()),
                op.step,
                op.when_block
                    .map_or_else(|| "null".to_owned(), |block| block.to_string()),
                op.call,
            ));
        }
        let canary = scenario
            .canary
            .map_or_else(|| "null".to_owned(), |index| index.to_string());
        out.push_str(if n == 0 { "\n    {" } else { ",\n    {" });
        let _ = write!(
            out,
            "\"feature\": {}, \"slug\": {}, \"title\": {}, \"ops_expected\": {}, \"sdk_ops\": {sdk_ops}, \"canary\": {canary},\n     \"ops\": [{}]}}",
            json(&scenario.feature),
            json(&scenario.slug),
            json(&scenario.title),
            scenario.ops.len(),
            ops.join(", "),
        );
    }
    out.push_str("\n  ]\n}\n");
    Ok(out)
}

/// The idiom of the manifest an op exercises, when it exercises one.
///
/// Host ops stand for the host call they cause: the credential source is read
/// when a caller is set, a tracer starts spans when it records and an
/// expectation over them reads the ended ones.
#[must_use]
pub fn idiom_of(op: &Op) -> Option<&'static str> {
    Some(match op {
        Op::Call { .. } | Op::CallUntilRefused { .. } | Op::ObjectOpen { .. } => "await",
        Op::CallConcurrent { .. } | Op::CallEach { .. } => "concurrent",
        Op::ListOpen { .. } | Op::ListNext { .. } => "list",
        Op::ListFirstPage { .. } => "first_page",
        Op::ListWithPrefetch { .. } => "prefetch",
        Op::ListResumeAt { .. } => "resume_at",
        Op::ListCancel { .. } => "cancel",
        Op::ListSpan { .. } => "span",
        Op::Walk {
            leave_after: Some(_),
            ..
        }
        | Op::WatchCollect {
            leave_after: Some(_),
            ..
        } => "leave",
        Op::Walk { by: By::Items, .. } => "items",
        Op::Walk { .. } => "pages",
        Op::BatchRead { .. } => "batch",
        Op::WatchNext { .. } | Op::WatchCollect { .. } => "stream",
        Op::Spawn { .. } => "spawn",
        Op::Release { gc } => {
            if *gc {
                "gc"
            } else {
                "drop"
            }
        }
        Op::ObjectRelease { .. } => "object.release",
        Op::ObjectCollect => "object.collect",
        Op::HostCaller { .. } => "host.credential",
        Op::HostAnonymous => "host.anonymous",
        Op::FleetBare => "fleet.bare",
        Op::HostRemember { .. } => "host.remember",
        Op::HostBare => "host.bare",
        Op::CatalogRender { .. } => "catalog.render",
        Op::CatalogLoad { .. } => "catalog.load",
        Op::HostTracer { .. } => "host.span_start",
        Op::ExpectHost { told: Some(_), .. } => "host.unauthenticated",
        Op::ExpectTracer { .. } | Op::ExpectSpansOmit { .. } => "host.span_end",
        Op::ExpectError { check, .. } if check.says.is_some() => "error.format",
        Op::ExpectError { .. } => "error.class",
        Op::ExpectCache { .. } => "cache",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Run {
        Run {
            surface: "sdk-call".into(),
            target: "kotlin".into(),
            package: "com.brefwiz.apibones".into(),
            version: "1.2.3".into(),
            artifact_kind: "jar".into(),
            artifact_sha256: "aa".into(),
            runtime_name: "jvm".into(),
            runtime_version: "21".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            device: None,
            generated_sha256: "bb".into(),
            program_sha256: "cc".into(),
            golden_set_sha256: "dd".into(),
            manifest_sha256: "ee".into(),
            commit: "ff".into(),
        }
    }

    fn line(index: usize, op: &str, kind: OpKind, result: OpResult) -> OpLine {
        OpLine {
            step: index,
            step_text: format!("step {index}"),
            op_index: index,
            op: op.into(),
            op_kind: kind,
            member: (kind == OpKind::Sdk).then(|| "getWidget".to_owned()),
            idiom: None,
            result,
            error: None,
            failure_kind: (result == OpResult::Fail).then_some(FailureKind::Assertion),
        }
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("evidence-v2-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn scenario(recorder: &Recorder, title: &str, designated: Option<usize>, ops: &[OpLine]) {
        recorder.begin_scenario(title, "slug", ops.len(), designated);
        for op in ops {
            recorder.op(op.clone());
        }
        recorder.end_scenario(7);
    }

    #[test]
    fn a_failure_kind_is_written_on_a_failed_op_only() {
        let dir = scratch("kind");
        let recorder = Recorder::default();
        let mut crashed = line(1, "call", OpKind::Sdk, OpResult::Fail);
        crashed.failure_kind = Some(FailureKind::Load);
        scenario(
            &recorder,
            "s",
            None,
            &[line(0, "fixture", OpKind::Fixture, OpResult::Pass), crashed],
        );
        assert!(recorder.finish(&run(), Some(&dir)).is_err());
        let text = std::fs::read_to_string(dir.join(EVIDENCE_FILE)).expect("evidence");
        let ops: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"line\":\"op\""))
            .collect();
        assert!(ops[0].ends_with("\"failure_kind\":null}"), "{}", ops[0]);
        assert!(ops[1].ends_with("\"failure_kind\":\"load\"}"), "{}", ops[1]);
    }

    #[test]
    fn a_passing_op_that_carries_a_failure_kind_is_red() {
        let recorder = Recorder::default();
        let mut bad = line(0, "call", OpKind::Sdk, OpResult::Pass);
        bad.failure_kind = Some(FailureKind::Crash);
        scenario(&recorder, "s", None, &[bad]);
        let red = recorder.finish(&run(), None).unwrap_err();
        assert_eq!(red.malformed, ["s: call"]);
        assert!(red.to_string().contains("carry a failure kind"));
    }

    #[test]
    fn a_run_whose_scenarios_pass_is_green_and_writes_every_line() {
        let dir = scratch("green");
        let recorder = Recorder::default();
        scenario(
            &recorder,
            "reads a widget",
            None,
            &[
                line(0, "fixture", OpKind::Fixture, OpResult::Pass),
                line(1, "call", OpKind::Sdk, OpResult::Pass),
            ],
        );
        recorder.begin_scenario("wrong value", "wrong", 2, Some(1));
        recorder.op(line(0, "call", OpKind::Sdk, OpResult::Pass));
        recorder.canary_op(
            line(1, "expect.value", OpKind::Expect, OpResult::Fail),
            Some(FailureKind::Assertion),
        );
        recorder.end_scenario(3);
        let summary = recorder.finish(&run(), Some(&dir)).expect("green");
        assert_eq!(
            summary,
            Summary {
                declared: 2,
                passed: 2,
                canary_expected: 1,
                canary_red_by_assertion: 1
            }
        );
        let text = std::fs::read_to_string(dir.join(EVIDENCE_FILE)).expect("evidence");
        let kinds: Vec<&str> = text
            .lines()
            .map(|l| l.split('"').nth(3).expect("line kind"))
            .collect();
        assert_eq!(
            kinds,
            [
                "run", "op", "op", "scenario", "op", "op", "scenario", "canary", "summary"
            ]
        );
        assert!(text.contains("\"lane_kind\":\"generated-native\""));
        assert!(text.contains("\"line\":\"canary\",\"slug\":\"wrong\",\"designated_op\":1,\"failed_op\":1,\"failure_kind\":\"assertion\""));
        assert!(text.contains(
            "\"declared\":2,\"passed\":2,\"canary_expected\":1,\"canary_red_by_assertion\":1"
        ));
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_run_line_names_the_device_when_there_is_one() {
        let mut with_device = run();
        with_device.device = Some("pixel-8".into());
        assert!(run_line(&with_device).contains("\"arch\":\"x86_64\",\"device\":\"pixel-8\"}"));
        assert!(!run_line(&run()).contains("device"));
    }

    #[test]
    fn a_failed_or_unsupported_operation_is_red() {
        let recorder = Recorder::default();
        scenario(
            &recorder,
            "s",
            None,
            &[
                line(0, "call", OpKind::Sdk, OpResult::Fail),
                line(1, "host.caller", OpKind::Host, OpResult::Unsupported),
            ],
        );
        let red = recorder.finish(&run(), None).expect_err("red");
        assert_eq!(red.failed, ["s: call"]);
        assert_eq!(red.unsupported, ["s: host.caller"]);
        let shown = red.to_string();
        assert!(shown.contains("operations that failed: s: call"), "{shown}");
        assert!(
            shown.contains("operations the target cannot run: s: host.caller"),
            "{shown}"
        );
    }

    #[test]
    fn a_scenario_that_executed_fewer_operations_than_expected_is_red() {
        let recorder = Recorder::default();
        recorder.begin_scenario("short", "short", 3, None);
        recorder.op(line(0, "call", OpKind::Sdk, OpResult::Pass));
        recorder.end_scenario(1);
        let red = recorder.finish(&run(), None).expect_err("red");
        assert_eq!(red.miscounted, ["short: 1/3"]);
    }

    #[test]
    fn a_scenario_that_called_nothing_of_the_sdk_is_red() {
        let recorder = Recorder::default();
        scenario(
            &recorder,
            "quiet",
            None,
            &[line(0, "fixture", OpKind::Fixture, OpResult::Pass)],
        );
        let red = recorder.finish(&run(), None).expect_err("red");
        assert_eq!(red.silent, ["quiet"]);
        assert!(
            red.to_string()
                .contains("scenarios that called nothing of the SDK: quiet")
        );
    }

    #[test]
    fn a_canary_that_held_or_went_red_otherwise_is_red() {
        for red_by in [None, Some(FailureKind::Crash), Some(FailureKind::Timeout)] {
            let recorder = Recorder::default();
            recorder.begin_scenario("canary", "canary", 2, Some(1));
            recorder.op(line(0, "call", OpKind::Sdk, OpResult::Pass));
            recorder.canary_op(
                line(1, "expect.value", OpKind::Expect, OpResult::Pass),
                red_by,
            );
            recorder.end_scenario(1);
            let red = recorder.finish(&run(), None).expect_err("red");
            assert_eq!(red.canary, ["canary"], "{red_by:?}");
            assert_eq!(red.failed, ["canary: expect.value"], "{red_by:?}");
        }
    }

    #[test]
    fn a_canary_red_at_another_operation_than_the_designated_one_is_red() {
        let recorder = Recorder::default();
        recorder.begin_scenario("canary", "canary", 3, Some(2));
        recorder.op(line(0, "call", OpKind::Sdk, OpResult::Pass));
        recorder.canary_op(
            line(1, "expect.value", OpKind::Expect, OpResult::Pass),
            Some(FailureKind::Assertion),
        );
        recorder.op(line(2, "expect.value", OpKind::Expect, OpResult::Pass));
        recorder.end_scenario(1);
        let red = recorder.finish(&run(), None).expect_err("red");
        assert_eq!(red.canary, ["canary"]);
    }

    #[test]
    fn a_run_that_discovered_nothing_is_red_and_an_unfinished_scenario_is_closed() {
        let empty = Recorder::default();
        let red = empty.finish(&run(), None).expect_err("red");
        assert_eq!(red.silent, ["the run discovered no scenario"]);

        let open = Recorder::default();
        open.begin_scenario("first", "first", 1, None);
        open.op(line(0, "call", OpKind::Sdk, OpResult::Pass));
        open.begin_scenario("second", "second", 1, None);
        open.op(line(0, "call", OpKind::Sdk, OpResult::Pass));
        let summary = open.finish(&run(), None).expect("both are closed");
        assert_eq!(summary.declared, 2);
    }

    #[test]
    fn evidence_that_cannot_be_written_is_red() {
        let dir = scratch("unwritable");
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("file");
        std::fs::write(&file, "x").expect("file");
        let recorder = Recorder::default();
        scenario(
            &recorder,
            "s",
            None,
            &[line(0, "call", OpKind::Sdk, OpResult::Pass)],
        );
        let red = recorder
            .finish(&run(), Some(&file.join("below")))
            .expect_err("red");
        assert!(red.evidence.is_some());
        assert!(red.to_string().contains("the evidence was not written"));
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    fn mop(op: &str, kind: OpKind, idiom: Option<&str>) -> ManifestOp {
        ManifestOp {
            op: op.into(),
            kind,
            idiom: idiom.map(str::to_owned),
            step: 0,
            when_block: None,
            call: false,
        }
    }

    #[test]
    fn a_when_block_that_does_not_make_exactly_one_export_call_is_refused() {
        let within = |call| ManifestOp {
            when_block: Some(0),
            call,
            ..mop("call", OpKind::Sdk, None)
        };
        let render = |ops| render_manifest(&[mscenario("s", ops, None)]);
        for (ops, n) in [
            (vec![within(false)], 0),
            (vec![within(true), within(true)], 2),
        ] {
            assert_eq!(
                render(ops),
                Err(ManifestError::WhenCalls {
                    at: "sdk_call/s".into(),
                    block: 0,
                    n
                })
            );
        }
        let text = render(vec![within(false), within(true)]).expect("one call");
        assert!(
            text.contains("\"step\": 0, \"when_block\": 0, \"call\": true}"),
            "{text}"
        );
    }

    fn mscenario(slug: &str, ops: Vec<ManifestOp>, canary: Option<usize>) -> ManifestScenario {
        ManifestScenario {
            feature: "sdk_call".into(),
            slug: slug.into(),
            title: format!("title of {slug}"),
            ops,
            canary,
        }
    }

    #[test]
    fn the_manifest_is_canonical_and_sorted_whatever_the_input_order() {
        let a = mscenario("a", vec![mop("call", OpKind::Sdk, Some("await"))], None);
        let b = mscenario(
            "b",
            vec![
                mop("call", OpKind::Sdk, None),
                mop("expect.value", OpKind::Expect, None),
            ],
            Some(1),
        );
        let one = render_manifest(&[b.clone(), a.clone()]).expect("manifest");
        assert_eq!(one, render_manifest(&[a, b]).expect("manifest"));
        assert!(
            one.starts_with(
                "{\n  \"schema\": \"bones.sdk.manifest.v2\",\n  \"idioms\": [\"await\""
            )
        );
        assert!(one.ends_with("  ]\n}\n"));
        assert!(one.contains("\"slug\": \"a\", \"title\": \"title of a\", \"ops_expected\": 1, \"sdk_ops\": 1, \"canary\": null"));
        assert!(one.contains("\"slug\": \"b\", \"title\": \"title of b\", \"ops_expected\": 2, \"sdk_ops\": 1, \"canary\": 1"));
        assert!(one.contains("\"idiom\": \"await\""));
    }

    #[test]
    fn the_manifest_knows_thirty_one_idioms_and_requires_twenty_four() {
        let idioms = required_idioms();
        assert_eq!(idioms.len(), 31);
        assert!(idioms.contains(&"host.span_end") && idioms.contains(&"error.format"));
        assert!(idioms.contains(&"host.remember") && idioms.contains(&"host.bare"));
        let mut seen = idioms.clone();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 31);
        assert_eq!(manifest_idioms(&[]).len(), 24);
        assert!(
            SCOPED_IDIOMS
                .iter()
                .all(|idiom| !manifest_idioms(&[]).contains(idiom))
        );
    }

    #[test]
    fn a_scoped_idiom_is_listed_only_when_an_op_carries_it() {
        let plain = mscenario("a", vec![mop("call", OpKind::Sdk, Some("await"))], None);
        let rendered = render_manifest(std::slice::from_ref(&plain)).expect("manifest");
        for idiom in SCOPED_IDIOMS {
            assert!(!rendered.contains(&format!("\"{idiom}\"")), "{idiom}");
        }
        assert!(rendered.contains("\"cache\""));
        assert!(!rendered.contains("object."));

        let loads = mscenario(
            "b",
            vec![
                mop("call", OpKind::Sdk, None),
                mop("catalog.load", OpKind::Sdk, Some("catalog.load")),
            ],
            None,
        );
        let rendered = render_manifest(&[plain, loads]).expect("manifest");
        let listed = rendered
            .lines()
            .find(|line| line.starts_with("  \"idioms\""))
            .expect("the idioms line");
        assert!(listed.contains("\"catalog.load\""));
        assert!(!listed.contains("\"catalog.render\"") && !listed.contains("\"object."));
    }

    #[test]
    fn an_op_idiom_outside_the_known_set_is_refused_and_a_scoped_one_is_known() {
        let sdk = |idiom: &str| mscenario("a", vec![mop("call", OpKind::Sdk, Some(idiom))], None);
        assert_eq!(
            render_manifest(&[sdk("nonsense")]),
            Err(ManifestError::Idiom("nonsense".into()))
        );
        for idiom in required_idioms() {
            assert!(render_manifest(&[sdk(idiom)]).is_ok(), "{idiom}");
        }
    }

    #[test]
    fn a_manifest_that_cannot_be_trusted_is_refused() {
        let sdk = || mop("call", OpKind::Sdk, None);
        let twice = [
            mscenario("a", vec![sdk()], None),
            mscenario("a", vec![sdk()], None),
        ];
        assert_eq!(
            render_manifest(&twice),
            Err(ManifestError::Duplicate("sdk_call/a".into()))
        );
        let silent = [mscenario(
            "a",
            vec![mop("fixture", OpKind::Fixture, None)],
            None,
        )];
        assert_eq!(
            render_manifest(&silent),
            Err(ManifestError::Silent("sdk_call/a".into()))
        );
        let not_expect = [mscenario("a", vec![sdk()], Some(0))];
        assert_eq!(
            render_manifest(&not_expect),
            Err(ManifestError::Designated("sdk_call/a".into()))
        );
        let beyond = [mscenario("a", vec![sdk()], Some(4))];
        assert_eq!(
            render_manifest(&beyond),
            Err(ManifestError::Designated("sdk_call/a".into()))
        );
        let unknown = [mscenario(
            "a",
            vec![mop("call", OpKind::Sdk, Some("teleport"))],
            None,
        )];
        assert_eq!(
            render_manifest(&unknown),
            Err(ManifestError::Idiom("teleport".into()))
        );
        for error in [
            ManifestError::Duplicate("x".into()),
            ManifestError::Silent("x".into()),
            ManifestError::Designated("x".into()),
            ManifestError::Idiom("x".into()),
        ] {
            assert!(error.to_string().contains('x'));
        }
    }

    #[test]
    fn every_idiom_the_manifest_requires_has_an_op_that_exercises_it() {
        use serde_json::json;

        let ops = [
            json!({"op": "call", "id": "o1", "sdk": "o0", "client": "widgets", "method": "get_widget", "args": {}}),
            json!({"op": "call.concurrent", "id": "o1", "sdk": "o0", "client": "widgets", "method": "get_widget", "args": {}, "n": 2}),
            json!({"op": "call.each", "id": "o1", "sdk": "o0", "client": "widgets", "method": "get_widget", "each": [{"id": "w1"}, {"id": "w2"}]}),
            json!({"op": "list.open", "id": "o2", "sdk": "o0", "client": "numbers", "method": "list", "args": {}}),
            json!({"op": "list.next", "id": "o3", "of": "o2"}),
            json!({"op": "list.first_page", "id": "o3", "of": "o2"}),
            json!({"op": "list.with_prefetch", "of": "o2", "pages": 1}),
            json!({"op": "list.resume_at", "of": "o2", "cursor": "c1"}),
            json!({"op": "list.cancel", "of": "o2"}),
            json!({"op": "list.span", "id": "o3", "of": "o2"}),
            json!({"op": "walk", "id": "o3", "of": "o2", "by": "pages", "scoped": "none"}),
            json!({"op": "walk", "id": "o3", "of": "o2", "by": "items", "scoped": "none"}),
            json!({"op": "walk", "id": "o3", "of": "o2", "by": "items", "leave_after": 2, "scoped": "none"}),
            json!({"op": "batch.read", "id": "o3", "of": "o2"}),
            json!({"op": "watch.next", "id": "o3", "of": "o2"}),
            json!({"op": "spawn", "id": "o4", "run": {"op": "wait", "ms": 1}}),
            json!({"op": "release", "gc": true}),
            json!({"op": "release", "gc": false}),
            json!({"op": "object.release", "of": "o3"}),
            json!({"op": "object.collect"}),
            json!({"op": "host.caller", "subject": "a", "org": "b"}),
            json!({"op": "host.anonymous"}),
            json!({"op": "fleet.bare"}),
            json!({"op": "host.remember", "id": "o6", "sdk": "o0", "widget": "w1"}),
            json!({"op": "host.bare"}),
            json!({"op": "catalog.render", "id": "o5", "of": "o1", "locale": "fr"}),
            json!({"op": "catalog.load", "locale": "de"}),
            json!({"op": "host.tracer", "records": true}),
            json!({"op": "expect.host", "told": 1}),
            json!({"op": "expect.tracer", "spans": []}),
            json!({"op": "expect.error", "of": "o1", "class": "call"}),
            json!({"op": "expect.error", "of": "o1", "says": "x"}),
            json!({"op": "expect.cache", "client": "numbers", "method": "list", "args": {}, "holds": true}),
        ];
        let produced: std::collections::BTreeSet<&str> = ops
            .iter()
            .map(|value| idiom_of(&serde_json::from_value(value.clone()).expect("an op")))
            .map(|idiom| idiom.expect("every op of the list exercises an idiom"))
            .collect();
        let required: std::collections::BTreeSet<&str> = required_idioms().into_iter().collect();
        assert_eq!(produced, required);
        for plain in [
            json!({"op": "open", "id": "o0", "base": "server"}),
            json!({"op": "object.call", "id": "o5", "of": "o3", "method": "name", "args": {}}),
            json!({"op": "expect.host", "refreshed": 1}),
            json!({"op": "gate.release"}),
            json!({"op": "host.trace", "trace": "t", "span": "s"}),
            json!({"op": "join", "id": "o5", "of": "o4"}),
        ] {
            assert_eq!(
                idiom_of(&serde_json::from_value(plain).expect("an op")),
                None
            );
        }
    }
}

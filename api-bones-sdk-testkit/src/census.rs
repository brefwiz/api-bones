// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The census of one lane run: every command the Rust steps sent to a lane's
//! foreign dispatcher, the step that sent it, and whether the foreign side
//! answered it with a native report.
//!
//! A step that sent a command nobody answered is red, and so is a foreign lane
//! that never called one of the exports its run requires (those of the
//! surfaces whose contract the lane executed) or one of the idioms the steps
//! use. A scenario that sent no command to a foreign lane is
//! red too: it was answered by the Rust steps alone, so it proves nothing of
//! the lane. What each pass carried is written to a file of its own in
//! `$BREFWIZ_SDK_EVIDENCE` ([`Pass`]), one line per command, naming the lane,
//! the package and version that answered, the runtime it ran on and the
//! SHA-256 of the dispatch file it ran.
//!
//! A run is judged whole ([`Census::finish`]), or split into partial passes
//! ([`Census::finish_partial`]) whose exports, idioms and guard factories are
//! judged together by `close`.
//!
//! [`v2`] is the evidence of the generated native suites, which replace the
//! dispatch files; this wire-tier census goes with them.

mod pass;
#[cfg(feature = "lane")]
mod union;
pub mod v2;

pub use pass::{EVIDENCE_PREFIX, EVIDENCE_SUFFIX, Pass};
#[cfg(feature = "lane")]
pub use union::{Closed, UnionRed, close};

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The environment variable naming the directory evidence is written to.
pub const EVIDENCE_ENV: &str = "BREFWIZ_SDK_EVIDENCE";

/// The file of the evidence directory the [`v2`] census writes.
pub const EVIDENCE_FILE: &str = "sdk-provenance.jsonl";

/// The lane that calls the Rust client with no foreign dispatcher; it sends no
/// command, so the census asks it for no coverage.
pub const DIRECT: &str = "direct";

/// The idioms every foreign lane must carry: awaiting a call, walking a list,
/// reading a batch, reading a stream, reading ahead, reading the first page
/// alone, resuming a list at a cursor, cancelling, abandoning a call in flight, reading a span, dropping a
/// handle, collecting garbage and the five calls the host answers.
pub const IDIOMS: [&str; 17] = [
    "await",
    "list",
    "prefetch",
    "first_page",
    "resume_at",
    "batch",
    "stream",
    "cancel",
    "abort",
    "span",
    "drop",
    "gc",
    "host.credential",
    "host.anonymous",
    "host.unauthenticated",
    "host.span_start",
    "host.span_end",
];

/// The idioms a lane that formats and loads error catalogs itself must carry
/// besides [`IDIOMS`]: formatting a refusal and loading a locale.
pub const CATALOG_IDIOMS: [&str; 2] = ["catalog.render", "catalog.load"];

/// The idioms a lane must carry: [`IDIOMS`], and [`CATALOG_IDIOMS`] when the lane
/// is owed `catalogs`.
#[must_use]
pub fn owed_idioms(catalogs: bool) -> Vec<&'static str> {
    let mut owed = IDIOMS.to_vec();
    if catalogs {
        owed.extend(CATALOG_IDIOMS);
    }
    owed
}

/// The idiom of the foreign side asking a host interface the caller
/// implements, lent for the call that takes it.
pub const BORROWED_INTERFACE: &str = "host.interface.borrowed";

/// [`BORROWED_INTERFACE`] for an interface the SDK retains after its call.
pub const RETAINED_INTERFACE: &str = "host.interface.retained";

/// The idioms a lane held to the host-interface surface alone must carry, in
/// place of [`IDIOMS`]: awaiting a call, and being asked back of an interface
/// of each lifetime.
pub const HOST_INTERFACE_IDIOMS: [&str; 3] = ["await", BORROWED_INTERFACE, RETAINED_INTERFACE];

/// The idioms a lane held to the client-constructor surface alone must carry,
/// in place of [`IDIOMS`]: awaiting a call. Its exports open one client over
/// another and ask the opened one for the session in hand; no list, stream or
/// handle read is among them.
pub const CLIENT_CONSTRUCTOR_IDIOMS: [&str; 1] = ["await"];

/// The idioms a lane held to the stateful-object surface alone must carry, in
/// place of [`IDIOMS`]: awaiting a call and reading a stream. Its exports open
/// and read objects; no list, batch or host interface is among them.
pub const SDK_OBJECT_IDIOMS: [&str; 2] = ["await", "stream"];

/// What the foreign side said about itself in its first report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Provenance {
    /// The lane: `ffi`, `kotlin`, ...
    pub lane: String,
    /// The package the dispatch drives.
    pub package: String,
    /// The version of that package.
    pub version: String,
    /// The runtime the dispatch runs on.
    pub runtime: String,
    /// The SHA-256 of the dispatch file the lane runs.
    pub dispatch_sha256: String,
}

/// What a command asked the foreign side to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// A call to the export of this name.
    Export(String),
    /// One of [`IDIOMS`].
    Idiom(&'static str),
    /// A request run through the guard this factory builds.
    Guard(String),
}

impl Subject {
    /// The name the evidence gives the subject: the export itself, or the
    /// idiom prefixed so the two never collide.
    fn key(&self) -> String {
        match self {
            Self::Export(name) => name.clone(),
            Self::Idiom(name) => idiom_key(name),
            Self::Guard(factory) => guard_key(factory),
        }
    }
}

fn idiom_key(name: &str) -> String {
    format!("idiom:{name}")
}

fn guard_key(factory: &str) -> String {
    format!("guard:{factory}")
}

/// What is owed that no command covers.
#[derive(Debug, Default, PartialEq, Eq)]
struct Uncovered {
    exports: Vec<String>,
    idioms: Vec<String>,
    guards: Vec<String>,
}

/// The owed `exports`, `idioms` and `guards` that no subject of `carried`, by
/// evidence key, covers: the one judgement of coverage, of a whole run and of
/// the union of its passes.
fn uncovered<'a>(
    carried: &BTreeSet<String>,
    exports: &[&str],
    idioms: &[&str],
    guards: impl IntoIterator<Item = &'a String>,
) -> Uncovered {
    let owed = |names: &[&str], key: fn(&str) -> String| -> Vec<String> {
        names
            .iter()
            .filter(|name| !carried.contains(&key(name)))
            .map(|name| (*name).to_owned())
            .collect()
    };
    Uncovered {
        exports: owed(exports, str::to_owned),
        idioms: owed(idioms, idiom_key),
        guards: guards
            .into_iter()
            .filter(|factory| !carried.contains(&guard_key(factory)))
            .cloned()
            .collect(),
    }
}

/// The lines a red judgement says about coverage.
fn coverage_lines(
    lines: &mut Vec<String>,
    exports: &[String],
    idioms: &[String],
    guards: &[String],
) {
    for (what, names) in [
        ("exports no command called", exports),
        ("idioms no command exercised", idioms),
        ("guard factories no request ran through", guards),
    ] {
        if !names.is_empty() {
            lines.push(format!("{what}: {}", names.join(", ")));
        }
    }
}

#[derive(Debug)]
struct Entry {
    step: String,
    lane: String,
    subject: Subject,
    reported: bool,
}

/// A scenario of the run and the commands it sent.
#[derive(Debug)]
struct Scenario {
    name: String,
    commands: usize,
    open: bool,
}

#[derive(Debug, Default)]
struct State {
    provenance: Provenance,
    entries: Vec<Entry>,
    scenarios: Vec<Scenario>,
    /// The guard factories the run owes a request each.
    guards: BTreeSet<String>,
}

impl State {
    fn foreign(&self) -> bool {
        self.provenance.lane != DIRECT && !self.provenance.lane.is_empty()
    }
}

impl State {
    fn summary(&self) -> Summary {
        Summary {
            commands: self.entries.len(),
            reported: self.entries.iter().filter(|entry| entry.reported).count(),
        }
    }
}

/// What a finished census counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// The commands the steps sent.
    pub commands: usize,
    /// The commands the foreign side answered.
    pub reported: usize,
}

/// Why a census is red. Every field that is not empty is a reason.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Red {
    /// `step: subject` of each command that has no native report.
    pub unreported: Vec<String>,
    /// The required exports that no command called.
    pub exports: Vec<String>,
    /// The idioms that no command exercised.
    pub idioms: Vec<String>,
    /// The owed guard factories that no request ran through.
    pub guards: Vec<String>,
    /// The scenarios that sent no command to the foreign lane.
    pub silent: Vec<String>,
    /// Why the evidence could not be written.
    pub evidence: Option<String>,
}

impl Red {
    fn is_green(&self) -> bool {
        self.unreported.is_empty()
            && self.exports.is_empty()
            && self.idioms.is_empty()
            && self.guards.is_empty()
            && self.silent.is_empty()
            && self.evidence.is_none()
    }
}

impl fmt::Display for Red {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut lines = Vec::new();
        if !self.unreported.is_empty() {
            lines.push(format!(
                "steps sent commands that have no native report: {}",
                self.unreported.join("; ")
            ));
        }
        coverage_lines(&mut lines, &self.exports, &self.idioms, &self.guards);
        if !self.silent.is_empty() {
            lines.push(format!(
                "scenarios that sent no command to the lane: {}",
                self.silent.join("; ")
            ));
        }
        if let Some(reason) = &self.evidence {
            lines.push(format!("the evidence was not written: {reason}"));
        }
        write!(f, "{}", lines.join("\n"))
    }
}

impl std::error::Error for Red {}

/// The census of one run.
#[derive(Debug, Default)]
pub struct Census {
    state: Mutex<State>,
}

/// A recorded command, until the foreign side answers it.
#[derive(Debug)]
pub struct Ticket<'a> {
    census: &'a Census,
    index: usize,
}

impl Ticket<'_> {
    /// The foreign side answered the command with a native report.
    pub fn report(self) {
        self.census.lock().entries[self.index].reported = true;
    }
}

impl Census {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// States what the foreign side said about itself in its first report.
    pub fn set_provenance(&self, provenance: Provenance) {
        self.lock().provenance = provenance;
    }

    /// What the foreign side said about itself.
    pub fn provenance(&self) -> Provenance {
        self.lock().provenance.clone()
    }

    /// States the guard factories the run owes a request each.
    pub fn owe_guards(&self, factories: impl IntoIterator<Item = String>) {
        self.lock().guards.extend(factories);
    }

    /// Records that `step` sent a command about `subject` to `lane`.
    pub fn record(&self, step: &str, lane: &str, subject: Subject) -> Ticket<'_> {
        let mut state = self.lock();
        state.entries.push(Entry {
            step: step.to_owned(),
            lane: lane.to_owned(),
            subject,
            reported: false,
        });
        Ticket {
            census: self,
            index: state.entries.len() - 1,
        }
    }

    /// States that the scenario `name` starts: the commands sent from now on
    /// belong to it, until it ends.
    pub fn begin_scenario(&self, name: &str) {
        self.lock().scenarios.push(Scenario {
            name: name.to_owned(),
            commands: 0,
            open: true,
        });
    }

    /// States that the scenario that started last has ended.
    pub fn end_scenario(&self) {
        if let Some(scenario) = self.lock().scenarios.last_mut() {
            scenario.open = false;
        }
    }

    /// States that a command went to the lane; it belongs to the scenario
    /// that is running, and to none when no scenario is.
    pub fn sent(&self) {
        if let Some(scenario) = self.lock().scenarios.last_mut()
            && scenario.open
        {
            scenario.commands += 1;
        }
    }

    /// How many commands were recorded and how many were answered.
    pub fn count(&self) -> Summary {
        self.lock().summary()
    }

    /// Closes the census of a whole run: red when a command has no native
    /// report, and, for a foreign lane, when a scenario sent none, or an export
    /// of `exports`, an idiom of `idioms` or an owed guard factory has no
    /// command. `exports` are the exports the run requires: those whose surface
    /// contract the lane executed, never the exports of a surface another lane
    /// proves. Evidence goes to `pass` when given, red or not.
    ///
    /// # Errors
    ///
    /// [`Red`], naming every reason.
    pub fn finish(
        &self,
        exports: &[&str],
        idioms: &[&str],
        pass: Option<&Pass>,
    ) -> Result<Summary, Box<Red>> {
        self.judge(Some((exports, idioms)), pass)
    }

    /// Closes the census of one partial pass of a run: red on what the pass
    /// alone answers for, a command with no native report, a scenario that
    /// sent no command to a foreign lane and evidence that could not be
    /// written. The exports, idioms and guard factories are owed by the passes
    /// together and are judged by `close` over their evidence.
    ///
    /// # Errors
    ///
    /// [`Red`], naming every reason.
    pub fn finish_partial(&self, pass: &Pass) -> Result<Summary, Box<Red>> {
        self.judge(None, Some(pass))
    }

    fn judge(
        &self,
        owed: Option<(&[&str], &[&str])>,
        pass: Option<&Pass>,
    ) -> Result<Summary, Box<Red>> {
        let state = self.lock();
        let mut red = Red::default();
        let summary = state.summary();
        for entry in state.entries.iter().filter(|entry| !entry.reported) {
            red.unreported
                .push(format!("{}: {}", entry.step, entry.subject.key()));
        }
        if state.foreign() {
            red.silent.extend(
                state
                    .scenarios
                    .iter()
                    .filter(|scenario| scenario.commands == 0)
                    .map(|scenario| scenario.name.clone()),
            );
            if let Some((exports, idioms)) = owed {
                let carried = state.entries.iter().map(|e| e.subject.key()).collect();
                let missing = uncovered(&carried, exports, idioms, &state.guards);
                red.exports = missing.exports;
                red.idioms = missing.idioms;
                red.guards = missing.guards;
            }
        }
        if let Some(pass) = pass
            && let Err(why) = pass.finish(&state)
        {
            red.evidence = Some(why);
        }
        if red.is_green() {
            Ok(summary)
        } else {
            Err(Box::new(red))
        }
    }
}

/// `text` as a JSON string.
fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The directory `value` of [`EVIDENCE_ENV`] names; none when it is unset or
/// empty.
#[must_use]
pub fn evidence_dir(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The census of the process.
#[must_use]
pub fn global() -> &'static Census {
    static CENSUS: OnceLock<Census> = OnceLock::new();
    CENSUS.get_or_init(Census::default)
}

/// Records on the census of the process that `step` sent a command about
/// `subject` to `lane`.
#[must_use]
pub fn record(step: &str, lane: &str, subject: Subject) -> Ticket<'static> {
    global().record(step, lane, subject)
}

/// States on the census of the process that the scenario `name` starts.
pub fn begin_scenario(name: &str) {
    global().begin_scenario(name);
}

/// States on the census of the process that the running scenario ended.
pub fn end_scenario() {
    global().end_scenario();
}

/// States on the census of the process that a command went to the lane.
pub fn sent() {
    global().sent();
}

#[cfg(test)]
mod tests {
    use super::*;

    const GET: &str = "api_bones__WidgetsClient__get_widget";

    fn kotlin() -> Provenance {
        Provenance {
            lane: "kotlin".into(),
            package: "com.brefwiz.apibones.testservice".into(),
            version: "0.0.0".into(),
            runtime: "jvm 21".into(),
            dispatch_sha256: "ab12".into(),
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("census-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_lane_that_carried_everything_is_green() {
        let census = Census::default();
        census.set_provenance(kotlin());
        census
            .record("get", "kotlin", Subject::Export(GET.into()))
            .report();
        census
            .record("get", "kotlin", Subject::Idiom("await"))
            .report();
        let summary = census.finish(&[GET], &["await"], None).expect("green");
        assert_eq!(
            summary,
            Summary {
                commands: 2,
                reported: 2
            }
        );
        assert_eq!(census.count(), summary);
        assert_eq!(census.provenance(), kotlin());
    }

    #[test]
    fn a_call_step_without_a_native_report_is_red() {
        let census = Census::default();
        census.set_provenance(kotlin());
        let _lost = census.record(
            "the caller gets the widget",
            "kotlin",
            Subject::Export(GET.into()),
        );
        census
            .record("a list", "kotlin", Subject::Idiom("list"))
            .report();
        let red = census.finish(&[GET], &["list"], None).expect_err("red");
        assert_eq!(
            red.unreported,
            [format!("the caller gets the widget: {GET}")]
        );
        assert!(red.exports.is_empty() && red.idioms.is_empty());
        assert_eq!(
            census.count(),
            Summary {
                commands: 2,
                reported: 1
            }
        );
    }

    #[test]
    fn an_export_or_idiom_with_no_command_is_red_in_a_foreign_lane() {
        let census = Census::default();
        census.set_provenance(kotlin());
        census
            .record("get", "kotlin", Subject::Export(GET.into()))
            .report();
        census
            .record("get", "kotlin", Subject::Idiom("await"))
            .report();
        let red = census
            .finish(
                &[GET, "api_bones__NumbersClient__list"],
                &["await", "gc"],
                None,
            )
            .expect_err("red");
        assert_eq!(red.exports, ["api_bones__NumbersClient__list"]);
        assert_eq!(red.idioms, ["gc"]);
        let shown = red.to_string();
        assert!(
            shown.contains("exports no command called: api_bones__NumbersClient__list"),
            "{shown}"
        );
        assert!(shown.contains("idioms no command exercised: gc"), "{shown}");
    }

    #[test]
    fn a_lane_that_sent_nothing_is_red_for_every_export_and_idiom() {
        let census = Census::default();
        census.set_provenance(kotlin());
        let red = census.finish(&[GET], &IDIOMS, None).expect_err("red");
        assert_eq!(red.exports, [GET]);
        assert_eq!(red.idioms.len(), IDIOMS.len());
    }

    #[test]
    fn an_owed_guard_factory_no_request_ran_through_is_red() {
        let census = Census::default();
        census.set_provenance(Provenance {
            lane: "typescript".to_owned(),
            ..Provenance::default()
        });
        census.owe_guards(["requireAuth".to_owned(), "requireGrant".to_owned()]);
        census
            .record(
                "step",
                "typescript",
                Subject::Guard("requireAuth".to_owned()),
            )
            .report();
        let red = census.finish(&[], &[], None).expect_err("red");
        assert_eq!(red.guards, ["requireGrant"]);
        assert!(
            red.to_string()
                .contains("guard factories no request ran through: requireGrant"),
            "{red}"
        );
    }

    #[test]
    fn a_lane_owed_catalogs_owes_the_catalog_idioms_and_the_others_do_not() {
        assert_eq!(owed_idioms(false), IDIOMS.to_vec());
        let owed = owed_idioms(true);
        assert_eq!(owed.len(), IDIOMS.len() + CATALOG_IDIOMS.len());
        assert!(
            IDIOMS
                .iter()
                .chain(&CATALOG_IDIOMS)
                .all(|i| owed.contains(i))
        );
    }

    #[test]
    fn a_lane_owed_catalogs_that_rendered_none_is_red_and_one_that_did_is_green() {
        let carried = |idioms: &[&'static str]| {
            let census = Census::default();
            census.set_provenance(kotlin());
            for idiom in idioms {
                census
                    .record("a step", "kotlin", Subject::Idiom(idiom))
                    .report();
            }
            census
        };
        let without_render = carried(&["await", "catalog.load"]);
        let red = without_render
            .finish(&[], &["await", "catalog.render", "catalog.load"], None)
            .expect_err("no catalog.render ran");
        assert_eq!(red.idioms, ["catalog.render"]);
        let every = carried(&["await", "catalog.render", "catalog.load"]);
        every
            .finish(&[], &["await", "catalog.render", "catalog.load"], None)
            .expect("green");
        let not_owed = carried(&["await"]);
        not_owed.finish(&[], &["await"], None).expect("green");
    }

    #[test]
    fn a_scenario_that_sent_no_command_to_a_foreign_lane_is_red() {
        let census = Census::default();
        census.set_provenance(kotlin());
        census.begin_scenario("it asks the lane");
        census.sent();
        census.end_scenario();
        census.begin_scenario("the steps answer alone");
        census.end_scenario();
        let red = census.finish(&[], &[], None).expect_err("red");
        assert_eq!(red.silent, ["the steps answer alone"]);
        let shown = red.to_string();
        assert!(
            shown.contains("scenarios that sent no command to the lane: the steps answer alone"),
            "{shown}"
        );
    }

    #[test]
    fn a_command_outside_a_scenario_belongs_to_none() {
        let census = Census::default();
        census.set_provenance(kotlin());
        census.sent();
        census.end_scenario();
        census.begin_scenario("first");
        census.end_scenario();
        census.sent();
        let red = census.finish(&[], &[], None).expect_err("red");
        assert_eq!(red.silent, ["first"]);
    }

    #[test]
    fn the_direct_lane_and_an_unnamed_lane_are_asked_for_no_coverage() {
        for lane in [DIRECT, ""] {
            let census = Census::default();
            census.set_provenance(Provenance {
                lane: lane.into(),
                ..Provenance::default()
            });
            census.begin_scenario("it calls the client directly");
            census.end_scenario();
            let summary = census.finish(&[GET], &IDIOMS, None).expect("green");
            assert_eq!(
                summary,
                Summary {
                    commands: 0,
                    reported: 0
                }
            );
        }
    }

    fn evidence_of(pass: &Pass) -> Vec<String> {
        std::fs::read_to_string(pass.path())
            .expect("evidence")
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_evidence_names_each_command_with_the_provenance_of_the_lane() {
        let dir = scratch("evidence");
        let census = Census::default();
        census.set_provenance(kotlin());
        census
            .record("say \"hi\"\n", "kotlin", Subject::Export(GET.into()))
            .report();
        census.record("wait", "kotlin", Subject::Idiom("gc"));
        census.owe_guards(["requireAuth".to_owned()]);
        let pass = Pass::start(&dir, "cd34");
        let red = census
            .finish(&[], &[], Some(&pass))
            .expect_err("one is unanswered");
        assert_eq!(red.unreported.len(), 1);
        let provenance = "\"lane\":\"kotlin\",\"package\":\"com.brefwiz.apibones.testservice\",\"version\":\"0.0.0\",\"runtime\":\"jvm 21\",\"dispatch_sha256\":\"ab12\"";
        assert_eq!(
            evidence_of(&pass),
            [
                "{\"record\":\"started\",\"contract_sha256\":\"cd34\"}".to_owned(),
                format!(
                    "{{{provenance},\"step\":\"say \\\"hi\\\"\\n\",\"export\":\"{GET}\",\"reported\":true}}"
                ),
                format!(
                    "{{{provenance},\"step\":\"wait\",\"export\":\"idiom:gc\",\"reported\":false}}"
                ),
                format!(
                    "{{\"record\":\"finished\",{provenance},\"contract_sha256\":\"cd34\",\"owed_guards\":[\"requireAuth\"]}}"
                ),
            ]
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn evidence_that_cannot_be_written_is_red() {
        let dir = scratch("unwritable");
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("file");
        std::fs::write(&file, "x").expect("file");
        let census = Census::default();
        census.set_provenance(kotlin());
        census
            .record("get", "kotlin", Subject::Export(GET.into()))
            .report();
        let never_started = Pass::start(&file.join("below"), "cd34");
        let lost = Pass::start(&dir, "cd34");
        std::fs::remove_file(lost.path()).expect("removed");
        for pass in [&never_started, &lost] {
            for red in [
                census.finish(&[GET], &[], Some(pass)).expect_err("red"),
                census.finish_partial(pass).expect_err("red"),
            ] {
                assert!(red.evidence.is_some());
                assert!(red.to_string().contains("the evidence was not written"));
            }
        }
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_pass_with_no_command_is_still_started_and_finished() {
        let dir = scratch("none");
        let pass = Pass::start(&dir, "cd34");
        assert_eq!(evidence_of(&pass).len(), 1);
        Census::default()
            .finish(&[], &[], Some(&pass))
            .expect("green");
        assert_eq!(evidence_of(&pass).len(), 2);
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn two_passes_of_one_directory_write_a_file_each() {
        let dir = scratch("two");
        let (first, second) = (Pass::start(&dir, "a"), Pass::start(&dir, "b"));
        assert_ne!(first.path(), second.path());
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 2);
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_partial_pass_is_judged_on_its_own_commands_and_scenarios_only() {
        let dir = scratch("partial");
        let census = Census::default();
        census.set_provenance(kotlin());
        census.owe_guards(["requireAuth".to_owned()]);
        let pass = Pass::start(&dir, "cd34");
        census.finish_partial(&pass).expect("coverage is not owed");
        census.begin_scenario("the steps answer alone");
        census.end_scenario();
        let _lost = census.record("a step", "kotlin", Subject::Idiom("gc"));
        let red = census.finish_partial(&pass).expect_err("red");
        assert_eq!(red.silent, ["the steps answer alone"]);
        assert_eq!(red.unreported, ["a step: idiom:gc"]);
        assert!(red.exports.is_empty() && red.idioms.is_empty() && red.guards.is_empty());
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn json_strings_escape_what_json_requires() {
        assert_eq!(
            json("a\"b\\c\n\r\t\u{1}é"),
            "\"a\\\"b\\\\c\\n\\r\\t\\u0001é\""
        );
    }

    #[test]
    fn the_evidence_directory_is_the_variable_unless_it_is_empty() {
        assert_eq!(evidence_dir(None), None);
        assert_eq!(evidence_dir(Some("".into())), None);
        assert_eq!(evidence_dir(Some("/e".into())), Some(PathBuf::from("/e")));
    }

    #[test]
    fn the_census_of_the_process_records_and_finishes() {
        record("global", DIRECT, Subject::Idiom("gc")).report();
        let summary = global()
            .finish(&[], &[], None)
            .expect("a direct lane asks for no coverage");
        assert!(summary.commands >= 1);
        assert_eq!(summary.commands, summary.reported);
    }

    #[test]
    fn the_process_census_counts_a_command_for_the_scenario_that_is_running() {
        begin_scenario("process scenario");
        sent();
        sent();
        end_scenario();
        sent();
        let state = global().lock();
        let scenario = state
            .scenarios
            .iter()
            .find(|scenario| scenario.name == "process scenario")
            .expect("the scenario began");
        assert_eq!(scenario.commands, 2);
        assert!(!scenario.open);
    }

    #[test]
    fn a_red_census_says_every_reason_on_its_own_line_and_green_says_nothing() {
        assert_eq!(Red::default().to_string(), "");
        assert!(Red::default().is_green());
        let red = Red {
            unreported: vec!["a: x".into(), "b: y".into()],
            exports: vec!["e1".into(), "e2".into()],
            idioms: vec!["gc".into()],
            guards: vec!["requireAuth".into()],
            silent: vec!["s1".into(), "s2".into()],
            evidence: Some("disk full".into()),
        };
        assert!(!red.is_green());
        assert_eq!(
            red.to_string(),
            "steps sent commands that have no native report: a: x; b: y\n\
             exports no command called: e1, e2\n\
             idioms no command exercised: gc\n\
             guard factories no request ran through: requireAuth\n\
             scenarios that sent no command to the lane: s1; s2\n\
             the evidence was not written: disk full"
        );
    }

    #[test]
    fn a_subject_is_keyed_by_its_export_or_by_its_idiom_prefixed() {
        assert_eq!(Subject::Export("e".into()).key(), "e");
        assert_eq!(Subject::Idiom("gc").key(), "idiom:gc");
    }
}

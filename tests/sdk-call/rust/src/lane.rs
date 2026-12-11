// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The lane: one backend, the fixture it talks to and the corpus it runs.
//!
//! A scenario runs whole through the testkit's interpreter against a fresh
//! namespace of the fixture. The direct lane records its goldens under
//! `SDK_CALL_GOLDEN=record`; every other run, and the ffi lane always, verifies
//! them. A canary runs twice: its steps before the wrong expectation are held
//! to the golden of the scenario it is cut from, and the whole program must
//! then stop at that expectation by assertion. The outcome of the wrong
//! expectation is recorded nowhere and compared with nothing.

use std::any::Any;
use std::fmt::Write as _;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use api_bones_sdk_interp::direct::DirectBackend;
use api_bones_sdk_interp::ffi::FfiBackend;
use api_bones_sdk_interp::served::{Scenario, Server};
use api_bones_sdk_interp::{Backend, Failure, Interp};
use api_bones_sdk_testkit::canary::{self, SOURCE};
use api_bones_sdk_testkit::census::v2::{FailureKind, Recorder, Run};
use api_bones_sdk_testkit::golden::{self, Golden, Mode, RECORDER};
use api_bones_sdk_testkit::program::{ScenarioProgram, sha256_hex};
use futures_util::FutureExt as _;

use crate::corpus::{Corpus, Entry};
use crate::evidence::{self, Reached};

/// The time one scenario of the contract may take: longer than a call budget,
/// so a stream that outlives its budget is judged by its ticks and not by this
/// bound.
pub const SCENARIO_LIMIT: Duration = Duration::from_secs(120);

/// The sources that make the fixture what it is.
const FIXTURE_SOURCES: [&str; 7] = [
    include_str!("../../fixture/src/lib.rs"),
    include_str!("../../fixture/src/front.rs"),
    include_str!("../../fixture/src/ops.rs"),
    include_str!("../../fixture/src/paging.rs"),
    include_str!("../../fixture/src/scenario.rs"),
    include_str!("../../fixture/src/services.rs"),
    include_str!("../../../rust/tests/steps/support.rs"),
];

/// The backend a lane runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The idiomatic Layer 2: the oracle, the only recorder of goldens.
    Direct,
    /// The `api-bones-sdk-ffi` types, held to what the direct lane recorded.
    Ffi,
}

impl Kind {
    /// The name the evidence gives the lane.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Ffi => "ffi",
        }
    }
}

/// Why a program did not run to its end.
#[derive(Debug)]
enum Red {
    /// A step did not hold.
    Failed(Failure),
    /// Every step held and the fixture refused to close the scenario. It is
    /// no step's assertion, so it is never what turns a canary red.
    Unclosed(String),
    /// The interpreter, a backend or the fixture crashed.
    Crash(String),
    /// The scenario outlived [`SCENARIO_LIMIT`].
    Timeout,
}

/// What a harness reads of a scenario that ran: where it stopped, and why a
/// canary's wrong expectation did not go red.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The step that did not hold, with the reason.
    pub stopped: Option<(usize, String)>,
    /// Why the last step of a canary, which must go red by assertion, did not.
    pub canary: Option<String>,
}

impl Verdict {
    /// Why the scenario did not hold, or none when it did.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        let stopped = self.stopped.as_ref().map(|(_, why)| why.as_str());
        stopped.or(self.canary.as_deref())
    }
}

/// A backend, the fixture and the corpus, for the length of a run.
pub struct Lane {
    kind: Kind,
    corpus: Arc<Corpus>,
    server: Server,
    goldens: PathBuf,
    mode: Mode,
    fixture_sha256: String,
    recorder: Recorder,
    produced: Mutex<Vec<(String, String)>>,
}

fn panic_text(panic: &(dyn Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("a panic of no text")
        .to_owned()
}

impl Lane {
    /// Starts the fixture and compiles the features of `features` that the
    /// lane of `target` carries.
    ///
    /// # Errors
    /// When the corpus does not compile or the fixture cannot be served.
    pub async fn start(
        kind: Kind,
        target: &str,
        features: &Path,
        goldens: PathBuf,
    ) -> Result<Arc<Self>, String> {
        let corpus = Arc::new(Corpus::load(features, target)?);
        Self::over(kind, corpus, goldens).await
    }

    /// Starts the fixture for a corpus that is already compiled.
    ///
    /// # Errors
    /// When the fixture cannot be served.
    pub(crate) async fn over(
        kind: Kind,
        corpus: Arc<Corpus>,
        goldens: PathBuf,
    ) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            kind,
            corpus,
            server: Server::start().await?,
            goldens,
            mode: Mode::from_env(),
            fixture_sha256: sha256_hex(FIXTURE_SOURCES.concat().as_bytes()),
            recorder: Recorder::default(),
            produced: Mutex::new(Vec::new()),
        }))
    }

    /// Makes the direct lane record into its golden directory, whatever the
    /// environment says.
    #[cfg(test)]
    pub(crate) fn record_goldens(&mut self) {
        self.mode = Mode::Record;
    }

    /// Every scenario of the corpus, the canaries too, by feature and line.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.corpus.entries()
    }

    /// The canaries of the corpus, which no feature file holds.
    pub fn canaries(&self) -> impl Iterator<Item = &Entry> {
        self.entries().filter(|entry| entry.canary)
    }

    /// Runs `entry` to the end or to the step that stops it.
    pub async fn execute(&self, entry: &Entry) -> Verdict {
        let started = Instant::now();
        let (verdict, reached) = if entry.canary {
            self.canary(entry).await
        } else {
            self.plain(entry).await
        };
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        evidence::record(&self.recorder, entry, ms, &reached);
        verdict
    }

    async fn plain(&self, entry: &Entry) -> (Verdict, Reached) {
        let last = entry.program.steps.len().saturating_sub(1);
        let stopped = match self.attempt(entry, &entry.program).await {
            Ok(golden) => match self.golden(entry, &golden) {
                Ok(()) => return (Verdict::default(), Reached::All),
                Err(text) => Stopped {
                    step: last,
                    kind: FailureKind::Assertion,
                    text,
                },
            },
            Err(red) => Stopped::of(&red, &entry.program),
        };
        stopped.into_verdict()
    }

    async fn canary(&self, entry: &Entry) -> (Verdict, Reached) {
        let program = &entry.program;
        let wrong = program.steps.len() - 1;
        let prefix = ScenarioProgram {
            steps: program.steps[..wrong].to_vec(),
            ..program.clone()
        };
        let golden = match self.attempt(entry, &prefix).await {
            Ok(golden) => golden,
            Err(red) => return Stopped::of(&red, &prefix).into_verdict(),
        };
        if let Err(text) = self.canary_golden(entry, &golden) {
            let step = wrong.saturating_sub(1);
            return Stopped {
                step,
                kind: FailureKind::Assertion,
                text,
            }
            .into_verdict();
        }
        let red = |kind| Reached::Stopped {
            step: wrong,
            kind,
            error: String::new(),
        };
        match self.attempt(entry, program).await {
            Err(Red::Failed(failure)) if failure.step == program.steps[wrong].text => {
                (Verdict::default(), red(FailureKind::Assertion))
            }
            Err(other @ (Red::Crash(_) | Red::Timeout)) => {
                let (kind, why) = match &other {
                    Red::Crash(text) => (FailureKind::Crash, format!("a crash: {text}")),
                    _ => (FailureKind::Timeout, "a timeout".to_owned()),
                };
                let canary = format!("the wrong expectation went red by {why}");
                (
                    Verdict {
                        stopped: None,
                        canary: Some(canary),
                    },
                    red(kind),
                )
            }
            Err(Red::Unclosed(text)) => {
                let canary = format!("the wrong expectation passed, and the close failed: {text}");
                (
                    Verdict {
                        stopped: None,
                        canary: Some(canary),
                    },
                    Reached::All,
                )
            }
            Err(other) => Stopped::of(&other, program).into_verdict(),
            Ok(_) => {
                let canary =
                    "the wrong expectation passed: this assertion cannot go red in this lane";
                (
                    Verdict {
                        stopped: None,
                        canary: Some(canary.to_owned()),
                    },
                    Reached::All,
                )
            }
        }
    }

    /// Runs `scenario` against a fresh namespace of the fixture and closes it.
    async fn attempt(&self, entry: &Entry, scenario: &ScenarioProgram) -> Result<Golden, Red> {
        let opened = self
            .server
            .begin(&scenario.slug, &entry.program_sha256)
            .await
            .map_err(Red::Crash)?;
        let fixture = opened.scenario.clone();
        let (feature, sha) = (entry.feature.as_str(), &*entry.program_sha256);
        let ran = match self.kind {
            Kind::Direct => {
                let backend = DirectBackend::new(opened.base_url, opened.alt_base_url);
                self.drive(backend, fixture, scenario, feature, sha).await
            }
            Kind::Ffi => {
                let backend = FfiBackend::new(&opened.base_url, &opened.alt_base_url);
                self.drive(backend, fixture, scenario, feature, sha).await
            }
        };
        let ended = opened.scenario.end().await;
        let golden = ran?;
        match ended {
            Ok(()) => Ok(golden),
            Err(text) => Err(Red::Unclosed(text)),
        }
    }

    async fn drive<B: Backend>(
        &self,
        backend: B,
        fixture: Scenario,
        scenario: &ScenarioProgram,
        feature: &str,
        program_sha256: &str,
    ) -> Result<Golden, Red> {
        let mut interp = Interp::new(Arc::new(backend), fixture);
        let run = AssertUnwindSafe(async {
            // A foreign lane keeps the revisions its calls cached in a process
            // of its own: the scenario starts from none.
            api_bones_sdk::lane::reset().await;
            interp
                .run(scenario, feature, program_sha256, &self.fixture_sha256)
                .await
        })
        .catch_unwind();
        match tokio::time::timeout(SCENARIO_LIMIT, run).await {
            Err(_) => Err(Red::Timeout),
            Ok(Err(panic)) => Err(Red::Crash(panic_text(&*panic))),
            Ok(Ok(Err(failure))) => Err(Red::Failed(failure)),
            Ok(Ok(Ok(golden))) => Ok(golden),
        }
    }

    /// Records `golden` when this is the direct lane asked to record; else
    /// holds it to the committed file. A feature the Rust core does not carry
    /// has no recorded golden to be held to.
    fn golden(&self, entry: &Entry, golden: &Golden) -> Result<(), String> {
        self.keep(entry, golden)?;
        if !self.corpus.has_golden(&entry.feature) {
            return Ok(());
        }
        if self.kind.name() == RECORDER && self.mode == Mode::Record {
            golden::write(&self.goldens, golden, &entry.program.slug)
        } else {
            golden::verify(&self.goldens, golden, &entry.program.slug)
        }
    }

    /// Adds `golden` to the set the run line names.
    fn keep(&self, entry: &Entry, golden: &Golden) -> Result<(), String> {
        debug_assert_eq!(golden.recorded_by, self.kind.name());
        let rendered = serde_json::to_string(golden).map_err(|error| error.to_string())?;
        self.produced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((
                format!("{}/{}", entry.feature, entry.program.slug),
                rendered,
            ));
        Ok(())
    }

    /// Holds the prefix a canary ran to the golden of the scenario it is cut
    /// from; a canary has no golden of its own.
    fn canary_golden(&self, entry: &Entry, ran: &Golden) -> Result<(), String> {
        self.keep(entry, ran)?;
        let row = canary::ALL
            .into_iter()
            .map(canary::row)
            .find(|row| row.title == entry.program.title)
            .ok_or_else(|| format!("`{}` is no canary", entry.program.title))?;
        let file = golden::path(&self.goldens, SOURCE, row.source);
        let at = |why: String| format!("{}: {why}", file.display());
        let text = std::fs::read_to_string(&file).map_err(|error| at(error.to_string()))?;
        let source: Golden = serde_json::from_str(&text).map_err(|error| at(error.to_string()))?;
        let cut = canary::golden(&entry.program, &source, &entry.program_sha256)?;
        if cut.fixture_sha256 != ran.fixture_sha256 {
            return Err(at("recorded against another fixture".to_owned()));
        }
        let prefix = cut.steps.split_last().map_or(&[][..], |(_, prefix)| prefix);
        if prefix.len() != ran.steps.len() {
            return Err(at("the step count differs".to_owned()));
        }
        prefix.iter().zip(&ran.steps).try_for_each(|(want, got)| {
            if golden::expanded(&want.outcome).map_err(at)? == got.outcome {
                Ok(())
            } else {
                Err(at(format!(
                    "step `{}`: recorded {:?}, got a different outcome",
                    want.text, want.outcome
                )))
            }
        })
    }

    /// Closes a run of the whole corpus: the evidence is written when
    /// `BREFWIZ_SDK_EVIDENCE` names a directory, and a run that is red in any
    /// rule of the evidence, discovered no scenario or ran fewer scenarios
    /// than the corpus holds fails whether or not evidence is written.
    ///
    /// # Errors
    /// The reasons the run is red.
    pub fn finish(&self) -> Result<(), String> {
        self.close(true)
    }

    /// Closes a run a tag expression narrowed: every check of [`Self::finish`]
    /// but the scenario count, which the narrowing makes smaller on purpose.
    ///
    /// # Errors
    /// The reasons the run is red.
    pub fn finish_filtered(&self) -> Result<(), String> {
        self.close(false)
    }

    fn close(&self, whole: bool) -> Result<(), String> {
        let directory = std::env::var_os("BREFWIZ_SDK_EVIDENCE").map(PathBuf::from);
        let mut produced = self
            .produced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        produced.sort();
        let golden_set = produced
            .into_iter()
            .fold(String::new(), |mut set, (key, body)| {
                writeln!(set, "{key}\n{body}").expect("a string");
                set
            });
        let run = self.run_line(sha256_hex(golden_set.as_bytes()));
        let summary = self
            .recorder
            .finish(&run, directory.as_deref())
            .map_err(|red| red.to_string())?;
        Self::held_to_corpus(summary.declared, self.corpus.entries().count(), whole)
    }

    /// Holds the number of scenarios run to the corpus of a whole run, which
    /// must also hold at least one scenario.
    fn held_to_corpus(ran: usize, corpus: usize, whole: bool) -> Result<(), String> {
        if corpus == 0 {
            return Err("the corpus holds no scenario".to_owned());
        }
        if whole && ran != corpus {
            return Err(format!("{ran} scenarios ran, the corpus holds {corpus}"));
        }
        Ok(())
    }

    fn run_line(&self, golden_set_sha256: String) -> Run {
        let env = |name: &str| std::env::var(name).unwrap_or_default();
        Run {
            surface: "sdk-call".to_owned(),
            target: env("SDK_CALL_TARGET"),
            package: env("SDK_CALL_PACKAGE"),
            version: env("SDK_CALL_PACKAGE_VERSION"),
            artifact_kind: env("SDK_CALL_ARTIFACT_KIND"),
            artifact_sha256: env("SDK_CALL_ARTIFACT_SHA256"),
            runtime_name: "rust".to_owned(),
            runtime_version: option_env!("CARGO_PKG_RUST_VERSION")
                .unwrap_or("stable")
                .to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            device: None,
            generated_sha256: env("SDK_CALL_GENERATED_SHA256"),
            program_sha256: self.corpus.program_sha256(),
            golden_set_sha256,
            manifest_sha256: env("SDK_CALL_MANIFEST_SHA256"),
            commit: env("SDK_CALL_COMMIT"),
        }
    }
}

/// A step that stopped a scenario.
struct Stopped {
    step: usize,
    kind: FailureKind,
    text: String,
}

impl Stopped {
    /// The stop `red` makes in `scenario`: a failure names its step by text
    /// and the first step of that text is taken; a crash or a timeout has no
    /// step and is held against the last one.
    fn of(red: &Red, scenario: &ScenarioProgram) -> Self {
        let last = scenario.steps.len().saturating_sub(1);
        match red {
            Red::Failed(failure) => Self {
                step: scenario
                    .steps
                    .iter()
                    .position(|step| step.text == failure.step)
                    .unwrap_or(last),
                kind: FailureKind::Assertion,
                text: failure.text.clone(),
            },
            Red::Unclosed(text) => Self {
                step: last,
                kind: FailureKind::Assertion,
                text: text.clone(),
            },
            Red::Crash(text) => Self {
                step: last,
                kind: FailureKind::Crash,
                text: format!("crashed: {text}"),
            },
            Red::Timeout => Self {
                step: last,
                kind: FailureKind::Timeout,
                text: format!("took longer than {} s", SCENARIO_LIMIT.as_secs()),
            },
        }
    }

    fn into_verdict(self) -> (Verdict, Reached) {
        let reached = Reached::Stopped {
            step: self.step,
            kind: self.kind,
            error: self.text.clone(),
        };
        (
            Verdict {
                stopped: Some((self.step, self.text)),
                canary: None,
            },
            reached,
        )
    }
}

#[cfg(test)]
mod tests {
    use api_bones_sdk_testkit::program::{Base, Client, Op, StepProgram};

    use super::*;

    fn scenario(texts: &[&str]) -> ScenarioProgram {
        ScenarioProgram {
            slug: "s".into(),
            title: "S".into(),
            line: 1,
            steps: texts
                .iter()
                .map(|text| StepProgram {
                    when_block: None,
                    text: (*text).into(),
                    kind: api_bones_sdk_testkit::program::Kind::Sdk,
                    ops: Vec::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_failure_stops_the_step_it_names_and_a_crash_the_last() {
        let program = scenario(&["a", "b", "c"]);
        let failed = Stopped::of(
            &Red::Failed(Failure {
                step: "b".into(),
                text: "no".into(),
            }),
            &program,
        );
        assert_eq!(
            (failed.step, failed.kind, failed.text.as_str()),
            (1, FailureKind::Assertion, "no")
        );
        let unknown = Stopped::of(
            &Red::Failed(Failure {
                step: "z".into(),
                text: "no".into(),
            }),
            &program,
        );
        assert_eq!(unknown.step, 2);
        let crash = Stopped::of(&Red::Crash("boom".into()), &program);
        assert_eq!((crash.step, crash.kind), (2, FailureKind::Crash));
        let unclosed = Stopped::of(&Red::Unclosed("held".into()), &program);
        assert_eq!(
            (unclosed.step, unclosed.kind, unclosed.text.as_str()),
            (2, FailureKind::Assertion, "held")
        );
        let timeout = Stopped::of(&Red::Timeout, &program);
        assert_eq!((timeout.step, timeout.kind), (2, FailureKind::Timeout));
    }

    #[test]
    fn a_canary_whose_close_is_refused_is_not_red_by_assertion() {
        assert!(crate::suite::on_big_stack(Kind::Direct, || async {
            let goldens = crate::scratch("unclosed-goldens");
            let features = PathBuf::from(crate::suite::contract_features());
            let mut lane = Lane::start(Kind::Direct, "rust", &features, goldens.clone())
                .await
                .ok()
                .and_then(Arc::into_inner)
                .unwrap();
            lane.record_goldens();
            let row = canary::row(canary::Form::Static);
            // The golden the canary's prefix is held to.
            let source = lane
                .entries()
                .find(|entry| entry.feature == SOURCE && entry.program.slug == row.source)
                .cloned()
                .unwrap();
            assert_eq!(lane.execute(&source).await, Verdict::default());
            lane.recorder = Recorder::default();

            // A last step that holds and leaves a request parked at the gate,
            // which the fixture refuses to close over.
            let mut entry = lane
                .canaries()
                .find(|entry| entry.program.title == row.title)
                .cloned()
                .unwrap();
            entry.program.steps.last_mut().unwrap().ops = vec![
                Op::HostCaller {
                    subject: "ada".into(),
                    org: "acme".into(),
                    bearer: None,
                },
                Op::Open {
                    id: "held.sdk".into(),
                    base: Base::Server,
                    default_page_size: None,
                },
                Op::GateHold { nth: 1 },
                Op::Spawn {
                    id: "held.call".into(),
                    run: Box::new(Op::Call {
                        id: "held.widget".into(),
                        sdk: "held.sdk".into(),
                        client: Client::Widgets,
                        method: "get_widget".into(),
                        args: serde_json::json!({"id": "w1"}),
                        trace: None,
                    }),
                },
                Op::GateAwaitHeld,
            ];
            let verdict = lane.execute(&entry).await;
            assert_eq!(verdict.stopped, None);
            let why = verdict.refusal().unwrap();
            assert!(why.contains("the close failed"), "{why}");
            assert!(why.contains("still holds a request"), "{why}");
            let red = lane.recorder.finish(&Run::default(), None).unwrap_err();
            assert_eq!(red.canary, [entry.program.title.clone()]);
            std::fs::remove_dir_all(goldens).unwrap();
            true
        }));
    }

    #[test]
    fn a_golden_of_a_feature_the_rust_core_does_not_carry_is_held_to_no_file() {
        assert!(crate::suite::on_big_stack(Kind::Direct, || async {
            let goldens = crate::scratch("uncarried-goldens");
            let features = PathBuf::from(crate::suite::contract_features());
            let mut lane = Lane::start(Kind::Direct, "typescript", &features, goldens.clone())
                .await
                .ok()
                .and_then(Arc::into_inner)
                .unwrap();
            lane.mode = Mode::Verify;
            let entry = lane
                .entries()
                .find(|entry| entry.feature == "sdk_error_catalogs_loading")
                .cloned()
                .unwrap();
            let golden = Golden {
                schema: golden::GOLDEN_SCHEMA.to_owned(),
                recorded_by: RECORDER.to_owned(),
                program_sha256: entry.program_sha256.to_string(),
                fixture_sha256: lane.fixture_sha256.clone(),
                feature: entry.feature.clone(),
                line: entry.program.line,
                title: entry.program.title.clone(),
                steps: Vec::new(),
            };
            assert_eq!(lane.golden(&entry, &golden), Ok(()));
            assert!(!golden::path(&goldens, &entry.feature, &entry.program.slug).exists());
            let held = lane.entries().find(|e| e.feature == "sdk_call").unwrap();
            let owned = Golden {
                feature: held.feature.clone(),
                ..golden
            };
            assert!(lane.golden(held, &owned).unwrap_err().contains("record it"));
            std::fs::remove_dir_all(goldens).unwrap();
            true
        }));
    }

    #[test]
    fn a_stop_is_a_verdict_and_the_evidence_of_the_same_step() {
        let (verdict, reached) = Stopped {
            step: 1,
            kind: FailureKind::Assertion,
            text: "no".into(),
        }
        .into_verdict();
        assert_eq!(verdict.stopped, Some((1, "no".to_owned())));
        assert_eq!(
            reached,
            Reached::Stopped {
                step: 1,
                kind: FailureKind::Assertion,
                error: "no".into()
            }
        );
    }

    #[test]
    fn a_panic_is_told_by_its_text() {
        assert_eq!(panic_text(&"plain"), "plain");
        assert_eq!(panic_text(&String::from("formatted")), "formatted");
        assert_eq!(panic_text(&7_u8), "a panic of no text");
    }

    #[test]
    fn a_whole_run_runs_every_scenario_of_the_corpus() {
        assert_eq!(Lane::held_to_corpus(3, 3, true), Ok(()));
        let short = Lane::held_to_corpus(2, 3, true).unwrap_err();
        assert!(short.contains("2 scenarios ran"), "{short}");
        assert!(Lane::held_to_corpus(4, 3, true).is_err());
    }

    #[test]
    fn a_narrowed_run_may_run_fewer_but_never_an_empty_corpus() {
        assert_eq!(Lane::held_to_corpus(2, 3, false), Ok(()));
        assert!(Lane::held_to_corpus(0, 0, false).is_err());
        assert!(Lane::held_to_corpus(0, 0, true).is_err());
    }

    #[test]
    fn a_scenario_may_run_longer_than_a_call_budget() {
        assert!(SCENARIO_LIMIT > Duration::from_secs(30));
    }
}

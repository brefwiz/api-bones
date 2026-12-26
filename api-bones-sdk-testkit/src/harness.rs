// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The object a foreign dispatcher pumps, and the run it drives.
//!
//! The process that loads the lane library registers the runner of its Rust
//! steps with [`register_runner`]. The foreign side builds a [`LaneHarness`]:
//! that installs the lane every client opens through, starts the runner on a
//! runtime of its own and leaves the foreign side to answer commands through
//! [`LaneHarness::next`] until the run ends with a `finish`. The census closes
//! with the run: a command with no native report, an export no step called or
//! an idiom nothing exercised fails the run.
//!
//! A run configured as a partial pass (`LaneConfig.partial_pass`) is judged on
//! its own commands and scenarios only; its exports, idioms and guard factories
//! are judged with those of the other passes by [`census::close`] over the
//! evidence directory, which a partial pass therefore requires.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use api_bones_sdk::lane;
use api_bones_sdk_ffi::FfiHost;

use crate::census::{self, Census, Pass};
use crate::lane::ForeignLane;
use crate::pump::{Contract, Core};
use crate::wire;

/// What the foreign side configured for the run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunConfig {
    /// The Gherkin features the run reads.
    pub features: String,
    /// The tag expression of the run.
    pub tags: String,
}

/// The future of a run: whether every scenario passed.
pub type RunFuture = Pin<Box<dyn Future<Output = bool> + Send>>;

type Run = dyn Fn(RunConfig) -> RunFuture + Send + Sync;

/// The Rust steps of a process and the exports the foreign lane must carry.
#[derive(Clone)]
pub struct Runner {
    contract: Contract,
    run: Arc<Run>,
}

impl Runner {
    /// A runner of `contract` that runs the scenarios `run` starts.
    #[must_use]
    pub fn new(
        contract: Contract,
        run: impl Fn(RunConfig) -> RunFuture + Send + Sync + 'static,
    ) -> Self {
        Self {
            contract,
            run: Arc::new(run),
        }
    }
}

static RUNNER: OnceLock<Runner> = OnceLock::new();

/// Registers the runner a harness starts. A process has one: `false` when one
/// was registered before.
#[must_use]
pub fn register_runner(runner: Runner) -> bool {
    RUNNER.set(runner).is_ok()
}

/// Why a harness could not start.
#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum HarnessError {
    /// The process registered no runner.
    NoRunner,
    /// The configuration is not a `LaneConfig`.
    Config(String),
    /// The runtime of the run could not start.
    Runtime(String),
}

impl fmt::Display for HarnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRunner => f.write_str("the process registered no runner of the steps"),
            Self::Config(why) | Self::Runtime(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for HarnessError {}

/// What a foreign dispatcher pumps: the commands of the Rust steps out, the
/// reports of the foreign side in.
#[derive(uniffi::Object)]
pub struct LaneHarness {
    core: Arc<Core>,
    runtime: Option<tokio::runtime::Runtime>,
}

#[uniffi::export(async_runtime = "tokio")]
impl LaneHarness {
    /// Starts the run the registered runner drives, configured by the bytes of
    /// a `bones.sdk.testkit.v1.LaneConfig`; empty bytes are the default.
    ///
    /// # Errors
    /// [`HarnessError`] when no runner was registered, the configuration does
    /// not decode or the runtime does not start. A partial pass with no
    /// evidence directory starts no step: the run ends with exit code 2.
    #[uniffi::constructor]
    pub fn new(config: Vec<u8>) -> Result<Arc<Self>, HarnessError> {
        let runner = RUNNER.get().cloned().ok_or(HarnessError::NoRunner)?;
        let started = Self::start(&config, runner, census::global());
        // The exported signature owns the bytes the host handed over.
        drop(config);
        started
    }

    /// The foreign side's turn: the report of the command it ran, its first
    /// `hello` or a `pull`. A `hello` and a `pull` are answered with the next
    /// command, `None` once the run is over; the report of a command returns
    /// `None` at once.
    pub async fn next(&self, report: Vec<u8>) -> Option<Vec<u8>> {
        let next = self.core.next(&report).await;
        // The exported signature owns the bytes the host handed over.
        drop(report);
        next
    }

    /// The host the `open` command named, for the client's `FfiHost`.
    #[must_use]
    pub fn host(&self, id: u64) -> Option<Arc<dyn FfiHost>> {
        self.core.host(id).map(|host| host as Arc<dyn FfiHost>)
    }
}

impl LaneHarness {
    /// The pump the run's commands go through.
    #[must_use]
    pub fn core(&self) -> Arc<Core> {
        Arc::clone(&self.core)
    }

    /// A run of `runner` whose census is `census`.
    fn start(
        config: &[u8],
        runner: Runner,
        census: &'static Census,
    ) -> Result<Arc<Self>, HarnessError> {
        let fallback = census::evidence_dir(std::env::var_os(census::EVIDENCE_ENV));
        Self::start_with(config, runner, census, fallback)
    }

    /// [`Self::start`] with the evidence directory a configuration that names
    /// none falls back to.
    fn start_with(
        config: &[u8],
        runner: Runner,
        census: &'static Census,
        fallback: Option<PathBuf>,
    ) -> Result<Arc<Self>, HarnessError> {
        let config = wire::decode_config(config).map_err(|error| HarnessError::Config(error.0))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("lane-harness")
            .enable_all()
            .build()
            .map_err(|error| HarnessError::Runtime(error.to_string()))?;
        let core = Core::new(runner.contract.clone());
        let lane = ForeignLane::new(Arc::clone(&core), runtime.handle().clone());
        lane::install(lane);
        let evidence = Some(config.evidence_dir.as_str())
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or(fallback);
        let partial = config.partial_pass;
        if partial && evidence.is_none() {
            let why = format!(
                "a partial pass needs an evidence directory: set LaneConfig.evidence_dir or {}",
                census::EVIDENCE_ENV
            );
            eprintln!("the lane run ended: {why}");
            core.end(2, &why);
        } else {
            let pass = evidence.map(|dir| Pass::start(&dir, &runner.contract.digest()));
            let run = RunConfig {
                features: config.features.clone(),
                tags: config.tags.clone(),
            };
            let core = Arc::clone(&core);
            runtime.spawn(drive(core, runner.run, run, census, pass, partial));
        }
        Ok(Arc::new(Self {
            core,
            runtime: Some(runtime),
        }))
    }
}

impl Drop for LaneHarness {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Runs the steps, closes the census and sends the foreign side its `finish`.
async fn drive(
    core: Arc<Core>,
    run: Arc<Run>,
    config: RunConfig,
    census: &'static Census,
    pass: Option<Pass>,
    partial: bool,
) {
    let ran = tokio::spawn(run(config)).await;
    let passed = ran.unwrap_or_else(|error| {
        eprintln!("the steps of the lane stopped: {error}");
        false
    });
    // The census checks the contract against the lane that said hello, so a
    // run whose steps sent nothing still waits for the lane to introduce itself;
    // a foreign side that never does leaves the process to its own timeout.
    let _ = core.ready().await;
    let exit = conclude(&core, census, passed, partial, pass.as_ref());
    core.finish(exit);
}

/// The exit code of a run: 0 when every scenario passed and the census is
/// green, 2 when the run was ended because the foreign side does not match the
/// contract, 1 otherwise. A run ended that way leaves its pass unfinished.
fn conclude(core: &Core, census: &Census, passed: bool, partial: bool, pass: Option<&Pass>) -> i32 {
    if let Some(why) = core.ended() {
        eprintln!("the lane run ended: {why}");
        return 2;
    }
    let judged = match pass {
        Some(pass) if partial => census.finish_partial(pass),
        _ => {
            let owed = core.contract().owed_idioms();
            census.finish(&core.contract().required(), &owed, pass)
        }
    };
    let census_green = match judged {
        Ok(summary) => {
            let scope = if partial {
                " (partial pass: coverage is owed to the close of its evidence)"
            } else {
                ""
            };
            println!(
                "lane {}: {} commands, {} with a native report{scope}",
                core.name(),
                summary.commands,
                summary.reported
            );
            true
        }
        Err(red) => {
            eprintln!("lane {} census is red:\n{red}", core.name());
            false
        }
    };
    i32::from(!(passed && census_green))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::census::{Provenance, Subject, owed_idioms};
    use crate::host::LaneHost;
    use crate::pump::fixtures::{command, contract, good_hello, hello, pull};
    use crate::wire::pb;
    use buffa::Message as _;

    fn leaked() -> &'static Census {
        Box::leak(Box::default())
    }

    fn runner(passed: bool) -> Runner {
        Runner::new(contract(), move |_| Box::pin(async move { passed }))
    }

    /// The exit code the foreign side is told when it sends `first`.
    async fn exit_code(harness: &LaneHarness, first: Vec<u8>) -> i32 {
        let mut report = first;
        loop {
            let bytes = harness.next(report).await.expect("a command");
            let sent = command(&bytes);
            if let Some(pb::command::Op::Finish(finish)) = sent.op {
                return finish.exit_code;
            }
            report = pull();
        }
    }

    fn config(evidence_dir: &str) -> Vec<u8> {
        pb::LaneConfig {
            features: "f".to_owned(),
            tags: "@t".to_owned(),
            evidence_dir: evidence_dir.to_owned(),
            ..pb::LaneConfig::default()
        }
        .encode_to_vec()
    }

    #[tokio::test]
    async fn a_run_that_passes_with_a_green_census_ends_with_exit_code_zero() {
        let harness = LaneHarness::start(&[], runner(true), leaked()).expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 0);
        assert!(harness.core().ended().is_none());
        assert_eq!(harness.core().name(), "kotlin");
    }

    #[tokio::test]
    async fn a_run_with_a_failed_scenario_ends_with_exit_code_one() {
        let harness = LaneHarness::start(&[], runner(false), leaked()).expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 1);
    }

    #[tokio::test]
    async fn steps_that_panic_end_the_run_with_exit_code_one() {
        let panicking = Runner::new(contract(), |_| Box::pin(async { panic!("a step blew up") }));
        let harness = LaneHarness::start(&[], panicking, leaked()).expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 1);
    }

    #[tokio::test]
    async fn a_command_without_a_native_report_turns_the_census_red() {
        let census = leaked();
        let _ = census.record("a step", "kotlin", Subject::Idiom("await"));
        let harness = LaneHarness::start(&[], runner(true), census).expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 1);
    }

    #[tokio::test]
    async fn a_lane_that_calls_every_export_and_idiom_is_green_and_writes_its_evidence() {
        let census = leaked();
        census.set_provenance(Provenance {
            lane: "kotlin".to_owned(),
            ..Provenance::default()
        });
        for export in ["a__get", "a__list"] {
            census
                .record("a step", "kotlin", Subject::Export(export.to_owned()))
                .report();
        }
        for idiom in owed_idioms(false) {
            census
                .record("a step", "kotlin", Subject::Idiom(idiom))
                .report();
        }
        let directory = std::env::temp_dir().join(format!("lane-harness-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let harness =
            LaneHarness::start(&config(&directory.to_string_lossy()), runner(true), census)
                .expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 0);
        let evidence = evidence_in(&directory);
        assert!(evidence.contains("\"export\":\"a__list\""));
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// The evidence of the one pass of `directory`.
    fn evidence_in(directory: &std::path::Path) -> String {
        let mut files = std::fs::read_dir(directory).expect("evidence");
        let file = files.next().expect("one pass").expect("entry").path();
        assert!(files.next().is_none(), "one file per pass");
        std::fs::read_to_string(file).expect("evidence")
    }

    fn partial_config(evidence_dir: &str) -> Vec<u8> {
        pb::LaneConfig {
            evidence_dir: evidence_dir.to_owned(),
            partial_pass: true,
            ..pb::LaneConfig::default()
        }
        .encode_to_vec()
    }

    #[tokio::test]
    async fn a_partial_pass_without_an_evidence_directory_ends_with_exit_code_two() {
        let harness = LaneHarness::start_with(&partial_config(""), runner(true), leaked(), None)
            .expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 2);
        let why = harness.core().ended().expect("ended").to_owned();
        assert!(why.contains("needs an evidence directory"), "{why}");
    }

    #[tokio::test]
    async fn a_partial_pass_that_covers_nothing_is_green_and_finishes_its_evidence() {
        let directory = std::env::temp_dir().join(format!("lane-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let config = partial_config(&directory.to_string_lossy());
        let harness = LaneHarness::start(&config, runner(true), leaked()).expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 0);
        let evidence = evidence_in(&directory);
        assert!(evidence.contains("\"record\":\"started\""));
        assert!(evidence.contains("\"record\":\"finished\""));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[tokio::test]
    async fn a_foreign_side_that_does_not_match_the_contract_ends_the_run_with_exit_code_two() {
        let harness = LaneHarness::start(&[], runner(true), leaked()).expect("starts");
        let stale = hello("kotlin", &["stale"], &[]);
        assert_eq!(exit_code(&harness, stale).await, 2);
        assert!(harness.core().ended().is_some());
    }

    /// The runner of a lane that executes the surface of the loading feature.
    fn catalog_runner() -> Runner {
        let contract = crate::pump::Contract::surfaced([
            ("a__get", crate::pump::Shape::Await, "run"),
            ("a__list", crate::pump::Shape::List, "run"),
        ])
        .executing(["run", crate::pump::CATALOG_SURFACE])
        .expect("surfaces");
        Runner::new(contract, |_| Box::pin(async { true }))
    }

    /// The first report of a lane that says `catalogs` and carries `idioms`.
    fn catalog_hello(catalogs: bool, idioms: Vec<&'static str>) -> Vec<u8> {
        pb::Report {
            outcome: Some(pb::report::Outcome::Hello(Box::new(pb::Hello {
                lane: "typescript".to_owned(),
                exports: vec!["a__get".to_owned(), "a__list".to_owned()],
                idioms: idioms.into_iter().map(str::to_owned).collect(),
                catalogs,
                ..pb::Hello::default()
            }))),
            ..pb::Report::default()
        }
        .encode_to_vec()
    }

    #[tokio::test]
    async fn a_lane_owed_catalogs_that_says_hello_without_them_ends_with_exit_code_two() {
        let harness = LaneHarness::start(&[], catalog_runner(), leaked()).expect("starts");
        let hello = catalog_hello(false, owed_idioms(true));
        assert_eq!(exit_code(&harness, hello).await, 2);
        assert!(harness.core().ended().expect("ended").contains("catalogs"));
    }

    /// A census of a typescript lane that called both exports and every idiom
    /// a lane owed catalogs carries except those `skipping` names.
    fn catalog_census(skipping: &[&str]) -> &'static Census {
        let census = leaked();
        census.set_provenance(Provenance {
            lane: "typescript".to_owned(),
            ..Provenance::default()
        });
        for export in ["a__get", "a__list"] {
            census
                .record("a step", "typescript", Subject::Export(export.to_owned()))
                .report();
        }
        for idiom in owed_idioms(true) {
            if !skipping.contains(&idiom) {
                census
                    .record("a step", "typescript", Subject::Idiom(idiom))
                    .report();
            }
        }
        census
    }

    #[tokio::test]
    async fn a_lane_owed_catalogs_that_runs_no_catalog_render_makes_the_census_red() {
        let census = catalog_census(&["catalog.render"]);
        let harness = LaneHarness::start(&[], catalog_runner(), census).expect("starts");
        let hello = catalog_hello(true, owed_idioms(true));
        assert_eq!(exit_code(&harness, hello).await, 1);
        assert!(harness.core().ended().is_none());
    }

    #[tokio::test]
    async fn a_lane_owed_catalogs_that_ran_every_catalog_idiom_is_green() {
        let harness =
            LaneHarness::start(&[], catalog_runner(), catalog_census(&[])).expect("starts");
        let hello = catalog_hello(true, owed_idioms(true));
        assert_eq!(exit_code(&harness, hello).await, 0);
    }

    /// The exit code of a lane held to the host-interface surface alone whose
    /// census carries `idioms`.
    async fn host_interface_exit_code(idioms: &[&'static str]) -> i32 {
        let census = leaked();
        census.set_provenance(Provenance {
            lane: "typescript".to_owned(),
            ..Provenance::default()
        });
        census
            .record(
                "a step",
                "typescript",
                Subject::Export("a__claim".to_owned()),
            )
            .report();
        for &idiom in idioms {
            census
                .record("a step", "typescript", Subject::Idiom(idiom))
                .report();
        }
        let surface = crate::pump::HOST_INTERFACE_SURFACE;
        let contract =
            crate::pump::Contract::surfaced([("a__claim", crate::pump::Shape::Await, surface)])
                .executing([surface])
                .expect("surfaces");
        let runner = Runner::new(contract, |_| Box::pin(async { true }));
        let harness = LaneHarness::start(&[], runner, census).expect("starts");
        let hello = hello("typescript", &["a__claim"], &owed_idioms(false));
        exit_code(&harness, hello).await
    }

    #[tokio::test]
    async fn a_host_interface_lane_missing_a_host_idiom_makes_the_census_red() {
        assert_eq!(
            host_interface_exit_code(&census::HOST_INTERFACE_IDIOMS).await,
            0
        );
        for missing in [census::BORROWED_INTERFACE, census::RETAINED_INTERFACE] {
            let carried: Vec<_> = census::HOST_INTERFACE_IDIOMS
                .into_iter()
                .filter(|idiom| *idiom != missing)
                .collect();
            assert_eq!(host_interface_exit_code(&carried).await, 1, "{missing}");
        }
    }

    #[tokio::test]
    async fn the_runner_receives_the_configuration_of_the_run() {
        let seen = Arc::new(Mutex::new(None));
        let log = Arc::clone(&seen);
        let recording = Runner::new(contract(), move |config| {
            *log.lock().expect("lock") = Some(config);
            Box::pin(async { true })
        });
        let harness = LaneHarness::start(&config(""), recording, leaked()).expect("starts");
        assert_eq!(exit_code(&harness, good_hello()).await, 0);
        assert_eq!(
            seen.lock().expect("lock").clone(),
            Some(RunConfig {
                features: "f".to_owned(),
                tags: "@t".to_owned(),
            })
        );
    }

    #[tokio::test]
    async fn a_configuration_that_is_not_a_lane_config_is_refused() {
        let Err(error) = LaneHarness::start(&[0xff, 0xff], runner(true), leaked()) else {
            panic!("started");
        };
        assert!(matches!(error, HarnessError::Config(_)));
        assert!(error.to_string().contains("does not decode"));
    }

    #[tokio::test]
    async fn a_host_is_reached_by_the_id_the_open_command_named() {
        let harness = LaneHarness::start(&[], runner(true), leaked()).expect("starts");
        let core = harness.core();
        let id = core.register_host(LaneHost::detached(core.name_cell()));
        assert!(harness.host(id).expect("registered").anonymous());
        assert!(harness.host(id + 1).is_none());
    }

    #[tokio::test]
    async fn a_run_installs_the_foreign_lane_and_the_process_registers_one_runner() {
        match LaneHarness::new(Vec::new()) {
            Err(error) => assert!(matches!(error, HarnessError::NoRunner)),
            Ok(_) => panic!("started without a runner"),
        }
        assert_eq!(
            HarnessError::NoRunner.to_string(),
            "the process registered no runner of the steps"
        );
        assert_eq!(
            HarnessError::Runtime("no threads".to_owned()).to_string(),
            "no threads"
        );
        assert!(register_runner(runner(true)));
        assert!(!register_runner(runner(false)));
        let harness = LaneHarness::new(Vec::new()).expect("starts");
        assert_eq!(lane::current().expect("installed").name(), "foreign");
        assert_eq!(exit_code(&harness, good_hello()).await, 1);
        assert_eq!(lane::current().expect("installed").name(), "kotlin");
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `features/lane_census_union.feature`.
//!
//! The union of a lane's evidence is testkit library code no declared SDK
//! surface exposes -- a pipeline calls it directly (SPEC.md
//! `internal_behavior_owners`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use api_bones_sdk_testkit::census::{
    self, Census, Closed, Pass, Provenance, Subject, Ticket, UnionRed, owed_idioms,
};
use api_bones_sdk_testkit::pb::{self, command::Op, report::Outcome};
use api_bones_sdk_testkit::wire::{decode_command, encode_report};
use api_bones_sdk_testkit::{Contract, LaneHarness, Runner, Shape, register_runner};
use brefwiz_cucumber_steps::{ContractSuite, Refusals, refusal_ledger};
use buffa::Message as _;
use cucumber::{World, given, then, when};

const EXPORTS: [&str; 2] = ["a__get", "a__list"];

fn contract() -> Contract {
    Contract::new([(EXPORTS[0], Shape::Await), (EXPORTS[1], Shape::List)])
}

#[derive(World)]
#[world(init = Self::new)]
struct UnionWorld {
    directory: PathBuf,
    /// A batch export the contract of the scenario declares besides [`EXPORTS`].
    batch: Option<String>,
    /// The evidence directory the lane is configured with; empty for none.
    evidence_dir: String,
    /// A command on the census of the process that nothing has answered.
    unanswered: Option<Ticket<'static>>,
    exit: Option<i32>,
    closed: Option<Result<Closed, Box<UnionRed>>>,
    refusals: Refusals,
}

refusal_ledger!(UnionWorld, refusals);

impl std::fmt::Debug for UnionWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnionWorld").finish_non_exhaustive()
    }
}

impl UnionWorld {
    fn new() -> Self {
        static SCENARIO: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "lane-union-{}-{}",
            std::process::id(),
            SCENARIO.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("an evidence directory");
        Self {
            directory,
            batch: None,
            evidence_dir: String::new(),
            unanswered: None,
            exit: None,
            closed: None,
            refusals: Refusals::default(),
        }
    }

    /// The contract of the whole run of this scenario.
    fn contract(&self) -> Contract {
        let batch = self.batch.clone().map(|name| (name, Shape::Batch));
        Contract::new(
            [
                (EXPORTS[0].to_owned(), Shape::Await),
                (EXPORTS[1].to_owned(), Shape::List),
            ]
            .into_iter()
            .chain(batch),
        )
    }

    fn pass(&self, version: &str, export: &str, idioms: &[&'static str]) {
        let census = Census::default();
        census.set_provenance(Provenance {
            lane: "kotlin".to_owned(),
            version: version.to_owned(),
            ..Provenance::default()
        });
        census
            .record("a step", "kotlin", Subject::Export(export.to_owned()))
            .report();
        for &idiom in idioms {
            census
                .record("a step", "kotlin", Subject::Idiom(idiom))
                .report();
        }
        census
            .finish_partial(&Pass::start(&self.directory, &self.contract().digest()))
            .expect("the pass is green");
    }

    /// Runs a partial pass of a lane that calls nothing to its `finish`.
    async fn harness(&mut self) {
        let config = pb::LaneConfig {
            evidence_dir: self.evidence_dir.clone(),
            partial_pass: true,
            ..pb::LaneConfig::default()
        };
        let harness = LaneHarness::new(config.encode_to_vec()).expect("starts");
        let mut report = encode_report(&pb::Report {
            outcome: Some(Outcome::Hello(Box::new(pb::Hello {
                lane: "kotlin".to_owned(),
                version: "1.0.0".to_owned(),
                exports: EXPORTS.map(str::to_owned).to_vec(),
                idioms: owed_idioms(false).into_iter().map(str::to_owned).collect(),
                ..pb::Hello::default()
            }))),
            ..pb::Report::default()
        });
        loop {
            let bytes = harness.next(report).await.expect("a command");
            if let Some(Op::Finish(finish)) = decode_command(&bytes).expect("decodes").op {
                self.exit = Some(finish.exit_code);
                return;
            }
            report = encode_report(&pb::Report {
                outcome: Some(Outcome::Pull(Box::default())),
                ..pb::Report::default()
            });
        }
    }
}

#[given(expr = "a pass that carried the export {string} and every owed idiom")]
fn given_pass_with_idioms(world: &mut UnionWorld, export: String) {
    world.pass("1.0.0", &export, &world.contract().owed_idioms());
}

#[given(expr = "a pass that carried the export {string} and every owed idiom but {string}")]
fn given_pass_with_idioms_but(world: &mut UnionWorld, export: String, left_out: String) {
    let mut carried = world.contract().owed_idioms();
    carried.retain(|&idiom| idiom != left_out);
    world.pass("1.0.0", &export, &carried);
}

#[given(expr = "the contract also declares the batch export {string}")]
fn given_batch_export(world: &mut UnionWorld, export: String) {
    world.batch = Some(export);
}

#[then(expr = "the contract owes no idiom {string}")]
fn then_not_owed(world: &mut UnionWorld, idiom: String) {
    let owed = world.contract().owed_idioms();
    assert!(!owed.contains(&idiom.as_str()), "{owed:?}");
}

#[given(expr = "a pass that carried the export {string}")]
fn given_pass(world: &mut UnionWorld, export: String) {
    world.pass("1.0.0", &export, &[]);
}

#[given(expr = "a pass of version {string} that carried the export {string}")]
fn given_pass_of_version(world: &mut UnionWorld, version: String, export: String) {
    world.pass(&version, &export, &[]);
}

#[given("a pass that started and never finished")]
fn given_unfinished(world: &mut UnionWorld) {
    let _ = Pass::start(&world.directory, &world.contract().digest());
}

#[given("a lane configured as a partial pass with an evidence directory")]
fn given_config(world: &mut UnionWorld) {
    world.evidence_dir = world.directory.to_string_lossy().into_owned();
}

#[given("a lane configured as a partial pass with no evidence directory")]
fn given_config_without_evidence(world: &mut UnionWorld) {
    world.evidence_dir = String::new();
}

#[given(expr = "a command of the step {string} that the lane never answers")]
fn given_unanswered(world: &mut UnionWorld, named: String) {
    let subject = Subject::Export(EXPORTS[0].to_owned());
    world.unanswered = Some(census::record(&named, "kotlin", subject));
}

#[when("the lane harness runs")]
async fn when_harness(world: &mut UnionWorld) {
    world.harness().await;
    // The census is the process's: the later scenarios owe nothing for this one.
    if let Some(ticket) = world.unanswered.take() {
        ticket.report();
    }
}

#[when("the evidence of the passes is closed")]
fn when_closed(world: &mut UnionWorld) {
    world.closed = Some(census::close(&world.directory, &world.contract()));
}

#[then(expr = "the pass exits with code {int}")]
fn then_exit(world: &mut UnionWorld, code: i32) {
    assert_eq!(world.exit, Some(code));
}

#[then(expr = "the union is green over {int} passes")]
fn then_green(world: &mut UnionWorld, passes: usize) {
    let closed = world.closed.as_ref().expect("closed");
    assert_eq!(closed.as_ref().expect("green").passes, passes);
}

#[then(expr = "the union is red with {string}")]
fn then_red(world: &mut UnionWorld, reason: String) {
    let closed = world.closed.as_ref().expect("closed");
    let shown = closed.as_ref().expect_err("red").to_string();
    assert!(shown.contains(&reason), "{shown}");
}

#[tokio::main]
async fn main() {
    // With the variable exported no pass lacks an evidence directory, so the
    // suite runs in a child that does not inherit it.
    if std::env::var_os(census::EVIDENCE_ENV).is_some() {
        let suite = std::env::current_exe().expect("the suite binary");
        let status = std::process::Command::new(suite)
            .args(std::env::args_os().skip(1))
            .env_remove(census::EVIDENCE_ENV)
            .status()
            .expect("the suite starts");
        std::process::exit(status.code().unwrap_or(1));
    }
    let registered = register_runner(Runner::new(contract(), |_| Box::pin(async { true })));
    assert!(registered, "the process registers one runner");
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/features/lane_census_union.feature"
    );
    // The harness installs the lane and the census of the process.
    ContractSuite::exact(10)
        .serial()
        .run::<UnionWorld>(features)
        .await;
}

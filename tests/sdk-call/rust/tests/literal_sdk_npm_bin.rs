// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_npm_bin.feature` through the literal Rust steps: the
//! function the opener fixture's bin runs, called directly.

use api_bones_sdk::{BinOutcome, Error};
use api_bones_test_service_opener::fixtures::echo_bin;
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, then, when};

#[derive(Default, World)]
struct BinWorld {
    ran: Option<Result<BinOutcome, Error>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(BinWorld, refusals);

impl std::fmt::Debug for BinWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BinWorld").finish_non_exhaustive()
    }
}

#[when(expr = "the caller runs the echo bin with {string}")]
async fn runs(world: &mut BinWorld, line: String) {
    let args = line.split_whitespace().map(str::to_owned).collect();
    world.ran = Some(echo_bin(args).await);
}

#[then(expr = "the bin exits with {int}")]
fn exits(world: &mut BinWorld, code: i32) {
    match world.ran.as_ref().expect("the bin ran") {
        Ok(outcome) => assert_eq!(outcome.exit_code, code),
        // A rejection is what the script turns into exit 1.
        Err(error) => assert_eq!(code, 1, "{error}"),
    }
}

#[then(expr = "the bin writes {string} to stdout")]
fn writes_stdout(world: &mut BinWorld, text: String) {
    let ran = world.ran.as_ref().expect("the bin ran");
    let outcome = ran.as_ref().expect("the export answered");
    assert!(outcome.stdout.lines().any(|line| line == text), "{text}");
}

#[then(expr = "the bin writes {string} to stderr")]
fn writes_stderr(world: &mut BinWorld, text: String) {
    let written = match world.ran.as_ref().expect("the bin ran") {
        Ok(outcome) => outcome.stderr.clone(),
        Err(error) => error.message.clone(),
    };
    assert!(written.contains(&text), "{written}");
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_npm_bin.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<BinWorld>(features)
    .await;
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Gherkin contract both languages answer: the retry budget and the
//! origin pause the calls of one client share.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::RetryBudgetWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_retry_budget_identity.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    // Every scenario builds its own servers and env, so none shares state.
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<RetryBudgetWorld>(features).await;
}

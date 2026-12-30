// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Gherkin contract both languages answer: a refusal says what the
//! organization's plan lacks, a client reads it and does not retry.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::PlanRequirementWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_plan_requirement.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<PlanRequirementWorld>(features).await;
}

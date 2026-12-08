// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_test_only.feature` through the lane runner: with
//! `SDK_LANE=typescript` the TypeScript wrapper's test-only entry answers.

#[path = "test_only/steps.rs"]
mod steps;

use api_bones_sdk_call_contract_rust::run_literal;
use brefwiz_cucumber_steps::{ExecutionMode, ScenarioLifecycle, TwoPass};

/// Runs every scenario of `features`, and says whether all passed.
async fn run(features: String) -> bool {
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run_verdict::<steps::TestOnlyWorld>(
        features,
        ExecutionMode::TwoPass,
        ScenarioLifecycle::default(),
    )
    .await
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_test_only.feature"
    );
    run_literal("sdk-test-only", features, run).await;
}

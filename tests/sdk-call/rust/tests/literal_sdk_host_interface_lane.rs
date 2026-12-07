// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the steps of `sdk_host_interface` through the lane runner: with
//! `SDK_LANE=typescript` the TypeScript wrapper asks the same claims and labels.
//! The run ends the process with its verdict, so a host call the lane still
//! serves on a blocking thread, such as labels that stay pending, does not hold
//! the exit.

use api_bones_sdk_call_contract_rust::run_literal;
use brefwiz_cucumber_steps::{ExecutionMode, ScenarioLifecycle, TwoPass};

#[path = "host_interface/steps.rs"]
mod steps;

use steps::ClaimWorld;

/// Runs every scenario of `features`, and says whether all passed.
async fn steps(features: String) -> bool {
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run_verdict::<ClaimWorld>(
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
        "/../features/sdk_host_interface.feature"
    );
    run_literal("sdk-host-interface", features, steps).await;
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_object.feature` through the literal Rust steps. With
//! `SDK_LANE=typescript` the views are the TypeScript wrapper's, which a
//! caller's drop has the lane free.

#[path = "world.rs"]
mod world;

use api_bones_sdk_call_contract_rust::run_literal;
use brefwiz_cucumber_steps::{ExecutionMode, ScenarioLifecycle, TwoPass};

/// Runs every scenario of `features`, and says whether all passed.
async fn run(features: String) -> bool {
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run_verdict::<world::SdkCallWorld>(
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
        "/../features/sdk_object.feature"
    );
    world::fill_rigs();
    // Held to the surface that owns the file: every export of it must be
    // called.
    run_literal("sdk-object", features, run).await;
}

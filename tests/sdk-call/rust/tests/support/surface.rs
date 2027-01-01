// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! One contract of the shared world run as a surface, in whichever lane
//! `SDK_LANE` selects. A target declares `mod world` beside this module.

use api_bones_sdk_call_contract_rust::run_literal;
use brefwiz_cucumber_steps::{ExecutionMode, ScenarioLifecycle, TwoPass};

use crate::world;

/// Runs every scenario of `features`, and says whether all passed.
async fn run_features(features: String) -> bool {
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

/// Runs `features` as the contract of `surface`, and exits with its verdict.
pub async fn run(surface: &str, features: &str) -> ! {
    world::fill_rigs();
    run_literal(surface, features, run_features).await
}

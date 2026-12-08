// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_test_only.feature` through the literal Rust steps.

#[path = "test_only/steps.rs"]
mod steps;

use brefwiz_cucumber_steps::TwoPass;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_test_only.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<steps::TestOnlyWorld>(features)
    .await;
}

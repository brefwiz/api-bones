// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_peer_refusal.feature` through the literal Rust steps.

#[path = "peer_refusal/steps.rs"]
mod steps;

use brefwiz_cucumber_steps::TwoPass;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_peer_refusal.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<steps::RefusalWorld>(features)
    .await;
}

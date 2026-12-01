// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_call.feature` through the literal Rust steps.

#[path = "world.rs"]
mod world;

use brefwiz_cucumber_steps::TwoPass;

#[tokio::main]
async fn main() {
    let features = concat!(env!("CARGO_MANIFEST_DIR"), "/../features/sdk_call.feature");
    world::fill_rigs();
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 8,
    }
    .run::<world::SdkCallWorld>(features)
    .await;
}

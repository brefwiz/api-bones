// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_host_interface.feature` through the literal Rust
//! steps against the real client.

use brefwiz_cucumber_steps::TwoPass;

#[path = "host_interface/steps.rs"]
mod steps;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_host_interface.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<steps::ClaimWorld>(features)
    .await;
}

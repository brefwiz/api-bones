// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_client_constructor.feature` through the literal Rust
//! steps.

#[path = "steps/jar.rs"]
mod jar;
#[path = "client_constructor/steps.rs"]
mod steps;

use brefwiz_cucumber_steps::TwoPass;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_client_constructor.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<steps::DeskWorld>(features)
    .await;
}

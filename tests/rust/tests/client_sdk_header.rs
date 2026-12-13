// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the client_sdk_header Gherkin contract.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::ClientSdkHeaderWorld;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/client_sdk_header.feature"
    )
    .to_owned();
    // Every scenario holds its own header and bucket cap, so none shares state.
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<ClientSdkHeaderWorld>(features).await;
}

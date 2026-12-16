// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Gherkin contract of the reads the SDK's call helper shares,
//! through the Rust Layer 2 against a Connect server that holds its answers.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::ReadCoalescingWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_read_coalescing.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    // Every scenario builds its own server and client, so none shares state.
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<ReadCoalescingWorld>(features).await;
}

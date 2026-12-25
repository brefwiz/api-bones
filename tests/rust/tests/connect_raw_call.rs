// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Gherkin contract of the raw unary and stream entries against the
//! test service.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::RawCallWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_raw_call.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    // Every scenario builds its own server and client, so none shares state.
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<RawCallWorld>(features).await;
}

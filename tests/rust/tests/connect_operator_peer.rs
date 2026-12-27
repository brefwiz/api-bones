// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the operator peer contract against the Rust SDK; the TypeScript lane
//! answers the same file.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::AnchoredPeerWorld;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/connect_operator_peer.feature"
    )
    .to_owned();
    // Every scenario opens its own peers on ephemeral ports, so none shares state.
    let two_pass = TwoPass {
        // `typescript` rows call over HTTP/1.1, which the Rust operator
        // transport does not speak.
        skip_tags: vec!["wip".into(), "typescript".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<AnchoredPeerWorld>(features).await;
}

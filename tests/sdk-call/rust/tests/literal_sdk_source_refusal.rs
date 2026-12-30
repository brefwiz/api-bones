// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_source_refusal.feature` through the literal Rust
//! steps: a refusal the credential source marks for its caller, through the
//! SDK's call helper against a Connect server.

#[path = "source_refusal/steps.rs"]
mod steps;
#[path = "source_refusal/world.rs"]
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::SourceRefusalWorld;

// One thread: a page fetched ahead that a step saw refused has also been
// handled by the client.
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_source_refusal.feature"
    );
    // Every scenario builds its own server and env, so none shares state.
    TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<SourceRefusalWorld>(features)
    .await;
}

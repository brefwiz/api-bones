// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Gherkin contract of a refusal the credential source does not
//! claim, through the SDK's call helper against a Connect server.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::CallRefusalWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_call_credential_refusals.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    // Every scenario builds its own server and env, so none shares state.
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<CallRefusalWorld>(features).await;
}

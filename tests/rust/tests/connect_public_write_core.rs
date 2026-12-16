// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Gherkin contract both languages answer: the proof, the key and the
//! proof demand of an anonymous public write.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::PublicWriteCoreWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_public_write_core.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<PublicWriteCoreWorld>(features).await;
}

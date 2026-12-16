// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `tests/features/connect_public_write.feature`.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::PublicWriteWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_public_write.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<PublicWriteWorld>(features).await;
}

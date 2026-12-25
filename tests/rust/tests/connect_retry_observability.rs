// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the retry observer contract both languages answer.
mod retry_engine;

use brefwiz_cucumber_steps::TwoPass;
use retry_engine::RetryWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_retry_observability.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<RetryWorld>(features).await;
}

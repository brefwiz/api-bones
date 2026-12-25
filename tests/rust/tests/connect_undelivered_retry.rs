// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the replay contract both languages answer.
mod retry_engine;

use brefwiz_cucumber_steps::TwoPass;
use retry_engine::RetryWorld;

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_undelivered_retry.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into(), "ts-sdk-only".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<RetryWorld>(features).await;
}

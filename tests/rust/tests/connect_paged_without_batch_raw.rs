// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the paged-without-batch contract with every list walked through the
//! SDK core's raw list entry. The refusal to construct a platform client is a
//! Layer 2 binding and reads the same here.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use std::sync::atomic::Ordering;
use world::{THROUGH_RAW_ENTRIES, UnbatchedPagingWorld};

#[tokio::main]
async fn main() {
    let features = format!(
        "{}/../features/connect_paged_without_batch.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    THROUGH_RAW_ENTRIES.store(true, Ordering::SeqCst);
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<UnbatchedPagingWorld>(features).await;
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the rate-limit Gherkin contract through a bare generated client over
//! `ThrottleRetryTransport`: a client with no call type above it waits out a
//! throttle the same way.
mod steps;
mod world;

use std::sync::atomic::Ordering;

use brefwiz_cucumber_steps::TwoPass;
use steps::rate_limit_retry::THROUGH_TRANSPORT;
use world::RateLimitWorld;

#[tokio::main]
async fn main() {
    THROUGH_TRANSPORT.store(true, Ordering::SeqCst);
    let features = format!(
        "{}/../features/connect_rate_limit_retry.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<RateLimitWorld>(features).await;
}

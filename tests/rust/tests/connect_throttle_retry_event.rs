// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Rust-only contract that reports each rate-limit repeat as a
//! `connect.throttle_retry` tracing event.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::{CURRENT, RateLimitWorld};

/// Hands every event to the running scenario's `ThrottleEvents`.
struct Forward;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Forward {
    fn on_event(&self, event: &tracing::Event<'_>, ctx: tracing_subscriber::layer::Context<'_, S>) {
        let current = CURRENT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(events) = current {
            tracing_subscriber::Layer::on_event(&events, event, ctx);
        }
    }
}

/// Records the throttle-retry events of every call in the process, for the
/// scenario that holds the world.
fn install() {
    use tracing_subscriber::layer::SubscriberExt as _;
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Forward))
        .expect("no subscriber was installed before the events lane");
}

#[tokio::main]
async fn main() {
    install();
    let features = format!(
        "{}/../features/connect_throttle_retry_event.feature",
        env!("CARGO_MANIFEST_DIR")
    );
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<RateLimitWorld>(features).await;
}

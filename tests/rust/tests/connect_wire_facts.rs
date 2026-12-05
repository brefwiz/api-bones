// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Rust half of the socket-facts contract: the SDK's calls over the
//! native transport, against a TLS peer that fails them on the wire.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::WireFactsWorld;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/connect_wire_facts.feature"
    )
    .to_owned();
    // Every scenario opens its own peer on an ephemeral port, so none shares state.
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<WireFactsWorld>(features).await;
}

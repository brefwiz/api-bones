// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the Gherkin contract of the server-only transport.
//!
//! The transport reads the platform's roots once per process, so this contract
//! has a binary of its own, where `SSL_CERT_FILE` names the test CA before the
//! first transport is built.
//!
//! `TwoPass` owns scenario selection, concurrency and the census.
mod steps;
mod world;

use brefwiz_cucumber_steps::TwoPass;
use world::ServerOnlyWorld;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/connect_server_only_peer.feature"
    )
    .to_owned();
    // One at a time: the first scenario sets the process environment.
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<ServerOnlyWorld>(features).await;
}

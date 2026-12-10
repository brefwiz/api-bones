// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_host_navigation.feature` through the literal Rust
//! steps: the test service's export that moves the page, over an environment
//! whose navigator records what the core hands it.

use std::sync::{Arc, Mutex};

use api_bones_sdk::Error;
use api_bones_sdk::call::CallEnv;
use api_bones_test_service_l2::WidgetsClient;
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, given, then, when};

#[derive(Default, World)]
struct NavigationWorld {
    widgets: Option<WidgetsClient>,
    moved_to: Arc<Mutex<Vec<String>>>,
    refusal: Option<Error>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(NavigationWorld, refusals);

impl std::fmt::Debug for NavigationWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NavigationWorld")
            .field("refusal", &self.refusal)
            .finish_non_exhaustive()
    }
}

#[given("a host that records the addresses it is moved to")]
fn recording_host(world: &mut NavigationWorld) {
    let moved_to = Arc::clone(&world.moved_to);
    let env = CallEnv::anonymous().with_navigator(move |href| {
        moved_to.lock().expect("record").push(href.to_owned());
        true
    });
    // Nothing is sent: the address only has to be one the client accepts.
    world.widgets = Some(WidgetsClient::new("http://localhost:8080", env).expect("a client"));
}

#[when(expr = "the caller moves the page to {string} through the SDK")]
fn moves(world: &mut NavigationWorld, href: String) {
    let widgets = world.widgets.as_ref().expect("a Given built the client");
    world.refusal = widgets.move_page_to(href).err();
}

#[then(expr = "the host was moved to {string}")]
fn moved(world: &mut NavigationWorld, href: String) {
    assert!(world.refusal.is_none(), "{:?}", world.refusal);
    assert_eq!(*world.moved_to.lock().expect("record"), [href]);
}

#[then(expr = "the move is refused with the platform code {string}")]
fn refused(world: &mut NavigationWorld, platform: String) {
    let error = world.refusal.as_ref().expect("the move was refused");
    assert_eq!(error.platform, platform, "{error:?}");
}

#[then("the host was never moved")]
fn never_moved(world: &mut NavigationWorld) {
    assert!(world.moved_to.lock().expect("record").is_empty());
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_host_navigation.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<NavigationWorld>(features)
    .await;
}

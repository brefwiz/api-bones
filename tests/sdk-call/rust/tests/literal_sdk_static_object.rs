// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_static_object.feature` through the literal Rust steps:
//! the opener fixture's static, used as it is.

use api_bones_test_service_opener::{EMPTY_STORE, EmptyStore};
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, given, then, when};

#[derive(Debug, Default, World)]
struct StoreWorld {
    /// What the store answered when read back after it was given a value.
    held: Option<Option<String>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(StoreWorld, refusals);

#[given(expr = "the static empty store was given {string}")]
fn was_given(_world: &mut StoreWorld, value: String) {
    EmptyStore::set(&EMPTY_STORE, Some(value));
}

#[when("the caller reads the static empty store")]
fn reads(world: &mut StoreWorld) {
    world.held = Some(EmptyStore::get(&EMPTY_STORE));
}

#[then("the static empty store holds nothing")]
fn holds_nothing(world: &mut StoreWorld) {
    let held = world.held.as_ref().expect("the store was read back");
    assert_eq!(held, &None, "the static store kept what it was given");
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_static_object.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<StoreWorld>(features)
    .await;
}

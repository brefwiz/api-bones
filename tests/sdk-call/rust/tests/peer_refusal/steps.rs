// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_peer_refusal.feature`. The call goes through
//! the lane proxy: with no lane it is the real client, with one the wasm
//! wrapper's.

use api_bones_sdk::{Arg, Error};
use api_bones_test_service_opener::fixtures_proxy::open_refused;
use cucumber::{World, given, then, when};

#[derive(Debug, Default, World)]
pub struct RefusalWorld {
    refusal: Option<Error>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RefusalWorld, refusals);

impl RefusalWorld {
    fn refusal(&self) -> &Error {
        self.refusal.as_ref().expect("the opening was refused")
    }
}

#[given("the opener package is ready")]
fn ready(_world: &mut RefusalWorld) {}

#[when("the caller asks the opener package to refuse an opening")]
fn asks(world: &mut RefusalWorld) {
    world.refusal = open_refused().err();
}

#[then(expr = "the opening is refused as {string} by the emitter {string}")]
fn refused_as(world: &mut RefusalWorld, code: String, emitter: String) {
    let refusal = world.refusal();
    assert_eq!((&refusal.code, &refusal.emitter), (&code, &emitter));
}

#[then(expr = "the refused opening reads the Connect code {string} and the platform code {string}")]
fn codes(world: &mut RefusalWorld, connect: String, platform: String) {
    let refusal = world.refusal();
    assert_eq!(refusal.connect_code.as_wire(), connect);
    assert_eq!(refusal.platform, platform);
}

#[then(expr = "the refused opening reads the message {string}")]
fn reads_message(world: &mut RefusalWorld, message: String) {
    assert_eq!(world.refusal().message, message);
}

#[then(expr = "the refused opening reads the argument {string} as {int}")]
fn argument(world: &mut RefusalWorld, name: String, value: i64) {
    assert_eq!(world.refusal().args.get(&name), Some(&Arg::Int64(value)));
}

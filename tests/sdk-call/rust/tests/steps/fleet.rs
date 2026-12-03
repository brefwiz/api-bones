// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_fleet_identity.feature`: a call to a host
//! of the fleet is refused in Rust before anything is sent. A native process
//! of the lane holds no workload identity, so the host has none to switch off.

use cucumber::{given, then};

use super::{SdkCallWorld, refusal};

#[given(expr = "the SDK is opened at {string}")]
fn given_opened_at(world: &mut SdkCallWorld, base: String) {
    world.fleet_base = Some(base);
}

#[given("the host has no workload identity")]
fn given_no_workload_identity(_world: &mut SdkCallWorld) {}

#[then(
    expr = "the call is refused by the emitter {string} as {string} with the platform code {string}"
)]
fn then_refused_by_emitter(
    world: &mut SdkCallWorld,
    emitter: String,
    connect: String,
    platform: String,
) {
    let error = refusal(world);
    assert_eq!(error.emitter, emitter, "refused with {error:?}");
    assert_eq!(
        error.connect_code.as_wire(),
        connect,
        "refused with {error:?}"
    );
    assert_eq!(error.platform, platform, "refused with {error:?}");
}

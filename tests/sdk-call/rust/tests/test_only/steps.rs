// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_test_only.feature`. The call goes through
//! the lane proxy: with no lane it is the real export, built with `test-seed`.

use api_bones_test_service_l2::NumbersClientProxy;
use brefwiz_cucumber_steps::Refusals;
use cucumber::{World, then, when};

/// What one scenario read.
#[derive(Debug, Default, World)]
pub struct TestOnlyWorld {
    answer: Option<u32>,
    refusals: Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(TestOnlyWorld, refusals);

#[when("the caller reads the seeded page size through the SDK")]
fn read_seeded_page_size(world: &mut TestOnlyWorld) {
    world.answer = Some(NumbersClientProxy::seeded_page_size());
}

#[then(expr = "the answer is {int}")]
fn the_answer_is(world: &mut TestOnlyWorld, expected: u32) {
    assert_eq!(world.answer, Some(expected));
}

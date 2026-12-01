// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The first-page and fetch-ahead steps of `../../../sdk-call/features/sdk_call.feature`:
//! an opened numbers list asked for its first page alone, or asked to fetch
//! ahead, through the test service's Layer 2.

use cucumber::{given, when};

use super::SdkCallWorld;

/// Reads the first page of the opened list and keeps what came of it: the
/// page, or the refusal.
async fn read_first_page(world: &mut SdkCallWorld) {
    let list = world.list.clone().expect("a Given opened the list");
    match list.first_page().await {
        Ok(page) => world.first_page = Some(page),
        Err(error) => world.refusal = Some(error),
    }
}

#[given("the caller has read the first page of the opened list")]
async fn given_first_page_alone(world: &mut SdkCallWorld) {
    read_first_page(world).await;
    assert!(world.refusal.is_none(), "{:?}", world.refusal);
}

#[given(expr = "the caller has asked the opened list to fetch {int} page\\(s\\) ahead")]
#[when(expr = "the caller asks the opened list to fetch {int} page\\(s\\) ahead")]
fn ask_ahead(world: &mut SdkCallWorld, pages: u8) {
    world
        .list
        .as_ref()
        .expect("a Given opened the list")
        .set_prefetch(pages);
}

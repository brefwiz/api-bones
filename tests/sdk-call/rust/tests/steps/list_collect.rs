// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Collects the opened numbers list whole.

use api_bones_sdk::Error;
use cucumber::{then, when};

use super::{Number, SdkCallWorld, join_numbers, page_kind_name};

/// What collecting the list answered.
pub type Collected = Result<Vec<Number>, Error>;

fn opened(world: &SdkCallWorld) -> &api_bones_sdk::Handle<api_bones_page::Page<Number>> {
    world.list.as_deref().expect("a Given opened the list")
}

fn collected_numbers(collected: Option<&Collected>) -> String {
    let values: Vec<u32> = collected
        .expect("the caller collected the list")
        .as_ref()
        .expect("the list is collected")
        .iter()
        .map(|number| number.value)
        .collect();
    join_numbers(&values)
}

fn page_refusal(collected: Option<&Collected>) -> Option<(&'static str, u32, u64)> {
    collected
        .and_then(|collected| collected.as_ref().err())
        .and_then(Error::page)
        .map(|detail| {
            (
                page_kind_name(detail.kind),
                detail.delivered_pages,
                detail.delivered_items,
            )
        })
}

#[when("the caller collects every item of the opened list")]
async fn collect(world: &mut SdkCallWorld) {
    let list = opened(world);
    world.collected = Some(list.collect_all().await);
}

#[then(expr = "the collected numbers are {string}")]
fn collected(world: &mut SdkCallWorld, expected: String) {
    assert_eq!(collected_numbers(world.collected.as_ref()), expected);
}

#[then(
    expr = "the collect is refused with a PageError of kind {string} after {int} pages and {int} items and answers no number"
)]
fn refused(world: &mut SdkCallWorld, kind: String, pages: u32, items: u64) {
    let expected = Some((kind.as_str(), pages, items));
    assert_eq!(page_refusal(world.collected.as_ref()), expected);
}

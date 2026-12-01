// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/state_catalog.feature`.
//!
//! Phrases are read through `api_bones_i18n::states::phrase` from the catalogs
//! embedded in the crate, and the check runs over the shipped catalog files.

use std::path::Path;

use api_bones_i18n::states::{check_state_catalogs, phrase};
use cucumber::{given, then, when};

use crate::world::StateCatalogWorld;

const CATALOGS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../api-bones-i18n/catalogs/states"
);

#[given(expr = "the scenario state {string}")]
fn given_state(world: &mut StateCatalogWorld, state: String) {
    world.state = state;
}

#[when(expr = "its phrase is read for the locale {string}")]
fn when_read(world: &mut StateCatalogWorld, locale: String) {
    world.phrase = Some(phrase(&world.state, &locale));
}

#[when("the state catalog check runs over the shipped catalogs")]
fn when_checked(world: &mut StateCatalogWorld) {
    world.check = Some(check_state_catalogs(Path::new(CATALOGS)));
}

#[then(expr = "the phrase is {string}")]
fn then_phrase(world: &mut StateCatalogWorld, expected: String) {
    assert_eq!(
        world.phrase.expect("no phrase was read"),
        Some(expected.as_str())
    );
}

#[then("there is no phrase")]
fn then_none(world: &mut StateCatalogWorld) {
    assert_eq!(world.phrase.expect("no phrase was read"), None);
}

#[then("the state catalog check passes")]
fn then_check_passes(world: &mut StateCatalogWorld) {
    let outcome = world.check.as_ref().expect("the check did not run");
    assert!(outcome.is_ok(), "the check refused: {outcome:?}");
}

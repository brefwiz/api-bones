// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/translatable_fields.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the mark
//! is read off the compiled descriptor.

use std::fmt::Write as _;

use cucumber::{given, then, when};

use super::field_marks::{message_contract, read_marks};
use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::TranslatableFieldsWorld;

const OPTION: &str = "bones.v1.translatable";

fn declare(world: &mut TranslatableFieldsWorld, name: &str, mark: &str) {
    let number = world.fields.lines().count() + 1;
    writeln!(world.fields, "  string {name} = {number}{mark};").expect("write to a string");
}

#[given(expr = "a string field {string} marked as translatable")]
fn given_marked(world: &mut TranslatableFieldsWorld, name: String) {
    declare(world, &name, &format!(" [({OPTION}) = true]"));
}

#[given(expr = "a string field {string} with no translation mark")]
fn given_unmarked(world: &mut TranslatableFieldsWorld, name: String) {
    declare(world, &name, "");
}

#[when("the translation mark is read back from the compiled contract")]
fn when_read(world: &mut TranslatableFieldsWorld) {
    let mut compiler = compiler(message_contract(&world.fields), api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    world.translatable = Some(read_marks(&compiler.descriptor_pool(), OPTION));
}

#[then(expr = "the field {string} is translatable")]
fn then_translatable(world: &mut TranslatableFieldsWorld, name: String) {
    assert_eq!(
        world
            .translatable
            .as_ref()
            .and_then(|fields| fields.get(&name)),
        Some(&true),
        "field {name}"
    );
}

#[then(expr = "the field {string} is not translatable")]
fn then_not_translatable(world: &mut TranslatableFieldsWorld, name: String) {
    assert_eq!(
        world
            .translatable
            .as_ref()
            .and_then(|fields| fields.get(&name)),
        Some(&false),
        "field {name}"
    );
}

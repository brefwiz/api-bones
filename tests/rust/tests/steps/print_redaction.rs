// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/print_redaction.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the mark
//! is read off the compiled descriptor.

use std::fmt::Write as _;

use cucumber::{given, then, when};

use super::field_marks::{message_contract, read_marks};
use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::PrintRedactionWorld;

const OPTION: &str = "bones.v1.omit_from_print";

fn declare(world: &mut PrintRedactionWorld, name: &str, mark: &str) {
    let number = world.fields.lines().count() + 1;
    writeln!(
        world.fields,
        "  string {name} = {number} [debug_redact = true{mark}];"
    )
    .expect("write to a string");
}

#[given(expr = "a redacted field {string} marked to be left out of print")]
fn given_marked(world: &mut PrintRedactionWorld, name: String) {
    declare(world, &name, &format!(", ({OPTION}) = true"));
}

#[given(expr = "a redacted field {string} with no omission mark")]
fn given_unmarked(world: &mut PrintRedactionWorld, name: String) {
    declare(world, &name, "");
}

#[when("the field is read back from the compiled contract")]
fn when_read(world: &mut PrintRedactionWorld) {
    let mut compiler = compiler(message_contract(&world.fields), api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    world.omitted = Some(read_marks(&compiler.descriptor_pool(), OPTION));
}

#[then(expr = "the field {string} is left out of print")]
fn then_omitted(world: &mut PrintRedactionWorld, name: String) {
    assert_eq!(
        world.omitted.as_ref().and_then(|fields| fields.get(&name)),
        Some(&true),
        "field {name}"
    );
}

#[then(expr = "the field {string} is not left out of print")]
fn then_not_omitted(world: &mut PrintRedactionWorld, name: String) {
    assert_eq!(
        world.omitted.as_ref().and_then(|fields| fields.get(&name)),
        Some(&false),
        "field {name}"
    );
}

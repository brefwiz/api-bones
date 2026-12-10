// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/print_redaction.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the mark
//! is read off the compiled descriptor.

use std::fmt::Write as _;

use cucumber::{given, then, when};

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
    let contract = format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         message Answer {{\n{}}}\n",
        world.fields
    );
    let mut compiler = compiler(contract, api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let pool = compiler.descriptor_pool();
    let option = pool
        .get_extension_by_name(OPTION)
        .expect("omit_from_print extension");
    let answer = pool
        .get_message_by_name("contract.v1.Answer")
        .expect("answer");
    world.omitted = Some(
        answer
            .fields()
            .map(|field| {
                let options = field.options();
                let omitted = options.has_extension(&option)
                    && options.get_extension(&option).as_bool() == Some(true);
                (field.name().to_owned(), omitted)
            })
            .collect(),
    );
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

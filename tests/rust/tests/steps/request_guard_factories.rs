// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/request_guard_factories.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the
//! marker is read off the compiled descriptor.

use std::fmt::Write as _;

use cucumber::{given, then, when};

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::RequestGuardFactoriesWorld;

const OPTION: &str = "bones.v1.guard_factory";

fn declare(world: &mut RequestGuardFactoriesWorld, name: &str, kind: &str, marker: &str) {
    let number = world.cases.lines().count() + 1;
    writeln!(world.cases, "    {kind} {name} = {number}{marker};").expect("write to a string");
}

#[given(expr = "a requirement case {string} of type {string} naming the factory {string}")]
fn given_marked(
    world: &mut RequestGuardFactoriesWorld,
    name: String,
    kind: String,
    factory: String,
) {
    let marker = format!(" [({OPTION}) = \"{factory}\"]");
    declare(world, &name, &kind, &marker);
}

#[given(expr = "a requirement case {string} of type {string} naming no factory")]
fn given_unmarked(world: &mut RequestGuardFactoriesWorld, name: String, kind: String) {
    declare(world, &name, &kind, "");
}

#[when("the requirement is read back from the compiled contract")]
fn when_read(world: &mut RequestGuardFactoriesWorld) {
    let contract = format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         message Requirement {{\n  oneof kind {{\n{}  }}\n}}\n",
        world.cases
    );
    let mut compiler = compiler(contract, api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let pool = compiler.descriptor_pool();
    let option = pool
        .get_extension_by_name(OPTION)
        .expect("guard_factory extension");
    let requirement = pool
        .get_message_by_name("contract.v1.Requirement")
        .expect("requirement");
    world.factories = Some(
        requirement
            .fields()
            .map(|field| {
                let options = field.options();
                let factory = options
                    .has_extension(&option)
                    .then(|| options.get_extension(&option).as_str().map(str::to_owned))
                    .flatten();
                (field.name().to_owned(), factory)
            })
            .collect(),
    );
}

#[then(expr = "the case {string} names the factory {string}")]
fn then_names(world: &mut RequestGuardFactoriesWorld, name: String, factory: String) {
    assert_eq!(
        world.factories.as_ref().and_then(|cases| cases.get(&name)),
        Some(&Some(factory)),
        "case {name}"
    );
}

#[then(expr = "the case {string} names no factory")]
fn then_names_none(world: &mut RequestGuardFactoriesWorld, name: String) {
    assert_eq!(
        world.factories.as_ref().and_then(|cases| cases.get(&name)),
        Some(&None),
        "case {name}"
    );
}

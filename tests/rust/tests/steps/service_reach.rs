// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/service_reach.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the reach
//! is read off the compiled service descriptor.

use cucumber::{given, then, when};

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::ServiceReachWorld;

const OPTION: &str = "bones.v1.reach";

#[given(expr = "a service declaring the reach {string}")]
fn given_declared(world: &mut ServiceReachWorld, reach: String) {
    world.options = format!("option ({OPTION}) = {reach};");
}

#[given("a service with no reach declaration")]
fn given_undeclared(world: &mut ServiceReachWorld) {
    world.options = String::new();
}

#[when("the reach is read back from the compiled contract")]
fn when_read(world: &mut ServiceReachWorld) {
    let source = format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         service Svc {{ {} }}\n",
        world.options
    );
    let mut compiler = compiler(source, api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let pool = compiler.descriptor_pool();
    let extension = pool.get_extension_by_name(OPTION).expect("reach extension");
    let options = pool
        .get_service_by_name("contract.v1.Svc")
        .expect("service")
        .options();
    let number = options
        .get_extension(&extension)
        .as_enum_number()
        .expect("reach is an enum");
    let reaches = pool.get_enum_by_name("bones.v1.Reach").expect("Reach");
    world.reach = Some(
        reaches
            .get_value(number)
            .expect("a declared value")
            .name()
            .to_owned(),
    );
}

#[then(expr = "the service reach is {string}")]
fn then_reach(world: &mut ServiceReachWorld, expected: String) {
    assert_eq!(world.reach.as_deref(), Some(expected.as_str()));
}

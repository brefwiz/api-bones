// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/admitted_scopes.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the rule
//! is read off the compiled method descriptor.

use cucumber::{given, then, when};
use prost_reflect::Value;

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::AdmittedScopesWorld;

const OPTION: &str = "bones.v1.authz";

fn declare(world: &mut AdmittedScopesWorld, requires: &str, admits: &str) {
    world.source = format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         message Ask {{}}\nmessage Answer {{}}\n\
         service Bookings {{\n  rpc Read(Ask) returns (Answer) {{\n    \
         option ({OPTION}) = {{ kind: AUTHZ_KIND_AUTHENTICATED requires: \"{requires}\"{admits} }};\n  \
         }}\n}}\n"
    );
}

#[given(expr = "a method requiring the scope {string} and admitting the scope {string}")]
fn given_admitting(world: &mut AdmittedScopesWorld, requires: String, admitted: String) {
    declare(world, &requires, &format!(" admits: \"{admitted}\""));
}

#[given(expr = "a method requiring the scope {string} and admitting no scope")]
fn given_admitting_nothing(world: &mut AdmittedScopesWorld, requires: String) {
    declare(world, &requires, "");
}

fn scopes(rule: &prost_reflect::DynamicMessage, field: &str) -> Vec<String> {
    rule.get_field_by_name(field)
        .unwrap_or_else(|| panic!("AuthzRule has no field {field}"))
        .as_list()
        .unwrap_or_else(|| panic!("AuthzRule.{field} is not a list"))
        .iter()
        .map(|scope| scope.as_str().expect("a string scope").to_owned())
        .collect()
}

#[when("the authorization rule is read back from the compiled contract")]
fn when_read(world: &mut AdmittedScopesWorld) {
    let mut compiler = compiler(world.source.clone(), api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let pool = compiler.descriptor_pool();
    let extension = pool
        .get_extension_by_name(OPTION)
        .unwrap_or_else(|| panic!("no extension {OPTION}"));
    let method = pool
        .get_service_by_name("contract.v1.Bookings")
        .and_then(|service| service.methods().next())
        .expect("the declared method");
    let options = method.options();
    let value = options.get_extension(&extension);
    let Value::Message(rule) = value.as_ref() else {
        panic!("{OPTION} is not a message");
    };
    world.requires = scopes(rule, "requires");
    world.admits = scopes(rule, "admits");
}

#[then(expr = "the rule requires exactly {string}")]
fn then_requires(world: &mut AdmittedScopesWorld, scope: String) {
    assert_eq!(world.requires, [scope]);
}

#[then(expr = "the rule admits exactly {string}")]
fn then_admits(world: &mut AdmittedScopesWorld, scope: String) {
    assert_eq!(world.admits, [scope]);
}

#[then("the rule admits no scope")]
fn then_admits_nothing(world: &mut AdmittedScopesWorld) {
    assert_eq!(world.admits, Vec::<String>::new());
}

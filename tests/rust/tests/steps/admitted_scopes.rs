// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/admitted_scopes.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the rule
//! is read off the compiled method descriptor.

use cucumber::{given, then, when};

use super::authz_rule::{OPTION, compiled_rule, strings};
use crate::world::AdmittedScopesWorld;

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

#[when("the authorization rule is read back from the compiled contract")]
fn when_read(world: &mut AdmittedScopesWorld) {
    let rule = compiled_rule(world.source.clone(), api_bones_protos::files());
    world.requires = strings(&rule, "requires");
    world.admits = strings(&rule, "admits");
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

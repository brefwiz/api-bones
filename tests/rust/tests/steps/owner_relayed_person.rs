// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/owner_relayed_person.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the rule
//! is read off the compiled method descriptor.

use cucumber::{given, then, when};

use super::authz_rule::{OPTION, compiled_rule, field, strings};
use crate::world::OwnerRelayedPersonWorld;

fn declare(world: &mut OwnerRelayedPersonWorld, scope: &str, permission: &str, relayed: &str) {
    world.source = format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         message Ask {{ string kind = 1 [(bones.v1.permission_key) = true]; }}\n\
         message Answer {{}}\n\
         service Bookings {{\n  rpc Read(Ask) returns (Answer) {{\n    \
         option ({OPTION}) = {{ kind: AUTHZ_KIND_AUTHENTICATED requires: \"{scope}\" \
         consumer_permission: \"{permission}\"{relayed} }};\n  }}\n}}\n"
    );
}

#[given(
    expr = "a method requiring the scope {string} and the consumer permission {string}, admitting the owner's relayed person"
)]
fn given_admitting(world: &mut OwnerRelayedPersonWorld, scope: String, permission: String) {
    declare(world, &scope, &permission, " owner_relayed_person: true");
}

#[given(
    expr = "a method requiring the scope {string} and the consumer permission {string}, declaring nothing about relayed persons"
)]
fn given_undeclared(world: &mut OwnerRelayedPersonWorld, scope: String, permission: String) {
    declare(world, &scope, &permission, "");
}

#[when("the relay admission is read back from the compiled contract")]
fn when_read(world: &mut OwnerRelayedPersonWorld) {
    let rule = compiled_rule(world.source.clone(), api_bones_protos::files());
    world.requires = strings(&rule, "requires");
    world.consumer_permission = field(&rule, "consumer_permission")
        .as_str()
        .map(str::to_owned);
    world.owner_relayed_person = field(&rule, "owner_relayed_person").as_bool();
}

#[then(expr = "the rule requires the scope {string} and the consumer permission {string}")]
fn then_requires(world: &mut OwnerRelayedPersonWorld, scope: String, permission: String) {
    assert_eq!(world.requires, [scope]);
    assert_eq!(world.consumer_permission, Some(permission));
}

#[then("the rule admits a person relayed by the permission's owner")]
fn then_admits(world: &mut OwnerRelayedPersonWorld) {
    assert_eq!(world.owner_relayed_person, Some(true));
}

#[then("the rule admits no relayed person")]
fn then_admits_none(world: &mut OwnerRelayedPersonWorld) {
    assert_eq!(world.owner_relayed_person, Some(false));
}

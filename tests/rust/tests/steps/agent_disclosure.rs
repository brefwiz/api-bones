// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/agent_disclosure.feature`.
//!
//! Each contract is compiled against the shipped `bones/v1` files and the
//! declaration is read off the compiled descriptor.

use api_bones_protos::agent_disclosure::{
    FieldDisclosure, declares_additive, field_disclosure, permission_disclosure,
};
use cucumber::{given, then, when};

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::AgentDisclosureWorld;

fn contract(field_options: &str, service_options: &str, method_options: &str) -> String {
    format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         message Ask {{}}\nmessage Answer {{\n  string phone = 1{field_options};\n}}\n\
         service Guests {{\n{service_options}  rpc Call(Ask) returns (Answer) {{\n{method_options}  }}\n}}\n"
    )
}

#[given(expr = "a field declaring the agent disclosure {string}")]
fn given_field(world: &mut AgentDisclosureWorld, value: String) {
    let option = format!(" [(bones.v1.agent_disclosure) = {value}]");
    world.source = contract(&option, "", "");
}

#[given("a field with no agent disclosure")]
fn given_plain_field(world: &mut AgentDisclosureWorld) {
    world.source = contract("", "", "");
}

#[given(expr = "a permission labelled for agents with {string} and {string}")]
fn given_disclosure_label(world: &mut AgentDisclosureWorld, text: String, note: String) {
    let option = format!(
        "  option (bones.v1.permission_labels) = {{ scope: \"guest-contact:read\" \
         label: {{ text: \"Guest contact details\" }} agent_disclosure: {{ \
         text: {{ text: \"{text}\" }} data_destination_note: {{ text: \"{note}\" }} }} }};\n"
    );
    world.source = contract("", &option, "");
}

#[given("a permission with no agent disclosure label")]
fn given_plain_label(world: &mut AgentDisclosureWorld) {
    let option = "  option (bones.v1.permission_labels) = { scope: \"guest-contact:read\" \
                  label: { text: \"Guest contact details\" } };\n";
    world.source = contract("", option, "");
}

#[given(expr = "an MCP tool declared as {string}")]
fn given_tool(world: &mut AgentDisclosureWorld, value: String) {
    let option = format!("    option (bones.v1.mcp) = {value};\n");
    world.source = contract("", "", &option);
}

#[when("the contract is compiled against the shipped vocabulary")]
fn when_compiled(world: &mut AgentDisclosureWorld) {
    let mut compiler = compiler(world.source.clone(), api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let pool = compiler.descriptor_pool();
    let phone = pool
        .get_message_by_name("contract.v1.Answer")
        .and_then(|answer| answer.get_field_by_name("phone"))
        .expect("the declared field");
    let service = pool
        .get_service_by_name("contract.v1.Guests")
        .expect("the declared service");
    let method = service.methods().next().expect("the declared method");
    world.field = Some(field_disclosure(&phone));
    world.permission = Some(permission_disclosure(&service, "guest-contact:read"));
    world.additive = Some(declares_additive(&method));
}

#[when("compiling the contract against the shipped vocabulary is attempted")]
fn when_compile_attempted(world: &mut AgentDisclosureWorld) {
    let mut compiler = compiler(world.source.clone(), api_bones_protos::files());
    world.refusal = compiler.open_file(CONTRACT).err().map(|error| {
        let mut chain = error.to_string();
        let mut cause = miette::Diagnostic::diagnostic_source(&error);
        while let Some(diagnostic) = cause {
            chain.push_str(": ");
            chain.push_str(&diagnostic.to_string());
            cause = diagnostic.diagnostic_source();
        }
        chain
    });
}

#[then(
    expr = "the contract is refused at compile because {string} and {string} are mutually exclusive"
)]
fn then_refused(world: &mut AgentDisclosureWorld, first: String, second: String) {
    let message = world.refusal.as_ref().expect("the contract compiled");
    assert!(
        message.contains("a value is already set for oneof 'disclosure'")
            && message.contains("(bones.v1.agent_disclosure)"),
        "refusal does not name the {first:?}/{second:?} conflict: {message}"
    );
}

#[then(expr = "the field's agent disclosure requires the scope {string}")]
fn then_requires(world: &mut AgentDisclosureWorld, scope: String) {
    assert_eq!(world.field, Some(Some(FieldDisclosure::Requires(scope))));
}

#[then("the field's agent disclosure is open")]
fn then_open(world: &mut AgentDisclosureWorld) {
    assert_eq!(world.field, Some(Some(FieldDisclosure::Open(true))));
}

#[then("the field's agent disclosure is not open")]
fn then_not_open(world: &mut AgentDisclosureWorld) {
    assert_eq!(world.field, Some(Some(FieldDisclosure::Open(false))));
}

#[then("the field's agent disclosure selects nothing")]
fn then_selects_nothing(world: &mut AgentDisclosureWorld) {
    assert_eq!(world.field, Some(Some(FieldDisclosure::Unset)));
}

#[then("the field carries no agent disclosure")]
fn then_no_disclosure(world: &mut AgentDisclosureWorld) {
    assert_eq!(world.field, Some(None));
}

#[then(expr = "the permission's disclosure text is {string}")]
fn then_text(world: &mut AgentDisclosureWorld, expected: String) {
    assert_eq!(
        world.permission.clone().flatten().map(|copy| copy.text),
        Some(expected)
    );
}

#[then(expr = "the permission's data destination note is {string}")]
fn then_note(world: &mut AgentDisclosureWorld, expected: String) {
    assert_eq!(
        world
            .permission
            .clone()
            .flatten()
            .map(|copy| copy.data_destination_note),
        Some(expected)
    );
}

#[then("the permission is not a disclosure permission")]
fn then_not_disclosure(world: &mut AgentDisclosureWorld) {
    assert_eq!(world.permission, Some(None));
}

#[then("the tool is additive")]
fn then_additive(world: &mut AgentDisclosureWorld) {
    assert_eq!(world.additive, Some(true));
}

#[then("the tool is not additive")]
fn then_not_additive(world: &mut AgentDisclosureWorld) {
    assert_eq!(world.additive, Some(false));
}

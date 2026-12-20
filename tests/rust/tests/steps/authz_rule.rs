// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The `bones.v1.authz` rule of a scenario-declared contract, compiled against
//! the shipped `bones/v1` files and read off the compiled method descriptor.

use prost_reflect::{DynamicMessage, Value};

use super::shipped_resolver::{CONTRACT, compiler};

/// The method option read back.
pub const OPTION: &str = "bones.v1.authz";

/// The rule of the method of `contract.v1.Bookings` that `contract` declares.
///
/// # Panics
/// When the contract does not compile or declares no such method.
pub fn compiled_rule(
    contract: String,
    shipped: impl Iterator<Item = (&'static str, &'static [u8])>,
) -> DynamicMessage {
    let mut compiler = compiler(contract, shipped);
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
    rule.clone()
}

/// What `rule` holds under `name`.
///
/// # Panics
/// When the rule has no such field.
pub fn field(rule: &DynamicMessage, name: &str) -> Value {
    rule.get_field_by_name(name)
        .unwrap_or_else(|| panic!("AuthzRule has no field {name}"))
        .into_owned()
}

/// The strings `rule` lists under `name`.
///
/// # Panics
/// When the field is absent or is not a list of strings.
pub fn strings(rule: &DynamicMessage, name: &str) -> Vec<String> {
    field(rule, name)
        .as_list()
        .unwrap_or_else(|| panic!("AuthzRule.{name} is not a list"))
        .iter()
        .map(|item| item.as_str().expect("a string item").to_owned())
        .collect()
}

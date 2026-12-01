// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/shared_value_types.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the
//! shared message a field is typed with is read back by reflection.

use cucumber::{given, then, when};
use prost_reflect::{DescriptorPool, FieldDescriptor, Kind, MessageDescriptor};

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::SharedValueTypesWorld;

#[given(expr = "a contract field {string} typed {string} from {string}")]
fn given_field(world: &mut SharedValueTypesWorld, field: String, ty: String, import: String) {
    world.source = format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"{import}\";\n\
         message Record {{\n  {ty} {field} = 1;\n}}\n"
    );
}

/// The pool `contract` compiles to against `shipped`.
fn compiled(
    contract: String,
    shipped: impl Iterator<Item = (&'static str, &'static [u8])>,
) -> DescriptorPool {
    let mut compiler = compiler(contract, shipped);
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    compiler.descriptor_pool()
}

#[when(expr = "the field {string} is read back from the compiled contract")]
fn when_read(world: &mut SharedValueTypesWorld, field: String) {
    let pool = compiled(world.source.clone(), api_bones_protos::files());
    let record = pool
        .get_message_by_name("contract.v1.Record")
        .expect("Record is declared");
    let declared = record
        .get_field_by_name(&field)
        .unwrap_or_else(|| panic!("{field} is not declared"));
    world.shape = match declared.kind() {
        Kind::Message(message) => Some(message),
        other => panic!("{field} is typed {other:?}, not a message"),
    };
}

/// The shared message the field was read back as.
fn shape(read_back: Option<&MessageDescriptor>) -> &MessageDescriptor {
    read_back.expect("a field was read back")
}

/// The part `name` of the shared message the field was read back as.
fn part(read_back: Option<&MessageDescriptor>, name: &str) -> FieldDescriptor {
    let shape = shape(read_back);
    shape
        .get_field_by_name(name)
        .unwrap_or_else(|| panic!("{} carries no field {name}", shape.full_name()))
}

#[then(expr = "its type carries exactly {int} fields")]
fn then_count(world: &mut SharedValueTypesWorld, count: usize) {
    let read_back = world.shape.clone();
    let names: Vec<String> = shape(read_back.as_ref())
        .fields()
        .map(|f| f.name().to_owned())
        .collect();
    assert_eq!(names.len(), count, "fields: {names:?}");
}

#[then(expr = "its field {string} is an optional string")]
fn then_optional_string(world: &mut SharedValueTypesWorld, name: String) {
    let read_back = world.shape.clone();
    let field = part(read_back.as_ref(), &name);
    assert_eq!(field.kind(), Kind::String, "{name} is not a string");
    assert!(field.supports_presence(), "{name} is not optional");
    assert!(!field.is_list(), "{name} is repeated");
}

#[then(expr = "its field {string} is a string")]
fn then_string(world: &mut SharedValueTypesWorld, name: String) {
    let read_back = world.shape.clone();
    let field = part(read_back.as_ref(), &name);
    assert_eq!(field.kind(), Kind::String, "{name} is not a string");
    assert!(!field.is_list(), "{name} is repeated");
    assert!(!field.supports_presence(), "{name} is optional");
}

#[then(expr = "its field {string} is a bool")]
fn then_bool(world: &mut SharedValueTypesWorld, name: String) {
    let read_back = world.shape.clone();
    let field = part(read_back.as_ref(), &name);
    assert_eq!(field.kind(), Kind::Bool, "{name} is not a bool");
    assert!(!field.is_list(), "{name} is repeated");
    assert!(!field.supports_presence(), "{name} is optional");
}

fn is_timestamp(field: &FieldDescriptor) -> bool {
    matches!(field.kind(), Kind::Message(m) if m.full_name() == "google.protobuf.Timestamp")
}

#[then(expr = "its field {string} is a timestamp")]
fn then_timestamp(world: &mut SharedValueTypesWorld, name: String) {
    let read_back = world.shape.clone();
    let field = part(read_back.as_ref(), &name);
    assert!(is_timestamp(&field), "{name} is not a timestamp");
    assert!(!field.is_list(), "{name} is repeated");
}

#[then(expr = "its field {string} is a repeated timestamp")]
fn then_repeated_timestamp(world: &mut SharedValueTypesWorld, name: String) {
    let read_back = world.shape.clone();
    let field = part(read_back.as_ref(), &name);
    assert!(is_timestamp(&field), "{name} is not a timestamp");
    assert!(field.is_list(), "{name} is not repeated");
}

#[then(expr = "its field {string} is an int32")]
fn then_int32(world: &mut SharedValueTypesWorld, name: String) {
    let read_back = world.shape.clone();
    let field = part(read_back.as_ref(), &name);
    assert_eq!(field.kind(), Kind::Int32, "{name} is not an int32");
    assert!(!field.is_list(), "{name} is repeated");
    assert!(!field.supports_presence(), "{name} is optional");
}

#[then(expr = "its field {string} is the enum {string} with values {string}")]
fn then_enum(world: &mut SharedValueTypesWorld, name: String, full_name: String, values: String) {
    let read_back = world.shape.clone();
    let field = part(read_back.as_ref(), &name);
    let Kind::Enum(e) = field.kind() else {
        panic!("{name} is not an enum");
    };
    assert!(!field.is_list(), "{name} is repeated");
    assert_eq!(e.full_name(), full_name, "{name} is typed another enum");
    let actual: Vec<String> = e.values().map(|v| v.name().to_owned()).collect();
    let expected: Vec<String> = values.split(',').map(str::to_owned).collect();
    assert_eq!(actual, expected, "values of {full_name}");
    assert_eq!(
        e.values().next().map(|v| v.number()),
        Some(0),
        "no zero value: {actual:?}"
    );
}

#[then(expr = "reading its field {string} is refused")]
fn then_no_field(world: &mut SharedValueTypesWorld, name: String) {
    let read_back = world.shape.clone();
    let shape = shape(read_back.as_ref());
    assert!(
        shape.get_field_by_name(&name).is_none(),
        "{} carries a field {name}",
        shape.full_name()
    );
}

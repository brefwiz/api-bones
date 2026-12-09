// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The fields declared `debug_redact` in the messages a wrapper answers, as
//! the table `client.ts` hands the runtime's `sealRedacted`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use prost_reflect::{FieldDescriptor, Kind, MessageDescriptor};

use crate::wrapper_common::{declared_oneof, proto_camel};

/// `google.protobuf.FieldOptions.debug_redact`.
const DEBUG_REDACT_NUMBER: u32 = 16;

/// A descriptor set that carries an older `FieldOptions` keeps the option as an
/// unknown field, whose presence is then taken as redacted.
fn debug_redacted(field: &FieldDescriptor) -> bool {
    let options = field.options();
    let declared = options
        .get_field_by_name("debug_redact")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let unknown = options
        .unknown_fields()
        .any(|unknown| unknown.number() == DEBUG_REDACT_NUMBER);
    declared || unknown
}

/// `bones.v1.omit_from_print`.
const OMIT_FROM_PRINT_NUMBER: u32 = 5_102_387;

/// Whether print leaves `field` out instead of showing a placeholder. As with
/// [`debug_redacted`], the option kept as an unknown field counts by presence.
fn omitted_from_print(field: &FieldDescriptor) -> bool {
    let options = field.options();
    let declared = options.extensions().any(|(extension, value)| {
        extension.number() == OMIT_FROM_PRINT_NUMBER && value.as_bool() == Some(true)
    });
    let unknown = options
        .unknown_fields()
        .any(|unknown| unknown.number() == OMIT_FROM_PRINT_NUMBER);
    declared || unknown
}

/// The message `field` nests: its own type, or a map's value type.
fn nested(field: &FieldDescriptor) -> Option<MessageDescriptor> {
    let Kind::Message(message) = field.kind() else {
        return None;
    };
    if !field.is_map() {
        return Some(message);
    }
    match message.map_entry_value_field().kind() {
        Kind::Message(value) => Some(value),
        _ => None,
    }
}

/// `root` and every message its fields reach, by full name. The well-known
/// messages are not walked.
fn reached(root: &MessageDescriptor) -> BTreeMap<String, MessageDescriptor> {
    let mut seen = BTreeMap::new();
    let mut next = vec![root.clone()];
    while let Some(message) = next.pop() {
        if message.parent_file().name().starts_with("google/protobuf/")
            || seen.contains_key(message.full_name())
        {
            continue;
        }
        next.extend(message.fields().filter_map(|field| nested(&field)));
        seen.insert(message.full_name().to_owned(), message);
    }
    seen
}

/// Whether `message` holds a redacted field, however deep.
pub(crate) fn holds_redacted(message: &MessageDescriptor) -> bool {
    reached(message)
        .values()
        .any(|inner| inner.fields().any(|field| debug_redacted(&field)))
}

/// The property protobuf-es gives a field or oneof named `name`.
fn property(name: &str) -> String {
    let camel = proto_camel(name);
    if ["constructor", "toString", "toJSON", "valueOf"].contains(&camel.as_str()) {
        format!("{camel}$")
    } else {
        camel
    }
}

fn member(field: &FieldDescriptor) -> String {
    let mut out = format!("{{ name: \"{}\"", property(field.name()));
    if let Some(oneof) = declared_oneof(field) {
        let _ = write!(out, ", oneof: \"{}\"", property(oneof.name()));
    }
    if field.is_map() {
        out.push_str(", shape: \"map\"");
    } else if field.is_list() {
        out.push_str(", shape: \"list\"");
    }
    if debug_redacted(field) && omitted_from_print(field) {
        out.push_str(", omit: true");
    }
    out.push_str(" }");
    out
}

/// The `REDACTIONS` constant for the answered messages `roots`, or `None` when
/// none of them holds a redacted field.
pub(crate) fn table<'a>(roots: impl Iterator<Item = &'a MessageDescriptor>) -> Option<String> {
    let holding: BTreeMap<String, MessageDescriptor> = roots
        .flat_map(reached)
        .filter(|(_, message)| holds_redacted(message))
        .collect();
    if holding.is_empty() {
        return None;
    }
    let mut out = String::from(
        "/** The fields declared `debug_redact` in the messages the exports answer. */\nconst REDACTIONS: Redactions = {\n",
    );
    for (name, message) in &holding {
        let redacted: Vec<String> = message
            .fields()
            .filter(debug_redacted)
            .map(|field| member(&field))
            .collect();
        let inner: Vec<String> = message
            .fields()
            .filter(|field| nested(field).is_some_and(|m| holding.contains_key(m.full_name())))
            .map(|field| member(&field))
            .collect();
        let mut parts = Vec::new();
        if !redacted.is_empty() {
            parts.push(format!("redacted: [{}]", redacted.join(", ")));
        }
        if !inner.is_empty() {
            parts.push(format!("nested: [{}]", inner.join(", ")));
        }
        let _ = writeln!(out, "  \"{name}\": {{ {} }},", parts.join(", "));
    }
    out.push_str("};\n\n");
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrapper_common::Contract;
    use prost_reflect::DescriptorPool;

    const PROTO: &str = r#"syntax = "proto3";
package t.v1;
import "bones/v1/annotations.proto";
message Leaf { bytes digest = 1 [debug_redact = true]; string shown = 2; }
message Claim {
  string run_token = 1 [debug_redact = true];
  string automation_id = 2;
  Leaf basis = 3;
  repeated Leaf history = 4;
  map<string, Leaf> by_name = 5;
  repeated string keys = 6 [debug_redact = true];
  oneof proof { string secret_proof = 7 [debug_redact = true]; string public_proof = 8; }
  Claim previous = 9;
  Plain plain = 10;
}
message Plain { string value = 1; }
message Hidden {
  string token = 1 [debug_redact = true, (bones.v1.omit_from_print) = true];
  string masked = 2 [debug_redact = true, (bones.v1.omit_from_print) = false];
  string clear = 3 [(bones.v1.omit_from_print) = true];
}
"#;

    fn pool() -> DescriptorPool {
        let dir = std::env::temp_dir().join(format!(
            "api-bones-sdk-gen-redaction-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("a directory");
        std::fs::write(dir.join("redaction.proto"), PROTO).expect("a proto");
        for (path, bytes) in api_bones_protos::files() {
            let to = dir.join(path);
            std::fs::create_dir_all(to.parent().expect("a parent")).expect("a directory");
            std::fs::write(to, bytes).expect("a platform proto");
        }
        let mut compiler = protox::Compiler::new([&dir]).expect("include paths");
        compiler.include_imports(true);
        compiler.open_files(["redaction.proto"]).expect("compiles");
        let bytes = compiler.encode_file_descriptor_set();
        Contract::decode(&bytes).expect("a set").pool().clone()
    }

    #[test]
    fn redacted_fields_land_in_the_table_and_others_do_not() {
        let pool = pool();
        let claim = pool.get_message_by_name("t.v1.Claim").expect("Claim");
        let table = table(std::iter::once(&claim)).expect("a table");
        assert!(
            table.contains("\"t.v1.Leaf\": { redacted: [{ name: \"digest\" }] },"),
            "{table}"
        );
        assert!(
            table.contains(
                "redacted: [{ name: \"runToken\" }, { name: \"keys\", shape: \"list\" }, { name: \"secretProof\", oneof: \"proof\" }]"
            ),
            "{table}"
        );
        assert!(
            table.contains(
                "nested: [{ name: \"basis\" }, { name: \"history\", shape: \"list\" }, { name: \"byName\", shape: \"map\" }, { name: \"previous\" }]"
            ),
            "{table}"
        );
        for absent in [
            "automationId",
            "shown",
            "publicProof",
            "t.v1.Plain",
            "\"plain\"",
        ] {
            assert!(!table.contains(absent), "{absent}: {table}");
        }
    }

    #[test]
    fn a_redacted_field_marked_to_be_omitted_says_so() {
        let pool = pool();
        let hidden = pool.get_message_by_name("t.v1.Hidden").expect("Hidden");
        let table = table(std::iter::once(&hidden)).expect("a table");
        assert!(
            table.contains(
                "\"t.v1.Hidden\": { redacted: [{ name: \"token\", omit: true }, { name: \"masked\" }] },"
            ),
            "{table}"
        );
        assert!(!table.contains("clear"), "{table}");
    }

    #[test]
    fn a_message_without_a_redacted_field_has_no_table() {
        let pool = pool();
        let plain = pool.get_message_by_name("t.v1.Plain").expect("Plain");
        assert!(!holds_redacted(&plain));
        assert!(table(std::iter::once(&plain)).is_none());
    }
}

// SPDX-License-Identifier: MIT
//! Readers for what a contract declares to agents and MCP clients.
//!
//! [`field_disclosure`] reads the field option `bones.v1.agent_disclosure`,
//! [`permission_disclosure`] the administrator copy of a disclosure
//! permission, and [`declares_additive`] the `additive` hint of
//! `bones.v1.mcp`. Each reads a compiled descriptor and judges nothing.

use prost_reflect::{DynamicMessage, FieldDescriptor, MethodDescriptor, ServiceDescriptor, Value};

const AGENT_DISCLOSURE: &str = "bones.v1.agent_disclosure";
const PERMISSION_LABELS: &str = "bones.v1.permission_labels";
const MCP: &str = "bones.v1.mcp";

/// What a field's `bones.v1.agent_disclosure` option says, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldDisclosure {
    /// The option is present and selects neither release (`{}`).
    Unset,
    /// `requires: "<scope>"`, the scope verbatim, possibly empty.
    Requires(String),
    /// `open: <bool>`; only `true` releases the field.
    Open(bool),
}

/// The administrator copy of a disclosure permission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDisclosure {
    /// The data the permission releases.
    pub text: String,
    /// Where that data goes once it is released.
    pub data_destination_note: String,
}

fn set_field(message: &DynamicMessage, name: &str) -> Option<Value> {
    if !message.has_field_by_name(name) {
        return None;
    }
    message
        .get_field_by_name(name)
        .map(std::borrow::Cow::into_owned)
}

fn label_text(marker: &DynamicMessage, name: &str) -> String {
    set_field(marker, name)
        .as_ref()
        .and_then(Value::as_message)
        .and_then(|label| set_field(label, "text"))
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The `bones.v1.agent_disclosure` declaration of `field`, or `None` when the
/// field carries no such option or its pool does not know the option.
#[must_use]
pub fn field_disclosure(field: &FieldDescriptor) -> Option<FieldDisclosure> {
    let extension = field
        .parent_pool()
        .get_extension_by_name(AGENT_DISCLOSURE)?;
    let options = field.options();
    if !options.has_extension(&extension) {
        return None;
    }
    let value = options.get_extension(&extension);
    let declared = value.as_message()?;
    if let Some(scope) = set_field(declared, "requires") {
        return Some(FieldDisclosure::Requires(scope.as_str()?.to_owned()));
    }
    if let Some(open) = set_field(declared, "open") {
        return Some(FieldDisclosure::Open(open.as_bool()?));
    }
    Some(FieldDisclosure::Unset)
}

/// The disclosure copy `service` declares on its label for `scope`, or `None`
/// when `scope` has no label or its label is not a disclosure permission.
#[must_use]
pub fn permission_disclosure(
    service: &ServiceDescriptor,
    scope: &str,
) -> Option<PermissionDisclosure> {
    let extension = service
        .parent_pool()
        .get_extension_by_name(PERMISSION_LABELS)?;
    let options = service.options();
    let labels = options.get_extension(&extension);
    let label = labels
        .as_list()?
        .iter()
        .filter_map(Value::as_message)
        .find(|label| set_field(label, "scope").as_ref().and_then(Value::as_str) == Some(scope))?;
    let marker = set_field(label, "agent_disclosure")?;
    let marker = marker.as_message()?;
    Some(PermissionDisclosure {
        text: label_text(marker, "text"),
        data_destination_note: label_text(marker, "data_destination_note"),
    })
}

/// Whether `method` declares `bones.v1.mcp` with `additive: true`.
#[must_use]
pub fn declares_additive(method: &MethodDescriptor) -> bool {
    let Some(extension) = method.parent_pool().get_extension_by_name(MCP) else {
        return false;
    };
    let options = method.options();
    let projection = options.get_extension(&extension);
    projection
        .as_message()
        .and_then(|projection| set_field(projection, "additive"))
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost_reflect::DescriptorPool;
    use protox::{
        Compiler, Error,
        file::{File, FileResolver, GoogleFileResolver},
    };

    const CONTRACT: &str = "contract.proto";

    struct Resolver(String);

    impl FileResolver for Resolver {
        fn open_file(&self, name: &str) -> Result<File, Error> {
            if name == CONTRACT {
                return File::from_source(name, &self.0);
            }
            if let Some((_, bytes)) = crate::files().find(|(path, _)| *path == name) {
                return File::from_source(name, std::str::from_utf8(bytes).expect("utf8"));
            }
            GoogleFileResolver::new().open_file(name)
        }
    }

    fn compile(source: String) -> DescriptorPool {
        let mut compiler = Compiler::with_file_resolver(Resolver(source));
        compiler.open_file(CONTRACT).expect("the contract compiles");
        compiler.descriptor_pool()
    }

    fn pool(field: &str, service: &str, method: &str) -> DescriptorPool {
        compile(format!(
            "syntax = \"proto3\";\npackage c.v1;\nimport \"bones/v1/annotations.proto\";\n\
             message M {{ string f = 1{field}; }}\n\
             service S {{ {service} rpc C(M) returns (M) {{ {method} }} }}\n"
        ))
    }

    fn bare() -> DescriptorPool {
        compile(
            "syntax = \"proto3\";\npackage c.v1;\nmessage M { string f = 1; }\n\
             service S { rpc C(M) returns (M); }\n"
                .to_owned(),
        )
    }

    fn field_of(pool: &DescriptorPool) -> Option<FieldDisclosure> {
        let message = pool.get_message_by_name("c.v1.M").expect("message");
        field_disclosure(&message.get_field_by_name("f").expect("field"))
    }

    fn service_of(pool: &DescriptorPool) -> ServiceDescriptor {
        pool.get_service_by_name("c.v1.S").expect("service")
    }

    fn additive_of(pool: &DescriptorPool) -> bool {
        declares_additive(&service_of(pool).methods().next().expect("method"))
    }

    #[test]
    fn a_field_declaration_is_read_as_written() {
        let cases = [
            (
                "{ requires: 'a:read' }",
                FieldDisclosure::Requires("a:read".into()),
            ),
            ("{ requires: '' }", FieldDisclosure::Requires(String::new())),
            ("{ open: true }", FieldDisclosure::Open(true)),
            ("{ open: false }", FieldDisclosure::Open(false)),
            ("{}", FieldDisclosure::Unset),
        ];
        for (value, expected) in cases {
            let option = format!(" [(bones.v1.agent_disclosure) = {value}]");
            assert_eq!(field_of(&pool(&option, "", "")), Some(expected), "{value}");
        }
    }

    #[test]
    fn an_undeclared_field_has_no_disclosure() {
        assert_eq!(field_of(&pool("", "", "")), None);
        assert_eq!(field_of(&bare()), None);
    }

    #[test]
    fn a_disclosure_label_is_read_for_its_own_scope_only() {
        let pool = pool(
            "",
            "option (bones.v1.permission_labels) = { scope: 'a:read' \
             label: { text: 'A' } agent_disclosure: { text: { text: 'what' } \
             data_destination_note: { text: 'where' } } }; \
             option (bones.v1.permission_labels) = { scope: 'b:read' \
             label: { text: 'B' } }; \
             option (bones.v1.permission_labels) = { scope: 'c:read' \
             label: { text: 'C' } agent_disclosure: {} };",
            "",
        );
        let service = service_of(&pool);
        assert_eq!(
            permission_disclosure(&service, "a:read"),
            Some(PermissionDisclosure {
                text: "what".into(),
                data_destination_note: "where".into(),
            })
        );
        assert_eq!(permission_disclosure(&service, "b:read"), None);
        assert_eq!(permission_disclosure(&service, "d:read"), None);
        assert_eq!(
            permission_disclosure(&service, "c:read"),
            Some(PermissionDisclosure {
                text: String::new(),
                data_destination_note: String::new(),
            })
        );
        assert_eq!(permission_disclosure(&service_of(&bare()), "a:read"), None);
    }

    #[test]
    fn additive_is_true_only_when_declared_true() {
        let declared =
            |value: &str| additive_of(&pool("", "", &format!("option (bones.v1.mcp) = {value};")));
        assert!(declared("{ additive: true }"));
        assert!(!declared("{ additive: false }"));
        assert!(!declared("{}"));
        assert!(!additive_of(&pool("", "", "")));
        assert!(!additive_of(&bare()));
    }
}

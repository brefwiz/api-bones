// SPDX-License-Identifier: MIT
//! The spelling of an export, of the features that gate it, and of the
//! TypeScript method and JSON keys derived from a Rust name.

use std::fmt;

use heck::{ToLowerCamelCase, ToSnakeCase};

/// A part of an export name that cannot be spelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameError {
    part: &'static str,
    value: String,
}

impl NameError {
    /// Which part of the name: `service`, `type` or `method`.
    #[must_use]
    pub fn part(&self) -> &'static str {
        self.part
    }
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the {} `{}` contains `__`, which separates the parts of an export name",
            self.part, self.value
        )
    }
}

impl std::error::Error for NameError {}

fn checked(part: &'static str, value: String) -> Result<String, NameError> {
    if value.contains("__") {
        Err(NameError { part, value })
    } else {
        Ok(value)
    }
}

/// The wasm export of one method: `<svc>__<Type>__<method>`.
///
/// `svc` is the SPEC `service` with `-` replaced by `_`; `method` is the Rust
/// function name.
///
/// # Errors
///
/// A [`NameError`] when a part contains `__`.
pub fn export_name(service: &str, ty: &str, method: &str) -> Result<String, NameError> {
    let service = checked("service", service.replace('-', "_"))?;
    let ty = checked("type", ty.to_owned())?;
    let method = checked("method", method.to_owned())?;
    Ok(format!("{service}__{ty}__{method}"))
}

/// The wasm class through which a host asks a credential object of type `ty`
/// for its answer. A method name cannot contain `__`, so no export takes it.
///
/// # Errors
///
/// As [`export_name`].
pub fn credential_class_name(service: &str, ty: &str) -> Result<String, NameError> {
    let probe = export_name(service, ty, "new")?;
    Ok(format!(
        "{}__api_bones_sdk_credential",
        probe.trim_end_matches("__new")
    ))
}

/// The three features that gate an export, in the order `sdk-all`,
/// `sdk-<surface>`, `sdk-m-<method>`.
#[must_use]
pub fn gate_features(surface: &str, method: &str) -> [String; 3] {
    [
        "sdk-all".to_owned(),
        format!("sdk-{surface}"),
        format!("sdk-m-{method}"),
    ]
}

/// The TypeScript method for a Rust method name: lower camel case.
#[must_use]
pub fn typescript_name(method: &str) -> String {
    method.to_lower_camel_case()
}

/// The Python method for a Rust method name: snake case, with a trailing
/// underscore when the name is a Python keyword.
#[must_use]
pub fn python_name(method: &str) -> String {
    const KEYWORDS: [&str; 35] = [
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
        "try", "while", "with", "yield",
    ];
    let name = method.to_snake_case();
    if KEYWORDS.contains(&name.as_str()) {
        format!("{name}_")
    } else {
        name
    }
}

/// The camel case a parameter name has as a protobuf field's JSON name and as
/// a TypeScript parameter: lower camel case.
#[must_use]
pub fn json_name(field: &str) -> String {
    field.to_lower_camel_case()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_joins_service_type_and_method() {
        assert_eq!(
            export_name("api-bones-test", "NumbersClient", "list").expect("ok"),
            "api_bones_test__NumbersClient__list"
        );
    }

    #[test]
    fn a_part_with_a_double_underscore_is_refused_and_named() {
        for (service, ty, method, part) in [
            ("a__b", "T", "m", "service"),
            ("a-_b", "T", "m", "service"),
            ("a", "T__x", "m", "type"),
            ("a", "T", "m__x", "method"),
        ] {
            let error = export_name(service, ty, method).expect_err("refused");
            assert_eq!(error.part(), part);
            assert!(error.to_string().contains("`__`"), "{error}");
        }
    }

    #[test]
    fn the_three_gate_features_are_named_in_order() {
        assert_eq!(
            gate_features("connect-pagination", "list"),
            ["sdk-all", "sdk-connect-pagination", "sdk-m-list"]
        );
    }

    #[test]
    fn rust_names_become_typescript_and_json_names() {
        assert_eq!(typescript_name("batch_get_widgets"), "batchGetWidgets");
        assert_eq!(typescript_name("list"), "list");
        assert_eq!(json_name("page_size"), "pageSize");
    }

    #[test]
    fn rust_names_become_python_names_and_keywords_get_an_underscore() {
        assert_eq!(python_name("batch_get_widgets"), "batch_get_widgets");
        assert_eq!(python_name("batchGetWidgets"), "batch_get_widgets");
        assert_eq!(python_name("import"), "import_");
        assert_eq!(python_name("from"), "from_");
    }
}

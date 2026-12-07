// SPDX-License-Identifier: MIT
//! The typed arguments an error code declares.
//!
//! An error code is a value of the emitter's error enum, named by
//! `bones.v1.errors`. That value carries `bones.v1.error_args`, one
//! `bones.v1.ErrorArgDeclaration` per argument its message takes.
//! [`declared_error_args`] reads them back from a compiled descriptor, so a
//! build or a check holds the code and its arguments as one declaration.
//!
//! [`contract_error_enums`] reads the error enums of one service. A contract
//! enum is an error enum when its package is the service's own and either the
//! `bones.v1.errors` of one of the service's RPCs names one of its values or
//! one of its values carries `bones.v1.error_args`. Each value of an error enum
//! carries the enum's name as prefix. A code is the value name without that
//! prefix; the zero value names none.

use std::collections::BTreeSet;
use std::fmt;

use prost_reflect::{DescriptorPool, EnumDescriptor, EnumValueDescriptor, Value};

const ERROR_ARGS: &str = "bones.v1.error_args";

/// `bones.v1.ErrorArgKind`, without its unspecified zero value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorArgKind {
    /// `ERROR_ARG_KIND_STRING`.
    String,
    /// `ERROR_ARG_KIND_INT64`.
    Int64,
    /// `ERROR_ARG_KIND_DOUBLE`.
    Double,
    /// `ERROR_ARG_KIND_TIMESTAMP`.
    Timestamp,
}

impl ErrorArgKind {
    fn from_number(number: i32) -> Option<Self> {
        match number {
            1 => Some(Self::String),
            2 => Some(Self::Int64),
            3 => Some(Self::Double),
            4 => Some(Self::Timestamp),
            _ => None,
        }
    }
}

/// One declared argument: the placeholder name and the kind of value supplied.
///
/// The name is read as written. Whether it follows the argument-name grammar
/// is checked where the declaration meets a catalog string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorArgDecl {
    /// The placeholder name.
    pub name: String,
    /// The kind of value the emitter supplies.
    pub kind: ErrorArgKind,
}

/// A declaration that names no usable kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclarationError {
    /// The enum value carrying the declaration, as `<enum full name>.<value name>`.
    pub value: String,
    /// The declared argument name.
    pub name: String,
    /// The `ErrorArgKind` number found: zero is `ERROR_ARG_KIND_UNSPECIFIED`.
    pub kind: i32,
}

impl fmt::Display for DeclarationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: argument `{}` has no valid kind (ErrorArgKind {})",
            self.value, self.name, self.kind
        )
    }
}

impl core::error::Error for DeclarationError {}

/// The arguments `value` declares with `bones.v1.error_args`, in declaration
/// order. A value that carries none, or a pool that does not import
/// `bones/v1/annotations.proto`, declares none.
///
/// # Errors
///
/// [`DeclarationError`] for the first declaration whose kind is unspecified or
/// not an `ErrorArgKind` value.
pub fn declared_error_args(
    value: &EnumValueDescriptor,
) -> Result<Vec<ErrorArgDecl>, DeclarationError> {
    let Some(extension) = value.parent_pool().get_extension_by_name(ERROR_ARGS) else {
        return Ok(Vec::new());
    };
    let options = value.options();
    if !options.has_extension(&extension) {
        return Ok(Vec::new());
    }
    let Value::List(entries) = options.get_extension(&extension).into_owned() else {
        return Ok(Vec::new());
    };
    entries
        .iter()
        .filter_map(Value::as_message)
        .map(|message| {
            let name = message
                .get_field_by_name("name")
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let number = message
                .get_field_by_name("kind")
                .and_then(|v| v.as_enum_number())
                .unwrap_or_default();
            ErrorArgKind::from_number(number)
                .map(|kind| ErrorArgDecl {
                    name: name.clone(),
                    kind,
                })
                .ok_or_else(|| DeclarationError {
                    value: format!("{}.{}", value.parent_enum().full_name(), value.name()),
                    name,
                    kind: number,
                })
        })
        .collect()
}

/// One code of a contract error enum and the arguments it declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractCode {
    /// The value name without the enum's prefix.
    pub code: String,
    /// The declared arguments, in declaration order.
    pub args: Vec<ErrorArgDecl>,
}

/// One error enum of a service's contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractErrorEnum {
    /// The enum's name, without its package.
    pub name: String,
    /// The deployable whose codes these are: the service.
    pub emitter: String,
    /// The codes, in declaration order.
    pub codes: Vec<ContractCode>,
}

/// Why the error enums of a contract cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorArgsError {
    /// A value declares an argument with no usable kind.
    Declaration {
        /// The full name of the value.
        value: String,
        /// The refused declaration.
        source: DeclarationError,
    },
    /// A value of an error enum lacks the enum's name as prefix.
    Prefix {
        /// The full name of the enum.
        enumeration: String,
        /// The name of the value.
        value: String,
        /// The prefix the value lacks.
        prefix: String,
    },
}

impl fmt::Display for ErrorArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Declaration { value, .. } => write!(f, "`{value}`"),
            Self::Prefix {
                enumeration,
                value,
                prefix,
            } => write!(
                f,
                "error enum `{enumeration}`: value `{value}` lacks the prefix `{prefix}`"
            ),
        }
    }
}

impl core::error::Error for ErrorArgsError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Declaration { source, .. } => Some(source),
            Self::Prefix { .. } => None,
        }
    }
}

/// The error enums of the contract of `service` in `pool`, by name.
///
/// # Errors
///
/// [`ErrorArgsError`] for an argument declared with no kind, or a value of an
/// error enum without the enum's name as prefix.
pub fn contract_error_enums(
    pool: &DescriptorPool,
    service: &str,
) -> Result<Vec<ContractErrorEnum>, ErrorArgsError> {
    let own = service.replace('-', "_");
    let is_own = |package: &str| package.split('.').next() == Some(own.as_str());
    let named = named_codes(pool, is_own);
    let mut enums: Vec<EnumDescriptor> = pool
        .all_enums()
        .filter(|declared| is_own(declared.package_name()))
        .collect();
    enums.sort_by(|a, b| (a.name(), a.full_name()).cmp(&(b.name(), b.full_name())));
    let mut out = Vec::new();
    for declared in enums {
        let prefix = value_prefix(declared.name());
        let mut values = Vec::new();
        let mut is_error = false;
        for value in declared.values().filter(|value| value.number() != 0) {
            let args =
                declared_error_args(&value).map_err(|source| ErrorArgsError::Declaration {
                    value: source.value.clone(),
                    source,
                })?;
            let code = value.name().strip_prefix(&prefix);
            is_error |= !args.is_empty() || named.contains(code.unwrap_or(value.name()));
            values.push((value, args));
        }
        if !is_error {
            continue;
        }
        if let Some(value) = declared
            .values()
            .find(|value| !value.name().starts_with(&prefix))
        {
            return Err(ErrorArgsError::Prefix {
                enumeration: declared.full_name().to_owned(),
                value: value.name().to_owned(),
                prefix,
            });
        }
        let codes = values
            .into_iter()
            .map(|(value, args)| ContractCode {
                code: value.name()[prefix.len()..].to_owned(),
                args,
            })
            .collect();
        out.push(ContractErrorEnum {
            name: declared.name().to_owned(),
            emitter: service.to_owned(),
            codes,
        });
    }
    Ok(out)
}

/// The codes the `bones.v1.errors` of the service's own RPCs name.
fn named_codes(pool: &DescriptorPool, is_own: impl Fn(&str) -> bool) -> BTreeSet<String> {
    let mut named = BTreeSet::new();
    let Some(errors) = pool.get_extension_by_name("bones.v1.errors") else {
        return named;
    };
    for service in pool.services() {
        if !is_own(service.package_name()) {
            continue;
        }
        for method in service.methods() {
            let options = method.options();
            let declared = options.get_extension(&errors);
            if let Some(list) = declared.as_list() {
                named.extend(
                    list.iter()
                        .filter_map(|code| code.as_str())
                        .map(str::to_owned),
                );
            }
        }
    }
    named
}

/// The prefix the values of the enum `name` carry: `OriginError` gives
/// `ORIGIN_ERROR_`, `MFAError` gives `MFA_ERROR_`.
fn value_prefix(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (at, c) in chars.iter().enumerate() {
        let boundary = at > 0
            && c.is_ascii_uppercase()
            && (!chars[at - 1].is_ascii_uppercase()
                || chars.get(at + 1).is_some_and(char::is_ascii_lowercase));
        if boundary {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out.push('_');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_follows_the_enum_name() {
        assert_eq!(value_prefix("OriginError"), "ORIGIN_ERROR_");
        assert_eq!(value_prefix("MFAError"), "MFA_ERROR_");
        assert_eq!(value_prefix("S3Error"), "S3_ERROR_");
    }
}

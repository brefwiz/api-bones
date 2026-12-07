// SPDX-License-Identifier: MIT
//! The Rust reader of the arguments of one error code: what `#[error]` expands
//! to for a crate enum and what a build script generates for a contract enum.
//! A build script calls `rust_error_readers`, under the feature `descriptor`.

use std::collections::BTreeSet;
use std::fmt;

#[cfg(feature = "descriptor")]
use api_bones_protos::error_args::{
    ContractCode, ErrorArgKind, ErrorArgsError, contract_error_enums,
};
use proc_macro2::{Ident, Span, TokenStream};
#[cfg(feature = "descriptor")]
use prost_reflect::{DescriptorError, DescriptorPool};
use quote::{ToTokens, quote};

use crate::model::ArgKind;

/// The type that holds the arguments of `code` of the error enum `owner`:
/// `SEAT_LIMIT` of `PlanError` gives `PlanErrorSeatLimitArgs`.
#[must_use]
pub fn args_type(owner: &str, code: &str) -> String {
    format!("{owner}{}Args", words(code))
}

/// `SEAT_LIMIT` and `seat_limit` as `SeatLimit`.
fn words(name: &str) -> String {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                let rest = chars.as_str().to_ascii_lowercase();
                format!("{}{rest}", first.to_ascii_uppercase())
            })
        })
        .collect()
}

/// The property that holds the argument `name`: `max_seats` gives `maxSeats`.
#[must_use]
pub fn arg_property(name: &str) -> String {
    let words = words(name);
    let mut chars = words.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_ascii_lowercase(), chars.as_str())
    })
}

/// Why error enums are refused.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReadersError {
    /// Two error enums have this name.
    DuplicateEnum(String),
    /// The error enum of this name has no emitter.
    NoEmitter(String),
    /// Two codes of one enum spell the same type.
    SameType {
        /// The error enum.
        owner: String,
        /// The second code.
        code: String,
    },
    /// Two arguments of one code spell the same property.
    SameProperty {
        /// The error enum.
        owner: String,
        /// The code.
        code: String,
        /// The second argument.
        arg: String,
    },
    /// The bytes are not a descriptor set.
    #[cfg(feature = "descriptor")]
    Descriptor(DescriptorError),
    /// The descriptor set holds no file.
    #[cfg(feature = "descriptor")]
    EmptySet,
    /// The error enums of the contract cannot be read.
    #[cfg(feature = "descriptor")]
    Contract(ErrorArgsError),
}

impl fmt::Display for ReadersError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateEnum(name) => write!(f, "two error enums are named `{name}`"),
            Self::NoEmitter(name) => write!(f, "`{name}` names no emitter"),
            Self::SameType { owner, code } => write!(
                f,
                "`{owner}`: code `{code}` spells the same type as another code"
            ),
            Self::SameProperty { owner, code, arg } => write!(
                f,
                "`{owner}`: argument `{arg}` of `{code}` spells the same property as another"
            ),
            #[cfg(feature = "descriptor")]
            Self::Descriptor(error) => fmt::Display::fmt(error, f),
            #[cfg(feature = "descriptor")]
            Self::EmptySet => f.write_str("the descriptor set is empty"),
            #[cfg(feature = "descriptor")]
            Self::Contract(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for ReadersError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            #[cfg(feature = "descriptor")]
            Self::Descriptor(error) => std::error::Error::source(error),
            #[cfg(feature = "descriptor")]
            Self::Contract(error) => std::error::Error::source(error),
            _ => None,
        }
    }
}

/// Checks the error enum `owner`, given as each code with its argument names.
///
/// # Errors
///
/// No emitter, or two codes or arguments that spell the same identifier.
pub fn check_error_enum<'a>(
    owner: &str,
    emitter: &str,
    codes: impl IntoIterator<Item = (&'a str, Vec<&'a str>)>,
) -> Result<(), ReadersError> {
    if emitter.is_empty() {
        return Err(ReadersError::NoEmitter(owner.to_owned()));
    }
    let mut types = BTreeSet::new();
    for (code, args) in codes {
        if !types.insert(args_type(owner, code)) {
            return Err(ReadersError::SameType {
                owner: owner.to_owned(),
                code: code.to_owned(),
            });
        }
        let mut properties = BTreeSet::new();
        for arg in args {
            if !properties.insert(arg_property(arg)) {
                return Err(ReadersError::SameProperty {
                    owner: owner.to_owned(),
                    code: code.to_owned(),
                    arg: arg.to_owned(),
                });
            }
        }
    }
    Ok(())
}

/// Checks every error enum, each given as its name, emitter and codes.
///
/// # Errors
///
/// Two enums of one name, and what [`check_error_enum`] refuses of one.
pub fn check_error_enums<'a, C>(
    enums: impl IntoIterator<Item = (&'a str, &'a str, C)>,
) -> Result<(), ReadersError>
where
    C: IntoIterator<Item = (&'a str, Vec<&'a str>)>,
{
    let mut names = BTreeSet::new();
    for (name, emitter, codes) in enums {
        if !names.insert(name) {
            return Err(ReadersError::DuplicateEnum(name.to_owned()));
        }
        check_error_enum(name, emitter, codes)?;
    }
    Ok(())
}

/// One argument a reader reads.
#[derive(Debug)]
pub struct ReaderArg {
    /// The field of the reader's type, an identifier that may be raw.
    pub field: String,
    /// The key in the error's `args`.
    pub key: String,
    /// The argument kind.
    pub kind: ArgKind,
}

fn ident(name: &str) -> Ident {
    name.strip_prefix("r#").map_or_else(
        || Ident::new(name, Span::call_site()),
        |raw| Ident::new_raw(raw, Span::call_site()),
    )
}

/// The struct of the arguments of `code` and its `read`, which answers `None`
/// for another code or emitter, or an argument missing or of another kind.
/// `visibility` is written before the struct, its fields and `read`.
#[must_use]
pub fn reader(
    visibility: &impl ToTokens,
    owner: &str,
    emitter: &str,
    code: &str,
    args: &[ReaderArg],
) -> TokenStream {
    let name = ident(&args_type(owner, code));
    let doc = format!(" The arguments of `{code}` of `{owner}`.");
    let eq = args
        .iter()
        .all(|arg| arg.kind != ArgKind::Double)
        .then(|| quote!(, Eq));
    let mut fields = Vec::new();
    let mut reads = Vec::new();
    let mut names = Vec::new();
    for arg in args {
        let field = ident(&arg.field);
        let key = &arg.key;
        let field_doc = format!(" The argument `{key}`.");
        let (ty, read) = match arg.kind {
            ArgKind::String => (
                quote!(::std::string::String),
                quote! {
                    let ::api_bones_sdk::Arg::String(value) = error.args.get(#key)? else {
                        return ::core::option::Option::None;
                    };
                    let #field = ::core::clone::Clone::clone(value);
                },
            ),
            ArgKind::Int64 => (
                quote!(i64),
                quote! {
                    let &::api_bones_sdk::Arg::Int64(#field) = error.args.get(#key)? else {
                        return ::core::option::Option::None;
                    };
                },
            ),
            ArgKind::Double => (
                quote!(f64),
                quote! {
                    let &::api_bones_sdk::Arg::Double(#field) = error.args.get(#key)? else {
                        return ::core::option::Option::None;
                    };
                },
            ),
            ArgKind::Timestamp => (
                quote!(::std::time::SystemTime),
                quote! {
                    let &::api_bones_sdk::Arg::Timestamp { seconds, nanos } =
                        error.args.get(#key)?
                    else {
                        return ::core::option::Option::None;
                    };
                    let #field = ::api_bones_sdk::__private::system_time(seconds, nanos)?;
                },
            ),
        };
        fields.push(quote!(#[doc = #field_doc] #visibility #field: #ty));
        reads.push(read);
        names.push(field);
    }
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, PartialEq #eq)]
        #visibility struct #name {
            #(#fields,)*
        }

        impl #name {
            /// The arguments `error` carries as this code; `None` for another
            /// code or emitter, or an argument missing or of another kind.
            #[must_use]
            #visibility fn read(error: &::api_bones_sdk::Error) -> ::core::option::Option<Self> {
                if error.code != #code || error.emitter != #emitter {
                    return ::core::option::Option::None;
                }
                #(#reads)*
                ::core::option::Option::Some(Self { #(#names),* })
            }
        }
    }
}

#[cfg(feature = "descriptor")]
fn arg_names(code: &ContractCode) -> Vec<&str> {
    code.args.iter().map(|arg| arg.name.as_str()).collect()
}

/// The Rust typed readers of the arguments of the contract error enums of
/// `service`, for a build script to write under `OUT_DIR` and `include!`. The
/// crate depends on `api-bones-sdk`. The enums are those every wrapper names;
/// the `#[error]` enums of a crate get their readers from the macro.
///
/// # Errors
///
/// A descriptor set that does not decode or holds no file, and what the
/// wrappers refuse of a contract enum.
#[cfg(feature = "descriptor")]
pub fn rust_error_readers(descriptor_set: &[u8], service: &str) -> Result<String, ReadersError> {
    let pool = DescriptorPool::decode(descriptor_set).map_err(ReadersError::Descriptor)?;
    if pool.files().next().is_none() {
        return Err(ReadersError::EmptySet);
    }
    let errors = contract_error_enums(&pool, service).map_err(ReadersError::Contract)?;
    check_error_enums(errors.iter().map(|error| {
        let codes = error.codes.iter();
        (
            error.name.as_str(),
            error.emitter.as_str(),
            codes.map(|code| (code.code.as_str(), arg_names(code))),
        )
    }))?;
    let visibility = quote!(pub);
    let mut out = String::new();
    for error in &errors {
        for code in error.codes.iter().filter(|code| !code.args.is_empty()) {
            let args: Vec<ReaderArg> = code
                .args
                .iter()
                .map(|arg| ReaderArg {
                    field: rust_field(&arg.name),
                    key: arg.name.clone(),
                    kind: model_kind(arg.kind),
                })
                .collect();
            let item = reader(&visibility, &error.name, &error.emitter, &code.code, &args);
            out.push_str(&item.to_string());
            out.push('\n');
        }
    }
    Ok(out)
}

/// The argument `name`, of the grammar `^[a-z][a-z0-9_]{0,63}$`, as a Rust
/// field: raw for a keyword, suffixed for one that cannot be raw.
#[cfg(feature = "descriptor")]
fn rust_field(name: &str) -> String {
    if matches!(name, "self" | "super" | "crate") {
        format!("{name}_")
    } else if syn::parse_str::<syn::Ident>(name).is_err() {
        format!("r#{name}")
    } else {
        name.to_owned()
    }
}

#[cfg(feature = "descriptor")]
fn model_kind(kind: ErrorArgKind) -> ArgKind {
    match kind {
        ErrorArgKind::String => ArgKind::String,
        ErrorArgKind::Int64 => ArgKind::Int64,
        ErrorArgKind::Double => ArgKind::Double,
        ErrorArgKind::Timestamp => ArgKind::Timestamp,
    }
}

#[cfg(all(test, feature = "descriptor"))]
mod tests {
    use super::*;

    #[test]
    fn a_contract_enum_gets_rust_readers() {
        assert_eq!(rust_field("by_seconds"), "by_seconds");
        assert_eq!(rust_field("type"), "r#type");
        assert_eq!(rust_field("self"), "self_");
        let dir = std::env::temp_dir().join(format!("rust-readers-{}", std::process::id()));
        let path = dir.join("src/t/v1/t.proto");
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("created");
        std::fs::write(
            path,
            r#"syntax = "proto3";
package t.v1;
import "bones/v1/annotations.proto";
enum Refusal {
  REFUSAL_UNSPECIFIED = 0;
  REFUSAL_LATE = 1 [(bones.v1.error_args) = {name: "by_seconds", kind: ERROR_ARG_KIND_INT64}];
}
"#,
        )
        .expect("a proto");
        let file = api_bones_descriptor_support::compile(&dir.join("src"), &dir.join("out"));
        let set = std::fs::read(file).expect("a set");
        std::fs::remove_dir_all(&dir).expect("cleaned");
        let source = rust_error_readers(&set, "t").expect("readers");
        syn::parse_str::<syn::File>(&source).expect("a file");
        assert!(source.contains("pub struct RefusalLateArgs"), "{source}");
        assert!(source.contains("pub by_seconds : i64"), "{source}");
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::*;

    #[test]
    fn an_enum_without_an_emitter_or_with_clashing_spellings_is_refused() {
        assert_eq!(arg_property("max_seats"), "maxSeats");
        for (emitter, codes, wanted) in [
            ("", vec![], "`E` names no emitter"),
            (
                "svc",
                vec![("A_B", vec![]), ("a_b", vec![])],
                "`E`: code `a_b` spells the same type as another code",
            ),
            (
                "svc",
                vec![("A", vec!["max_seats", "max__seats"])],
                "`E`: argument `max__seats` of `A` spells the same property as another",
            ),
        ] {
            let refused = check_error_enum("E", emitter, codes).expect_err(wanted);
            assert_eq!(refused.to_string(), wanted);
        }
    }

    #[cfg(feature = "descriptor")]
    #[test]
    fn bytes_that_are_no_descriptor_set_are_refused() {
        let empty = rust_error_readers(&[], "t").expect_err("empty");
        assert!(matches!(empty, ReadersError::EmptySet), "{empty}");
        let garbled = rust_error_readers(&[0xff], "t").expect_err("garbled");
        assert!(matches!(garbled, ReadersError::Descriptor(_)), "{garbled}");
    }
}

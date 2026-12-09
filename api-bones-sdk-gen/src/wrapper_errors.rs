// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The error codes every wrapper names, with the arguments each declares: those
//! of the Layer 2 crate's `#[error]` enums and those of the error enums of the
//! service's contract.
//!
//! [`contract_error_enums`] decides which contract enums are error enums.
//!
//! A code belongs to its emitter: the `#[error(emitter = ...)]` of a crate
//! enum, the deployable of the service for a contract enum.

use api_bones_protos::error_args::{ContractErrorEnum, ErrorArgKind, contract_error_enums};
use api_bones_sdk_model::readers::{arg_property, args_type, check_error_enums};
use api_bones_sdk_model::{ArgKind, Model};

use crate::wrapper_common::Contract;

/// One declared argument.
#[derive(Debug)]
pub(crate) struct Arg {
    /// The key in the error's `args`.
    pub(crate) name: String,
    pub(crate) kind: ErrorArgKind,
}

impl Arg {
    /// The property that holds the argument.
    pub(crate) fn property(&self) -> String {
        arg_property(&self.name)
    }
}

/// One code and its arguments.
#[derive(Debug)]
pub(crate) struct Code {
    pub(crate) code: String,
    pub(crate) args: Vec<Arg>,
}

impl Code {
    /// The type that holds the arguments of this code of `owner`.
    pub(crate) fn args_type(&self, owner: &str) -> String {
        args_type(owner, &self.code)
    }
}

/// The codes of one error enum.
#[derive(Debug)]
pub(crate) struct ErrorCodes {
    pub(crate) name: String,
    /// The deployable whose codes these are.
    pub(crate) emitter: String,
    pub(crate) codes: Vec<Code>,
}

/// The `#[error]` enums of `model` in declaration order, then the error enums
/// of the contract of `service` by name.
///
/// # Errors
///
/// Two enums of one name, an enum with no emitter, two codes or arguments of
/// one enum that spell the same identifier, an argument declared with no kind,
/// or a value of a contract error enum without the enum's name as prefix.
pub(crate) fn error_codes(
    model: &Model,
    contract: &Contract,
    service: &str,
) -> anyhow::Result<Vec<ErrorCodes>> {
    let mut all: Vec<ErrorCodes> = model
        .errors
        .iter()
        .map(|error| ErrorCodes {
            name: error.name.clone(),
            emitter: error.emitter.clone(),
            codes: error
                .variants
                .iter()
                .map(|variant| Code {
                    code: variant.code.clone(),
                    args: variant
                        .fields
                        .iter()
                        .map(|field| Arg {
                            name: field.name.clone(),
                            kind: kind_of(field.kind),
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    all.extend(
        contract_error_enums(contract.pool(), service)?
            .into_iter()
            .map(ErrorCodes::from),
    );
    check(&all)?;
    Ok(all)
}

impl From<ContractErrorEnum> for ErrorCodes {
    fn from(declared: ContractErrorEnum) -> Self {
        Self {
            name: declared.name,
            emitter: declared.emitter,
            codes: declared
                .codes
                .into_iter()
                .map(|code| Code {
                    code: code.code,
                    args: code
                        .args
                        .into_iter()
                        .map(|arg| Arg {
                            name: arg.name,
                            kind: arg.kind,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

fn kind_of(kind: ArgKind) -> ErrorArgKind {
    match kind {
        ArgKind::String => ErrorArgKind::String,
        ArgKind::Int64 => ErrorArgKind::Int64,
        ArgKind::Double => ErrorArgKind::Double,
        ArgKind::Timestamp => ErrorArgKind::Timestamp,
    }
}

fn check(all: &[ErrorCodes]) -> anyhow::Result<()> {
    check_error_enums(all.iter().map(|error| {
        let codes = error.codes.iter().map(|code| {
            let args: Vec<&str> = code.args.iter().map(|arg| arg.name.as_str()).collect();
            (code.code.as_str(), args)
        });
        (error.name.as_str(), error.emitter.as_str(), codes)
    }))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROTO: &str = r#"syntax = "proto3";
package t.v1;
import "bones/v1/annotations.proto";
enum WidgetsError {
  WIDGETS_ERROR_UNSPECIFIED = 0;
  WIDGETS_ERROR_GONE = 1;
}
enum Refusal {
  REFUSAL_UNSPECIFIED = 0;
  REFUSAL_LATE = 1;
}
message Ask {}
service Widgets {
  rpc Get(Ask) returns (Ask) {
    option (bones.v1.errors) = "GONE";
    option (bones.v1.errors) = "LATE";
  }
}
enum LooseError {
  NOPE = 0;
}
enum Colour {
  COLOUR_UNSPECIFIED = 0;
  COLOUR_RED = 1;
}
"#;

    fn model() -> Model {
        Model::from_source(
            "#[error(emitter = \"svc\")] pub enum CoreError { #[error(code = \"SEAT_LIMIT\", platform = \"CONFLICT\")] Full { max_seats: i64 } }",
        )
        .expect("a model")
    }

    /// The contract of the one proto `source`, which may import `bones/v1`.
    fn compile(tag: &str, source: &str) -> Contract {
        let dir = std::env::temp_dir().join(format!("wrapper-errors-{tag}-{}", std::process::id()));
        let path = dir.join("src/t/v1/t.proto");
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("created");
        std::fs::write(path, source).expect("a proto");
        let file = api_bones_descriptor_support::compile(&dir.join("src"), &dir.join("out"));
        let contract = Contract::decode(&std::fs::read(file).expect("a set")).expect("a set");
        std::fs::remove_dir_all(&dir).expect("cleaned");
        contract
    }

    #[test]
    fn an_error_enum_value_without_the_prefix_is_refused() {
        let contract = compile(
            "refused",
            r#"syntax = "proto3";
package t.v1;
import "bones/v1/annotations.proto";
message Ask {}
enum Refusal {
  REFUSAL_UNSPECIFIED = 0;
  LATE = 1;
}
service Widgets {
  rpc Get(Ask) returns (Ask) {
    option (bones.v1.errors) = "LATE";
  }
}
"#,
        );
        let refused = error_codes(&model(), &contract, "t").expect_err("no prefix");
        assert!(
            refused.to_string().contains("lacks the prefix `REFUSAL_`"),
            "{refused}"
        );
    }

    #[test]
    fn the_codes_are_those_of_the_crate_and_of_the_services_prefixed_error_enums() {
        let contract = compile("codes", PROTO);
        let all = error_codes(&model(), &contract, "t").expect("codes");
        let names: Vec<&str> = all.iter().map(|error| error.name.as_str()).collect();
        assert_eq!(names, ["CoreError", "Refusal", "WidgetsError"]);
        assert_eq!(all[0].emitter, "svc");
        assert_eq!(all[1].emitter, "t");
        assert_eq!(
            all[0].codes[0].args_type("CoreError"),
            "CoreErrorSeatLimitArgs"
        );
        assert_eq!(all[0].codes[0].args[0].property(), "maxSeats");
        assert_eq!(all[2].codes[0].code, "GONE");

        let foreign = error_codes(&model(), &contract, "elsewhere").expect("codes");
        assert_eq!(foreign.len(), 1);
    }

    #[test]
    fn an_error_enum_that_yields_no_code_is_refused() {
        let empty = Model::from_source(r#"#[error(emitter = "svc")] pub enum CoreError {}"#)
            .expect("a model");
        let refused = error_codes(&empty, &compile("empty", PROTO), "t").expect_err("no code");
        assert_eq!(refused.to_string(), "`CoreError` yields no error code");
    }

    #[test]
    fn every_language_reads_the_arguments_of_a_code_by_kind() {
        use crate::wrapper_kotlin::args_kt;
        use crate::wrapper_swift::args_swift;
        use crate::wrapper_ts::args_ts;

        let code = Code {
            code: "FULL".to_owned(),
            args: vec![Arg {
                name: "ends_at".to_owned(),
                kind: ErrorArgKind::Timestamp,
            }],
        };
        let mut kotlin = String::new();
        args_kt(&mut kotlin, "SeatError", "seats", &code, "Svc");
        let mut swift = String::new();
        args_swift(&mut swift, "SeatError", "seats", &code, "SvcError");
        let mut typescript = String::new();
        args_ts(&mut typescript, "SeatError", "seats", &code);

        for (out, wanted) in [
            (
                kotlin,
                &[
                    "data class SeatErrorFullArgs(val `endsAt`: com.google.protobuf.Timestamp)",
                    "fun seatErrorFullArgs(error: Throwable): SeatErrorFullArgs? {",
                    "takeIf { it.hasTimestamp() }?.timestamp ?: return null",
                ][..],
            ),
            (
                swift,
                &[
                    "public struct SeatErrorFullArgs: Sendable {",
                    "case let .timestamp(a0)? = call.args[\"ends_at\"]?.value",
                    "self.endsAt = a0.date",
                ][..],
            ),
            (
                typescript,
                &[
                    "export function seatErrorFullArgs(error: unknown): SeatErrorFullArgs | undefined {",
                    "readonly endsAt: Date;",
                    "error.args[\"ends_at\"]",
                    "error.emitter !== \"seats\"",
                ][..],
            ),
        ] {
            for want in wanted {
                assert!(out.contains(want), "{want}\n{out}");
            }
        }
    }
}

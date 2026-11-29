// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The messages of the lane wire and the boundary messages a host answers
//! with, generated at build time, and the few encodings the lane builds from
//! them.

use buffa::Message as _;

/// Layer 1 of the lane: generated at build time from the lane proto and the
/// boundary protos.
// golden-lint: justified: connectrpc and buffa generate this module; a fix here dies at the next codegen run
#[expect(
    clippy::cast_lossless,
    clippy::elidable_lifetime_names,
    clippy::missing_fields_in_debug,
    clippy::pub_underscore_fields,
    clippy::default_trait_access,
    clippy::redundant_closure_for_method_calls,
    clippy::semicolon_if_nothing_returned,
    clippy::single_match_else,
    clippy::too_many_lines,
    clippy::unreadable_literal,
    clippy::wrong_self_convention,
    reason = "connectrpc and buffa generate this module; a fix here dies at the next codegen run"
)]
mod generated {
    connectrpc::include_generated!();
}

pub use generated::bones::sdk::testkit::v1 as pb;
pub(crate) use generated::bones::sdk::v1 as boundary;
pub use generated::bones::sdk::v1::CallError;

/// What the lane could not read from the foreign side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed(pub String);

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Malformed {}

/// The bytes of a command.
#[must_use]
pub fn encode_command(id: u64, op: pb::command::Op) -> Vec<u8> {
    pb::Command {
        id,
        op: Some(op),
        ..pb::Command::default()
    }
    .encode_to_vec()
}

/// The command that ends the run with `exit_code`.
#[must_use]
pub fn finish_command(id: u64, exit_code: i32) -> Vec<u8> {
    encode_command(
        id,
        pb::command::Op::Finish(Box::new(pb::Finish {
            exit_code,
            ..pb::Finish::default()
        })),
    )
}

/// The report the bytes carry.
///
/// # Errors
/// [`Malformed`] when `bytes` is not the encoding of a `Report`.
pub fn decode_report(bytes: &[u8]) -> Result<pb::Report, Malformed> {
    pb::Report::decode_from_slice(bytes)
        .map_err(|error| Malformed(format!("the report does not decode: {error}")))
}

/// The command the bytes carry.
///
/// # Errors
/// [`Malformed`] when `bytes` is not the encoding of a `Command`.
pub fn decode_command(bytes: &[u8]) -> Result<pb::Command, Malformed> {
    pb::Command::decode_from_slice(bytes)
        .map_err(|error| Malformed(format!("the command does not decode: {error}")))
}

/// The failure a report carries, from the `CallError` bytes an export or a
/// handle failed with.
///
/// # Errors
/// [`Malformed`] when `bytes` is not the encoding of a `CallError`.
pub fn decode_failure(bytes: &[u8]) -> Result<CallError, Malformed> {
    CallError::decode_from_slice(bytes)
        .map_err(|error| Malformed(format!("the call error does not decode: {error}")))
}

/// The bytes of a report.
#[must_use]
pub fn encode_report(report: &pb::Report) -> Vec<u8> {
    report.encode_to_vec()
}

/// The bytes of the configuration of a run of `features` selected by `tags`.
#[must_use]
pub fn encode_config(features: &str, tags: &str) -> Vec<u8> {
    pb::LaneConfig {
        features: features.to_owned(),
        tags: tags.to_owned(),
        ..pb::LaneConfig::default()
    }
    .encode_to_vec()
}

/// The configuration of a harness run; an empty configuration is the default.
///
/// # Errors
/// [`Malformed`] when `bytes` is not the encoding of a `LaneConfig`.
pub fn decode_config(bytes: &[u8]) -> Result<pb::LaneConfig, Malformed> {
    pb::LaneConfig::decode_from_slice(bytes)
        .map_err(|error| Malformed(format!("the lane configuration does not decode: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_round_trips_with_its_id_and_op() {
        let bytes = encode_command(7, pb::command::Op::Gc(Box::default()));
        let command = pb::Command::decode_from_slice(&bytes).expect("decodes");
        assert_eq!(command.id, 7);
        assert!(matches!(command.op, Some(pb::command::Op::Gc(_))));
    }

    #[test]
    fn the_finish_command_carries_the_exit_code() {
        let command = pb::Command::decode_from_slice(&finish_command(3, 2)).expect("decodes");
        let Some(pb::command::Op::Finish(finish)) = command.op else {
            panic!("not a finish: {command:?}");
        };
        assert_eq!((command.id, finish.exit_code), (3, 2));
    }

    #[test]
    fn a_report_decodes_and_garbage_does_not() {
        let report = pb::Report {
            id: 4,
            outcome: Some(pb::report::Outcome::Kept(9)),
            ..pb::Report::default()
        };
        let back = decode_report(&report.encode_to_vec()).expect("decodes");
        assert_eq!(back.id, 4);
        assert!(matches!(back.outcome, Some(pb::report::Outcome::Kept(9))));
        let error = decode_report(&[0xff, 0xff]).expect_err("garbage");
        assert!(error.to_string().contains("the report does not decode"));
    }

    #[test]
    fn a_failure_decodes_and_garbage_does_not() {
        let sent = CallError {
            code: "GRANT_MISSING".to_owned(),
            ..CallError::default()
        };
        assert_eq!(
            decode_failure(&sent.encode_to_vec()).expect("decodes"),
            sent
        );
        let error = decode_failure(&[0xff, 0xff]).expect_err("garbage");
        assert!(error.to_string().contains("the call error does not decode"));
    }

    #[test]
    fn a_command_decodes_from_its_bytes_and_garbage_does_not() {
        let command = decode_command(&finish_command(5, 1)).expect("decodes");
        assert_eq!(command.id, 5);
        let error = decode_command(&[0xff, 0xff]).expect_err("garbage");
        assert!(error.to_string().contains("the command does not decode"));
    }

    #[test]
    fn an_encoded_configuration_decodes_back() {
        let config = decode_config(&encode_config("f.feature", "@a")).expect("decodes");
        assert_eq!(
            (config.features.as_str(), config.tags.as_str()),
            ("f.feature", "@a")
        );
        assert_eq!(config.evidence_dir, "");
    }

    #[test]
    fn an_encoded_report_decodes_back() {
        let report = pb::Report {
            id: 8,
            outcome: Some(pb::report::Outcome::Kept(2)),
            ..pb::Report::default()
        };
        assert_eq!(
            decode_report(&encode_report(&report)).expect("decodes"),
            report
        );
    }

    #[test]
    fn a_configuration_decodes_and_an_empty_one_is_the_default() {
        assert_eq!(
            decode_config(&[]).expect("empty"),
            pb::LaneConfig::default()
        );
        let config = pb::LaneConfig {
            features: "f".to_owned(),
            tags: "t".to_owned(),
            evidence_dir: "e".to_owned(),
            ..pb::LaneConfig::default()
        };
        assert_eq!(
            decode_config(&config.encode_to_vec()).expect("decodes"),
            config
        );
        let error = decode_config(&[0xff, 0xff]).expect_err("garbage");
        assert!(error.to_string().contains("configuration does not decode"));
    }
}

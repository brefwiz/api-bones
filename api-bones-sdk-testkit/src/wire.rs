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
    clippy::match_same_arms,
    clippy::missing_fields_in_debug,
    clippy::pub_underscore_fields,
    clippy::default_trait_access,
    clippy::redundant_closure_for_method_calls,
    clippy::semicolon_if_nothing_returned,
    clippy::single_match_else,
    clippy::too_many_lines,
    clippy::unreadable_literal,
    reason = "connectrpc and buffa generate this module (buffa 0.9 emits identical match arms for oneofs whose variants share a type); a fix here dies at the next codegen run"
)]
mod generated {
    connectrpc::include_generated!();
}

pub use generated::bones::sdk::testkit::v1 as pb;
pub use generated::bones::sdk::v1 as boundary;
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

/// The most bytes one frame of a child's socket may carry: the largest answer
/// of the contract (a list page over 1 MiB) fits with room to spare.
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

/// The most bytes a varint length prefix takes.
const MAX_PREFIX: usize = 10;

fn len64(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(u8::try_from(value & 0x7f).unwrap_or(0) | 0x80);
        value >>= 7;
    }
    out.push(u8::try_from(value).unwrap_or(0));
}

/// The varint at the start of `bytes` and the bytes it took; none while the
/// prefix is incomplete.
fn read_varint(bytes: &[u8]) -> Result<Option<(u64, usize)>, Malformed> {
    let mut value = 0_u64;
    for (index, byte) in bytes.iter().take(MAX_PREFIX).enumerate() {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Ok(Some((value, index + 1)));
        }
    }
    if bytes.len() >= MAX_PREFIX {
        return Err(Malformed(
            "the length prefix of a frame is not a varint".to_owned(),
        ));
    }
    Ok(None)
}

/// A frame of the socket: its varint length prefix, then `body`.
fn delimited(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + MAX_PREFIX);
    put_varint(&mut out, len64(body.len()));
    out.extend_from_slice(body);
    out
}

/// The delimited bytes of `frame`.
#[must_use]
pub fn encode_frame(frame: &pb::ChildFrame) -> Vec<u8> {
    delimited(&frame.encode_to_vec())
}

/// The delimited frame that carries the encoded `Command` in `command`, which
/// is never decoded on the way.
#[must_use]
pub fn command_frame(command: &[u8]) -> Vec<u8> {
    // Field 1 of `ChildFrame`, length-delimited.
    let mut body = vec![0x0a];
    put_varint(&mut body, len64(command.len()));
    body.extend_from_slice(command);
    delimited(&body)
}

/// The first frame of `buffer`, with the bytes it took; none while the buffer
/// holds less than one whole frame.
///
/// # Errors
/// [`Malformed`] when the prefix is no varint, announces more than
/// [`MAX_FRAME`] bytes, or the frame does not decode.
pub fn split_frame(buffer: &[u8]) -> Result<Option<(pb::ChildFrame, usize)>, Malformed> {
    let Some((length, prefix)) = read_varint(buffer)? else {
        return Ok(None);
    };
    let length = usize::try_from(length)
        .ok()
        .filter(|length| *length <= MAX_FRAME)
        .ok_or_else(|| {
            Malformed(format!(
                "a frame announces {length} bytes, more than the {MAX_FRAME} a frame may carry"
            ))
        })?;
    let Some(body) = buffer.get(prefix..prefix + length) else {
        return Ok(None);
    };
    pb::ChildFrame::decode_from_slice(body)
        .map(|frame| Some((frame, prefix + length)))
        .map_err(|error| Malformed(format!("the frame does not decode: {error}")))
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

    fn host_answer(call: u64) -> pb::ChildFrame {
        pb::ChildFrame {
            frame: Some(pb::child_frame::Frame::HostAnswer(Box::new(
                pb::HostAnswer {
                    call,
                    answer: Some(pb::host_answer::Answer::Anonymous(true)),
                    ..pb::HostAnswer::default()
                },
            ))),
            ..pb::ChildFrame::default()
        }
    }

    #[test]
    fn a_frame_round_trips_and_leaves_what_follows_it() {
        let mut bytes = encode_frame(&host_answer(3));
        let first = bytes.len();
        bytes.extend_from_slice(&encode_frame(&host_answer(4)));
        let (frame, used) = split_frame(&bytes).expect("decodes").expect("a frame");
        assert_eq!((frame, used), (host_answer(3), first));
        let (frame, _) = split_frame(&bytes[used..])
            .expect("decodes")
            .expect("a frame");
        assert_eq!(frame, host_answer(4));
    }

    #[test]
    fn a_partial_frame_waits_for_the_rest() {
        let bytes = encode_frame(&host_answer(3));
        assert_eq!(split_frame(&[]).expect("empty"), None);
        assert_eq!(split_frame(&[0x80]).expect("prefix cut"), None);
        assert_eq!(
            split_frame(&bytes[..bytes.len() - 1]).expect("body cut"),
            None
        );
    }

    #[test]
    fn a_command_frame_carries_the_command_bytes_untouched() {
        let command = finish_command(5, 1);
        let (frame, used) = split_frame(&command_frame(&command))
            .expect("decodes")
            .expect("a frame");
        assert_eq!(used, command_frame(&command).len());
        let Some(pb::child_frame::Frame::Command(carried)) = frame.frame else {
            panic!("not a command: {frame:?}");
        };
        assert_eq!(carried.encode_to_vec(), command);
    }

    #[test]
    fn a_frame_over_the_limit_is_refused_before_it_is_read() {
        let mut prefix = Vec::new();
        put_varint(&mut prefix, len64(MAX_FRAME) + 1);
        let error = split_frame(&prefix).expect_err("too large");
        assert!(error.to_string().contains("more than"), "{error}");
        let mut exact = Vec::new();
        put_varint(&mut exact, len64(MAX_FRAME));
        assert_eq!(split_frame(&exact).expect("fits, not whole"), None);
    }

    #[test]
    fn a_prefix_that_is_no_varint_and_a_body_that_is_no_frame_are_refused() {
        let error = split_frame(&[0xff; 10]).expect_err("endless prefix");
        assert!(error.to_string().contains("not a varint"), "{error}");
        let error = split_frame(&delimited(&[0xff, 0xff])).expect_err("garbage");
        assert!(
            error.to_string().contains("the frame does not decode"),
            "{error}"
        );
    }

    #[test]
    fn a_varint_of_every_width_reads_back() {
        for value in [0, 1, 127, 128, 300, u64::from(u32::MAX), u64::MAX] {
            let mut bytes = Vec::new();
            put_varint(&mut bytes, value);
            assert_eq!(
                read_varint(&bytes).expect("reads"),
                Some((value, bytes.len()))
            );
        }
    }
}

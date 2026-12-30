// SPDX-License-Identifier: MIT
//! The protobuf encodings of the in-process boundary.
//!
//! Every value that crosses between a host language and the core is the
//! protobuf binary encoding of a `bones.sdk.v1` message: the failure a call
//! rejects with, a page, a batch chunk, the build info, the spans the core
//! reports and the credential a host answers. Nothing crosses as text. The
//! messages are generated at build time from the protos `api-bones-protos`
//! ships; this module is the only place that names them.

use std::net::SocketAddr;
use std::time::{Duration, SystemTime};

use api_bones::connect::{
    ErrorInfo, MAX_ERROR_INFOS, PLAN_REQUIREMENT_TYPE, PlanRequirement, RetryInfo,
    ValidationFailureDetail,
};
use api_bones_page::{Page, Total, TotalKind};
#[cfg(any(
    test,
    feature = "testkit",
    all(feature = "wasm", target_arch = "wasm32")
))]
use api_bones_transport::JarContents;
use api_bones_transport::{
    CertificateFault, HopHeader, PresentedIdentity, WireErrorCode, WireFacts, WireStage,
};
use buffa::Message as _;
use buffa_types::google::protobuf::{Duration as ProtoDuration, Timestamp};
use connectrpc::{ConnectError, ErrorCode, ErrorDetail};

use crate::BOUNDARY;
use crate::error::{Arg, Error, PageKind};

/// Layer 1 of the boundary: generated at build time from the boundary protos.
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

pub(crate) use generated::bones::sdk::v1 as pb;
pub use generated::bones::sdk::v1::BinOutcome;
use generated::bones::v1 as bones;

fn arg(arg: &Arg) -> bones::ErrorArg {
    use bones::error_arg::Value;
    let value = match arg {
        Arg::String(text) => Value::String(text.clone()),
        Arg::Int64(n) => Value::Int64(*n),
        Arg::Double(x) => Value::Double(*x),
        Arg::Timestamp { seconds, nanos } => Value::from(Timestamp {
            seconds: *seconds,
            nanos: *nanos,
            ..Timestamp::default()
        }),
    };
    bones::ErrorArg {
        value: Some(value),
        ..bones::ErrorArg::default()
    }
}

/// The bytes of the `bones.sdk.v1.HostSignal` that tells the other instances
/// of the origin the session ended at `epoch`.
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
pub(crate) fn session_ended_bytes(epoch: u64) -> Vec<u8> {
    let ended = pb::host_signal::SessionEnded {
        epoch,
        ..pb::host_signal::SessionEnded::default()
    };
    pb::HostSignal {
        signal: Some(pb::host_signal::Signal::from(ended)),
        ..pb::HostSignal::default()
    }
    .encode_to_vec()
}

/// The epoch of the end `bytes` signals; `None` when they are not a
/// `bones.sdk.v1.HostSignal` naming one.
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
pub(crate) fn session_ended_read(bytes: &[u8]) -> Option<u64> {
    let signal = pb::HostSignal::decode_from_slice(bytes).ok()?.signal?;
    let pb::host_signal::Signal::SessionEnded(ended) = signal;
    Some(ended.epoch)
}

/// The bytes of the `bones.sdk.v1.CookieJarState` of a jar bound to `origin`.
#[cfg(any(
    test,
    feature = "testkit",
    all(feature = "wasm", target_arch = "wasm32")
))]
pub(crate) fn jar_state_bytes(origin: &str, held: &JarContents) -> Vec<u8> {
    let cookies = held
        .cookies
        .iter()
        .map(|(name, value)| pb::cookie_jar_state::Cookie {
            name: name.clone(),
            value: value.clone(),
            ..pb::cookie_jar_state::Cookie::default()
        })
        .collect();
    pb::CookieJarState {
        origin: origin.to_owned(),
        cookies,
        csrf_token: held.token.clone(),
        ..pb::CookieJarState::default()
    }
    .encode_to_vec()
}

/// The origin and contents `bytes` hold; `None` when they are not a
/// `bones.sdk.v1.CookieJarState`.
#[cfg(any(
    test,
    feature = "testkit",
    all(feature = "wasm", target_arch = "wasm32")
))]
pub(crate) fn jar_state_read(bytes: &[u8]) -> Option<(String, JarContents)> {
    let state = pb::CookieJarState::decode_from_slice(bytes).ok()?;
    let held = JarContents {
        cookies: state
            .cookies
            .into_iter()
            .map(|cookie| (cookie.name, cookie.value))
            .collect(),
        token: state.csrf_token,
    };
    Some((state.origin, held))
}

fn page_kind(kind: PageKind) -> pb::page_failure::Kind {
    use pb::page_failure::Kind;
    match kind {
        PageKind::CursorInvalid => Kind::KIND_CURSOR_INVALID,
        PageKind::CursorExpired => Kind::KIND_CURSOR_EXPIRED,
        PageKind::CursorQueryMismatch => Kind::KIND_CURSOR_QUERY_MISMATCH,
        PageKind::Rpc => Kind::KIND_RPC,
    }
}

/// The kind a `bones.sdk.v1.PageFailure` names; `None` for a kind this core
/// does not know, so no page is claimed for it.
fn page_kind_of(kind: buffa::EnumValue<pb::page_failure::Kind>) -> Option<PageKind> {
    use pb::page_failure::Kind;
    match kind.as_known()? {
        Kind::KIND_CURSOR_INVALID => Some(PageKind::CursorInvalid),
        Kind::KIND_CURSOR_EXPIRED => Some(PageKind::CursorExpired),
        Kind::KIND_CURSOR_QUERY_MISMATCH => Some(PageKind::CursorQueryMismatch),
        Kind::KIND_RPC => Some(PageKind::Rpc),
        Kind::KIND_UNSPECIFIED => None,
    }
}

/// `failure` as the generated message; both sides are the wire form of
/// `bones.v1.ValidationFailure`.
fn violation(failure: &ValidationFailureDetail) -> Option<bones::ValidationFailure> {
    bones::ValidationFailure::decode_from_slice(&failure.encode()).ok()
}

/// The violation `wire` holds; `None` when its arguments break the bounds.
fn violation_of(wire: &bones::ValidationFailure) -> Option<ValidationFailureDetail> {
    ValidationFailureDetail::decode(&wire.encode_to_vec())
}

fn error_info(info: &ErrorInfo) -> Option<bones::ErrorInfo> {
    bones::ErrorInfo::decode_from_slice(&info.encode()).ok()
}

/// The `ErrorInfo` `wire` holds; `None` when it breaks the grammar or the
/// argument bounds.
fn error_info_of(wire: &bones::ErrorInfo) -> Option<ErrorInfo> {
    ErrorInfo::decode(&wire.encode_to_vec()).filter(ErrorInfo::is_well_formed)
}

fn plan_requirement(requirement: &PlanRequirement) -> Option<bones::PlanRequirement> {
    bones::PlanRequirement::decode_from_slice(&requirement.encode()).ok()
}

/// The `PlanRequirement` `wire` holds; `None` when its kind is unknown or its
/// names break the grammar.
fn plan_requirement_of(wire: &bones::PlanRequirement) -> Option<PlanRequirement> {
    PlanRequirement::decode(&wire.encode_to_vec()).filter(PlanRequirement::is_well_formed)
}

fn wire_stage(stage: WireStage) -> pb::wire_facts::Stage {
    use pb::wire_facts::Stage;
    match stage {
        WireStage::Dns => Stage::STAGE_DNS,
        WireStage::TcpConnect => Stage::STAGE_TCP_CONNECT,
        WireStage::TlsHandshake => Stage::STAGE_TLS_HANDSHAKE,
        WireStage::BeforeRequestWrite => Stage::STAGE_BEFORE_REQUEST_WRITE,
        WireStage::AfterRequestWrite => Stage::STAGE_AFTER_REQUEST_WRITE,
        WireStage::AfterResponseHead => Stage::STAGE_AFTER_RESPONSE_HEAD,
        WireStage::ReusedBeforeRequestWrite => Stage::STAGE_REUSED_BEFORE_REQUEST_WRITE,
        WireStage::ReusedAfterRequestWrite => Stage::STAGE_REUSED_AFTER_REQUEST_WRITE,
        WireStage::ReusedAfterResponseHead => Stage::STAGE_REUSED_AFTER_RESPONSE_HEAD,
    }
}

/// The stage `stage` names; `None` for one this core does not know.
fn wire_stage_of(stage: buffa::EnumValue<pb::wire_facts::Stage>) -> Option<WireStage> {
    use pb::wire_facts::Stage;
    match stage.as_known()? {
        Stage::STAGE_DNS => Some(WireStage::Dns),
        Stage::STAGE_TCP_CONNECT => Some(WireStage::TcpConnect),
        Stage::STAGE_TLS_HANDSHAKE => Some(WireStage::TlsHandshake),
        Stage::STAGE_BEFORE_REQUEST_WRITE => Some(WireStage::BeforeRequestWrite),
        Stage::STAGE_AFTER_REQUEST_WRITE => Some(WireStage::AfterRequestWrite),
        Stage::STAGE_AFTER_RESPONSE_HEAD => Some(WireStage::AfterResponseHead),
        Stage::STAGE_REUSED_BEFORE_REQUEST_WRITE => Some(WireStage::ReusedBeforeRequestWrite),
        Stage::STAGE_REUSED_AFTER_REQUEST_WRITE => Some(WireStage::ReusedAfterRequestWrite),
        Stage::STAGE_REUSED_AFTER_RESPONSE_HEAD => Some(WireStage::ReusedAfterResponseHead),
        Stage::STAGE_UNSPECIFIED => None,
    }
}

fn wire_error_code(code: WireErrorCode) -> pb::wire_facts::ErrorCode {
    use pb::wire_facts::ErrorCode;
    match code {
        WireErrorCode::ConnectionReset => ErrorCode::ERROR_CODE_CONNECTION_RESET,
        WireErrorCode::ConnectionRefused => ErrorCode::ERROR_CODE_CONNECTION_REFUSED,
        WireErrorCode::ConnectionAborted => ErrorCode::ERROR_CODE_CONNECTION_ABORTED,
        WireErrorCode::BrokenPipe => ErrorCode::ERROR_CODE_BROKEN_PIPE,
        WireErrorCode::TimedOut => ErrorCode::ERROR_CODE_TIMED_OUT,
        WireErrorCode::UnexpectedEof => ErrorCode::ERROR_CODE_UNEXPECTED_EOF,
        WireErrorCode::HostUnreachable => ErrorCode::ERROR_CODE_HOST_UNREACHABLE,
        WireErrorCode::NetworkUnreachable => ErrorCode::ERROR_CODE_NETWORK_UNREACHABLE,
        WireErrorCode::AddressUnavailable => ErrorCode::ERROR_CODE_ADDRESS_UNAVAILABLE,
        WireErrorCode::DnsFailed => ErrorCode::ERROR_CODE_DNS_FAILED,
        WireErrorCode::TlsAlert => ErrorCode::ERROR_CODE_TLS_ALERT,
        WireErrorCode::CertificateRefused => ErrorCode::ERROR_CODE_CERTIFICATE_REFUSED,
        WireErrorCode::Canceled => ErrorCode::ERROR_CODE_CANCELED,
        WireErrorCode::H2NoError => ErrorCode::ERROR_CODE_H2_NO_ERROR,
        WireErrorCode::H2ProtocolError => ErrorCode::ERROR_CODE_H2_PROTOCOL_ERROR,
        WireErrorCode::H2InternalError => ErrorCode::ERROR_CODE_H2_INTERNAL_ERROR,
        WireErrorCode::H2FlowControlError => ErrorCode::ERROR_CODE_H2_FLOW_CONTROL_ERROR,
        WireErrorCode::H2SettingsTimeout => ErrorCode::ERROR_CODE_H2_SETTINGS_TIMEOUT,
        WireErrorCode::H2StreamClosed => ErrorCode::ERROR_CODE_H2_STREAM_CLOSED,
        WireErrorCode::H2FrameSizeError => ErrorCode::ERROR_CODE_H2_FRAME_SIZE_ERROR,
        WireErrorCode::H2RefusedStream => ErrorCode::ERROR_CODE_H2_REFUSED_STREAM,
        WireErrorCode::H2Cancel => ErrorCode::ERROR_CODE_H2_CANCEL,
        WireErrorCode::H2CompressionError => ErrorCode::ERROR_CODE_H2_COMPRESSION_ERROR,
        WireErrorCode::H2ConnectError => ErrorCode::ERROR_CODE_H2_CONNECT_ERROR,
        WireErrorCode::H2EnhanceYourCalm => ErrorCode::ERROR_CODE_H2_ENHANCE_YOUR_CALM,
        WireErrorCode::H2InadequateSecurity => ErrorCode::ERROR_CODE_H2_INADEQUATE_SECURITY,
        WireErrorCode::H2Http11Required => ErrorCode::ERROR_CODE_H2_HTTP_1_1_REQUIRED,
        WireErrorCode::Other => ErrorCode::ERROR_CODE_OTHER,
    }
}

/// The code `code` names; `None` for the unspecified one and for one this core
/// does not know.
fn wire_error_code_of(code: buffa::EnumValue<pb::wire_facts::ErrorCode>) -> Option<WireErrorCode> {
    use pb::wire_facts::ErrorCode;
    match code.as_known()? {
        ErrorCode::ERROR_CODE_CONNECTION_RESET => Some(WireErrorCode::ConnectionReset),
        ErrorCode::ERROR_CODE_CONNECTION_REFUSED => Some(WireErrorCode::ConnectionRefused),
        ErrorCode::ERROR_CODE_CONNECTION_ABORTED => Some(WireErrorCode::ConnectionAborted),
        ErrorCode::ERROR_CODE_BROKEN_PIPE => Some(WireErrorCode::BrokenPipe),
        ErrorCode::ERROR_CODE_TIMED_OUT => Some(WireErrorCode::TimedOut),
        ErrorCode::ERROR_CODE_UNEXPECTED_EOF => Some(WireErrorCode::UnexpectedEof),
        ErrorCode::ERROR_CODE_HOST_UNREACHABLE => Some(WireErrorCode::HostUnreachable),
        ErrorCode::ERROR_CODE_NETWORK_UNREACHABLE => Some(WireErrorCode::NetworkUnreachable),
        ErrorCode::ERROR_CODE_ADDRESS_UNAVAILABLE => Some(WireErrorCode::AddressUnavailable),
        ErrorCode::ERROR_CODE_DNS_FAILED => Some(WireErrorCode::DnsFailed),
        ErrorCode::ERROR_CODE_TLS_ALERT => Some(WireErrorCode::TlsAlert),
        ErrorCode::ERROR_CODE_CERTIFICATE_REFUSED => Some(WireErrorCode::CertificateRefused),
        ErrorCode::ERROR_CODE_CANCELED => Some(WireErrorCode::Canceled),
        ErrorCode::ERROR_CODE_H2_NO_ERROR => Some(WireErrorCode::H2NoError),
        ErrorCode::ERROR_CODE_H2_PROTOCOL_ERROR => Some(WireErrorCode::H2ProtocolError),
        ErrorCode::ERROR_CODE_H2_INTERNAL_ERROR => Some(WireErrorCode::H2InternalError),
        ErrorCode::ERROR_CODE_H2_FLOW_CONTROL_ERROR => Some(WireErrorCode::H2FlowControlError),
        ErrorCode::ERROR_CODE_H2_SETTINGS_TIMEOUT => Some(WireErrorCode::H2SettingsTimeout),
        ErrorCode::ERROR_CODE_H2_STREAM_CLOSED => Some(WireErrorCode::H2StreamClosed),
        ErrorCode::ERROR_CODE_H2_FRAME_SIZE_ERROR => Some(WireErrorCode::H2FrameSizeError),
        ErrorCode::ERROR_CODE_H2_REFUSED_STREAM => Some(WireErrorCode::H2RefusedStream),
        ErrorCode::ERROR_CODE_H2_CANCEL => Some(WireErrorCode::H2Cancel),
        ErrorCode::ERROR_CODE_H2_COMPRESSION_ERROR => Some(WireErrorCode::H2CompressionError),
        ErrorCode::ERROR_CODE_H2_CONNECT_ERROR => Some(WireErrorCode::H2ConnectError),
        ErrorCode::ERROR_CODE_H2_ENHANCE_YOUR_CALM => Some(WireErrorCode::H2EnhanceYourCalm),
        ErrorCode::ERROR_CODE_H2_INADEQUATE_SECURITY => Some(WireErrorCode::H2InadequateSecurity),
        ErrorCode::ERROR_CODE_H2_HTTP_1_1_REQUIRED => Some(WireErrorCode::H2Http11Required),
        ErrorCode::ERROR_CODE_OTHER => Some(WireErrorCode::Other),
        ErrorCode::ERROR_CODE_UNSPECIFIED => None,
    }
}

fn certificate_fault(fault: CertificateFault) -> pb::wire_facts::CertificateFault {
    use pb::wire_facts::CertificateFault as Wire;
    match fault {
        CertificateFault::UnknownIssuer => Wire::CERTIFICATE_FAULT_UNKNOWN_ISSUER,
        CertificateFault::Expired => Wire::CERTIFICATE_FAULT_EXPIRED,
        CertificateFault::NotYetValid => Wire::CERTIFICATE_FAULT_NOT_YET_VALID,
        CertificateFault::NotValidForName => Wire::CERTIFICATE_FAULT_NOT_VALID_FOR_NAME,
        CertificateFault::Revoked => Wire::CERTIFICATE_FAULT_REVOKED,
        CertificateFault::BadSignature => Wire::CERTIFICATE_FAULT_BAD_SIGNATURE,
        CertificateFault::InvalidPurpose => Wire::CERTIFICATE_FAULT_INVALID_PURPOSE,
        CertificateFault::Other => Wire::CERTIFICATE_FAULT_OTHER,
    }
}

/// The fault `wire` names; the unspecified one names none.
fn certificate_fault_of(wire: pb::wire_facts::CertificateFault) -> Option<CertificateFault> {
    use pb::wire_facts::CertificateFault as Wire;
    match wire {
        Wire::CERTIFICATE_FAULT_UNKNOWN_ISSUER => Some(CertificateFault::UnknownIssuer),
        Wire::CERTIFICATE_FAULT_EXPIRED => Some(CertificateFault::Expired),
        Wire::CERTIFICATE_FAULT_NOT_YET_VALID => Some(CertificateFault::NotYetValid),
        Wire::CERTIFICATE_FAULT_NOT_VALID_FOR_NAME => Some(CertificateFault::NotValidForName),
        Wire::CERTIFICATE_FAULT_REVOKED => Some(CertificateFault::Revoked),
        Wire::CERTIFICATE_FAULT_BAD_SIGNATURE => Some(CertificateFault::BadSignature),
        Wire::CERTIFICATE_FAULT_INVALID_PURPOSE => Some(CertificateFault::InvalidPurpose),
        Wire::CERTIFICATE_FAULT_OTHER => Some(CertificateFault::Other),
        Wire::CERTIFICATE_FAULT_UNSPECIFIED => None,
    }
}

fn socket_facts(facts: &WireFacts) -> pb::WireFacts {
    pb::WireFacts {
        hop_headers: facts
            .hop_headers
            .iter()
            .map(|header| pb::HopHeader {
                name: header.name.clone(),
                value: header.value.clone(),
                ..pb::HopHeader::default()
            })
            .collect(),
        remote_address: facts.remote.map(|remote| remote.ip().to_string()),
        remote_port: facts.remote.map(|remote| u32::from(remote.port())),
        stage: wire_stage(facts.stage).into(),
        tls_version: facts.tls_version.map(|v| v.as_str().to_owned()),
        alpn: facts.alpn.clone(),
        bytes_written: facts.bytes_written,
        bytes_read: facts.bytes_read,
        error_code: wire_error_code(facts.error_code).into(),
        presented: facts
            .presented
            .as_ref()
            .map(|identity| pb::PresentedIdentity {
                spiffe_id: identity.spiffe_id.clone(),
                leaf_sha256: identity.leaf_sha256.clone(),
                not_after: Timestamp::from(identity.not_after).into(),
                ..pb::PresentedIdentity::default()
            })
            .into(),
        certificate: facts
            .certificate
            .map_or(
                pb::wire_facts::CertificateFault::CERTIFICATE_FAULT_UNSPECIFIED,
                certificate_fault,
            )
            .into(),
        ..pb::WireFacts::default()
    }
}

/// The facts `wire` holds; `None` when a member is unknown or malformed, so
/// partial facts are never handed on.
fn socket_facts_of(wire: &pb::WireFacts) -> Option<WireFacts> {
    let remote = match (&wire.remote_address, wire.remote_port) {
        (Some(address), Some(port)) => Some(SocketAddr::new(
            address.parse().ok()?,
            u16::try_from(port).ok()?,
        )),
        (None, None) => None,
        _ => return None,
    };
    let presented = match wire.presented.as_option() {
        Some(identity) => Some(presented_of(identity)?),
        None => None,
    };
    Some(WireFacts {
        hop_headers: wire
            .hop_headers
            .iter()
            .map(|header| HopHeader {
                name: header.name.clone(),
                value: header.value.clone(),
            })
            .collect(),
        remote,
        stage: wire_stage_of(wire.stage)?,
        tls_version: wire
            .tls_version
            .as_deref()
            .map(str::parse)
            .transpose()
            .ok()?,
        alpn: wire.alpn.clone(),
        bytes_written: wire.bytes_written,
        bytes_read: wire.bytes_read,
        error_code: wire_error_code_of(wire.error_code)?,
        presented,
        certificate: certificate_fault_of(wire.certificate.as_known()?),
    })
}

/// The identity `wire` names; `None` without a fingerprint of 64 lowercase hex
/// characters and an expiry.
fn presented_of(wire: &pb::PresentedIdentity) -> Option<PresentedIdentity> {
    let fingerprint = &wire.leaf_sha256;
    let hex = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    if fingerprint.len() != 64 || !fingerprint.bytes().all(hex) {
        return None;
    }
    Some(PresentedIdentity {
        spiffe_id: wire.spiffe_id.clone(),
        leaf_sha256: fingerprint.clone(),
        not_after: SystemTime::try_from(wire.not_after.as_option()?.clone()).ok()?,
    })
}

fn call_error(error: &Error) -> pb::CallError {
    pb::CallError {
        code: error.code.clone(),
        emitter: error.emitter.clone(),
        platform: error.platform.clone(),
        connect_code: error.connect_code.as_wire().to_owned(),
        message: error.message.clone(),
        args: error
            .args
            .iter()
            .map(|(name, value)| (name.clone(), arg(value)))
            .collect(),
        page: error
            .page()
            .map(|detail| pb::PageFailure {
                kind: page_kind(detail.kind).into(),
                delivered_pages: detail.delivered_pages,
                delivered_items: detail.delivered_items,
                ..pb::PageFailure::default()
            })
            .into(),
        retry_after: error.retry_after().map(ProtoDuration::from).into(),
        violations: error.violations().iter().filter_map(violation).collect(),
        wire: error.wire().map(socket_facts).into(),
        infos: error.error_infos().iter().filter_map(error_info).collect(),
        // An empty message stands for a requirement that could not be read.
        plan_requirement: error
            .plan_refused()
            .then(|| {
                error
                    .plan_requirement()
                    .and_then(plan_requirement)
                    .unwrap_or_default()
            })
            .into(),
        ..pb::CallError::default()
    }
}

/// The `bones.sdk.v1.CallError` bytes of `error`: the only value an export
/// rejects with and the only failure a handle delivers.
#[must_use]
pub fn encode_call_error(error: &Error) -> Vec<u8> {
    call_error(error).encode_to_vec()
}

/// [`encode_call_error`] for a boundary that hands its host no socket facts:
/// nothing of the failed attempt's connection crosses.
#[must_use]
pub fn encode_unaddressed_call_error(error: &Error) -> Vec<u8> {
    let mut message = call_error(error);
    message.wire = None.into();
    message.encode_to_vec()
}

/// The error a `bones.sdk.v1.CallError` carries: the identity and arguments a
/// message is rendered from, the page a failed list had reached, the wait a
/// throttle named, the violations and `ErrorInfo` details of a refusal and the
/// socket facts of the failed attempt. The inverse of [`encode_call_error`].
///
/// # Errors
/// `invalid_argument` when `bytes` is not the encoding of a `CallError`.
pub fn decode_call_error(bytes: &[u8]) -> Result<Error, Error> {
    pb::CallError::decode_from_slice(bytes)
        .map(|wire| error_of(&wire))
        .map_err(|error| Error::invalid_argument(format!("the error does not decode: {error}")))
}

fn error_of(wire: &pb::CallError) -> Error {
    use bones::error_arg::Value;
    let args = wire
        .args
        .iter()
        .filter_map(|(name, arg)| {
            let value = match arg.value.as_ref()? {
                Value::String(text) => Arg::String(text.clone()),
                Value::Int64(n) => Arg::Int64(*n),
                Value::Double(x) => Arg::Double(*x),
                Value::Timestamp(at) => Arg::Timestamp {
                    seconds: at.seconds,
                    nanos: at.nanos,
                },
            };
            Some((name.clone(), value))
        })
        .collect();
    let mut error = Error::emitted(
        &wire.emitter,
        &wire.code,
        &wire.platform,
        wire.message.clone(),
        args,
    );
    if let Ok(code) = wire.connect_code.parse() {
        error.connect_code = code;
    }
    if let Some((failure, kind)) = wire
        .page
        .as_option()
        .and_then(|failure| Some((failure, page_kind_of(failure.kind)?)))
    {
        error = error.on_page(kind, failure.delivered_pages, failure.delivered_items);
    }
    if let Some(wait) = wire
        .retry_after
        .as_option()
        .and_then(|wait| Duration::try_from(wait.clone()).ok())
    {
        error = error.with_retry_after(wait);
    }
    if let Some(requirement) = wire.plan_requirement.as_option() {
        error = error.with_plan_refusal(plan_requirement_of(requirement));
    }
    error
        .with_violations(wire.violations.iter().filter_map(violation_of).collect())
        .with_error_infos(
            wire.infos
                .iter()
                .take(MAX_ERROR_INFOS)
                .filter_map(error_info_of)
                .collect(),
        )
        .with_wire(wire.wire.as_option().and_then(socket_facts_of))
}

/// What `wire`, the refusal a host's credential source answered, says under
/// `code`. The page and the socket facts are not read: nothing was sent.
fn refusal_of(wire: &pb::CallError, code: ErrorCode) -> ConnectError {
    let said = error_of(wire);
    let mut infos = said.error_infos().to_vec();
    // A host that states the identity alone: it travels as an `ErrorInfo`.
    if wire.infos.is_empty() && (!wire.emitter.is_empty() || wire.code != wire.platform) {
        infos.extend(error_info_of(&bones::ErrorInfo {
            code: wire.code.clone(),
            emitter: wire.emitter.clone(),
            args: wire.args.clone(),
            ..bones::ErrorInfo::default()
        }));
    }
    let mut refusal = ConnectError::new(code, wire.message.clone());
    refusal
        .details
        .extend(infos.iter().map(ErrorInfo::to_detail));
    refusal.details.extend(
        said.violations()
            .iter()
            .filter_map(|violation| violation.to_detail().ok()),
    );
    if let Some(wait) = said.retry_after() {
        refusal.details.push(RetryInfo::new(wait).to_detail());
    }
    // One that could not be read still keeps the refusal from a retry.
    if said.plan_refused() {
        refusal.details.push(said.plan_requirement().map_or_else(
            || ErrorDetail {
                type_url: PLAN_REQUIREMENT_TYPE.to_owned(),
                value: None,
                debug: None,
            },
            PlanRequirement::to_detail,
        ));
    }
    refusal
}

fn total(total: Total) -> bones::Total {
    use bones::total::Kind;
    bones::Total {
        value: total.value,
        kind: match total.kind {
            TotalKind::Estimate => Kind::KIND_ESTIMATE,
            TotalKind::Exact => Kind::KIND_EXACT,
        }
        .into(),
        ..bones::Total::default()
    }
}

/// The `bones.sdk.v1.Page` bytes of `page`; `encode_item` writes one item as
/// its message.
#[must_use]
pub fn encode_page<T>(page: &Page<T>, encode_item: impl Fn(&T) -> Vec<u8>) -> Vec<u8> {
    pb::Page {
        items: page.items.iter().map(encode_item).collect(),
        revision: page.revision.clone(),
        from_cache: page.from_cache,
        has_next: page.has_next,
        total: page.total.map(total).into(),
        ..pb::Page::default()
    }
    .encode_to_vec()
}

/// The `bones.sdk.v1.BatchChunk` bytes of `results`, one outcome per
/// requested id in request order; `encode_item` writes one item as its
/// message.
#[must_use]
pub fn encode_batch_chunk<T>(
    results: &[Result<T, Error>],
    encode_item: impl Fn(&T) -> Vec<u8>,
) -> Vec<u8> {
    use pb::batch_result::Outcome;
    pb::BatchChunk {
        results: results
            .iter()
            .map(|result| pb::BatchResult {
                outcome: Some(match result {
                    Ok(item) => Outcome::Item(encode_item(item)),
                    Err(error) => Outcome::Error(Box::new(call_error(error))),
                }),
                ..pb::BatchResult::default()
            })
            .collect(),
        ..pb::BatchChunk::default()
    }
    .encode_to_vec()
}

/// The page a `bones.sdk.v1.Page` carries; `decode_item` reads one item from
/// its message. The inverse of [`encode_page`].
///
/// # Errors
/// `invalid_argument` when `bytes` is not the encoding of a `Page`, when the
/// total names no kind, or the refusal of `decode_item`.
pub fn decode_page<T>(
    bytes: &[u8],
    decode_item: impl Fn(&[u8]) -> Result<T, Error>,
) -> Result<Page<T>, Error> {
    use bones::total::Kind;
    let wire = pb::Page::decode_from_slice(bytes)
        .map_err(|error| Error::invalid_argument(format!("the page does not decode: {error}")))?;
    let items = wire
        .items
        .iter()
        .map(|item| decode_item(item))
        .collect::<Result<Vec<T>, Error>>()?;
    let total = wire
        .total
        .into_option()
        .map(|total| match total.kind.as_known() {
            Some(Kind::KIND_ESTIMATE) => Ok((total.value, TotalKind::Estimate)),
            Some(Kind::KIND_EXACT) => Ok((total.value, TotalKind::Exact)),
            _ => Err(Error::invalid_argument(
                "the total of the page names no kind",
            )),
        })
        .transpose()?
        .map(|(value, kind)| Total { value, kind });
    Ok(Page {
        from_cache: wire.from_cache,
        has_next: wire.has_next,
        items: items.into(),
        revision: wire.revision,
        total,
    })
}

/// The per-id outcomes a `bones.sdk.v1.BatchChunk` carries, in request order;
/// `decode_item` reads one item from its message. The inverse of
/// [`encode_batch_chunk`].
///
/// # Errors
/// `invalid_argument` when `bytes` is not the encoding of a `BatchChunk` or a
/// result carries no outcome.
pub fn decode_batch_chunk<T>(
    bytes: &[u8],
    decode_item: impl Fn(&[u8]) -> Result<T, Error>,
) -> Result<Vec<Result<T, Error>>, Error> {
    use pb::batch_result::Outcome;
    let wire = pb::BatchChunk::decode_from_slice(bytes).map_err(|error| {
        Error::invalid_argument(format!("the batch chunk does not decode: {error}"))
    })?;
    wire.results
        .into_iter()
        .map(|result| match result.outcome {
            Some(Outcome::Item(item)) => Ok(decode_item(&item)),
            Some(Outcome::Error(error)) => Ok(Err(error_of(&error))),
            None => Err(Error::invalid_argument("a batch result carries no outcome")),
        })
        .collect()
}

/// The `bones.sdk.v1.BuildInfo` bytes of a core named `name` at `version`,
/// stamped with the boundary version it speaks.
#[must_use]
pub fn encode_build_info(name: &str, version: &str) -> Vec<u8> {
    pb::BuildInfo {
        name: name.to_owned(),
        version: version.to_owned(),
        boundary: BOUNDARY,
        ..pb::BuildInfo::default()
    }
    .encode_to_vec()
}

pub use host::{
    credential_answer, credential_read, credential_refusal, span_end, span_start, span_started,
};

/// The `bones.sdk.v1.FormatResult` bytes of an error's message in a locale:
/// `text` with an optional `hint`.
#[must_use]
pub fn encode_format_text(text: &str, hint: Option<&str>) -> Vec<u8> {
    use pb::format_result::{Formatted, Outcome};
    pb::FormatResult {
        outcome: Some(Outcome::Formatted(Box::new(Formatted {
            text: text.to_owned(),
            hint: hint.map(str::to_owned),
            ..Formatted::default()
        }))),
        ..pb::FormatResult::default()
    }
    .encode_to_vec()
}

/// The `bones.sdk.v1.FormatResult` bytes of a message that was refused by
/// `rule`.
#[must_use]
pub fn encode_format_refused(rule: &str) -> Vec<u8> {
    use pb::format_result::Outcome;
    pb::FormatResult {
        outcome: Some(Outcome::RefusedRule(rule.to_owned())),
        ..pb::FormatResult::default()
    }
    .encode_to_vec()
}

/// What the core says to the host and what the host answers: spans and the
/// credential.
mod host {
    use std::time::{Duration, UNIX_EPOCH};

    use api_bones_batch::{Credential, Identity, source_refusal};
    use buffa::Message as _;
    use buffa_types::google::protobuf::Timestamp;
    use connectrpc::ConnectError;
    use serde_json::Value;

    use super::pb;
    use crate::error::Error;
    use crate::span::{Attributes, SpanEnd, SpanKind, SpanStart, SpanStarted, SpanStatus};

    /// A Unix-epoch millisecond count as a timestamp; a count that is not a
    /// finite, non-negative instant is the epoch.
    ///
    /// Generic over the field's container: the generated messages hold the
    /// timestamp inline, a plain `MessageField<Timestamp>` boxes it.
    pub(super) fn timestamp<F: From<Option<Timestamp>>>(ms: f64) -> F {
        Some(
            Duration::try_from_secs_f64(ms / 1000.0)
                .ok()
                .and_then(|elapsed| UNIX_EPOCH.checked_add(elapsed))
                .map(Timestamp::from)
                .unwrap_or_default(),
        )
        .into()
    }

    /// A span attribute as the boundary carries it: a number keeps its kind;
    /// a value that is not a scalar crosses as its JSON text.
    pub(super) fn attribute(value: &Value) -> pb::AttributeValue {
        use pb::attribute_value::Value as Wire;
        let wire = match value {
            Value::String(text) => Wire::String(text.clone()),
            Value::Bool(flag) => Wire::Bool(*flag),
            Value::Number(number) => number.as_i64().map_or_else(
                || Wire::Double(number.as_f64().unwrap_or_default()),
                Wire::Int64,
            ),
            other => Wire::String(other.to_string()),
        };
        pb::AttributeValue {
            value: Some(wire),
            ..pb::AttributeValue::default()
        }
    }

    /// The attributes as the map the generated message holds, whatever hasher
    /// that map uses.
    fn attributes<M: FromIterator<(String, pb::AttributeValue)>>(attributes: &Attributes) -> M {
        attributes
            .iter()
            .map(|(name, value)| (name.clone(), attribute(value)))
            .collect()
    }

    /// The `bones.sdk.v1.SpanStart` bytes of `span`.
    #[must_use]
    pub fn span_start(span: &SpanStart) -> Vec<u8> {
        use pb::span_start::Kind;
        pb::SpanStart {
            name: span.name.clone(),
            start_time: timestamp(span.start_time_ms),
            kind: match span.kind {
                SpanKind::Client => Kind::KIND_CLIENT,
                SpanKind::Internal => Kind::KIND_INTERNAL,
            }
            .into(),
            parent: span.parent.clone(),
            tracestate: span.tracestate.clone(),
            attributes: attributes(&span.attributes),
            ..pb::SpanStart::default()
        }
        .encode_to_vec()
    }

    /// The `bones.sdk.v1.SpanEnd` bytes of `end`.
    #[must_use]
    pub fn span_end(end: &SpanEnd) -> Vec<u8> {
        use pb::span_end::Status;
        pb::SpanEnd {
            traceparent: end.traceparent.clone(),
            end_time: timestamp(end.end_time_ms),
            status: match end.status {
                SpanStatus::Ok => Status::STATUS_OK,
                SpanStatus::Error => Status::STATUS_ERROR,
                SpanStatus::Unset => Status::STATUS_UNSET,
            }
            .into(),
            error: end.error.clone(),
            attributes: attributes(&end.attributes),
            ..pb::SpanEnd::default()
        }
        .encode_to_vec()
    }

    /// What a host's sink answered when a span started; `None` when the bytes
    /// are not a `bones.sdk.v1.SpanStarted`.
    #[must_use]
    pub fn span_started(bytes: &[u8]) -> Option<SpanStarted> {
        let answer = pb::SpanStarted::decode_from_slice(bytes).ok()?;
        Some(SpanStarted {
            traceparent: answer.traceparent,
            recording: answer.recording,
        })
    }

    /// What a credential object of the core answers a host that asks it, as
    /// the bytes of a `bones.sdk.v1.CredentialAnswer`.
    ///
    /// # Errors
    /// `failed_precondition` when a header value is not text.
    pub fn credential_answer(credential: &Credential) -> Result<Vec<u8>, ConnectError> {
        use pb::credential_answer::Answer;
        let mut answered = pb::Credential {
            subject: credential.identity.subject.clone(),
            org: credential.identity.org.clone(),
            ..pb::Credential::default()
        };
        for (name, value) in &credential.headers {
            let value = std::str::from_utf8(value).map_err(|_| {
                crate::error::sdk_refusal(format!("the credential's header `{name}` is not text"))
            })?;
            answered.headers.insert(name.clone(), value.to_owned());
        }
        Ok(pb::CredentialAnswer {
            answer: Some(Answer::Credential(Box::new(answered))),
            ..pb::CredentialAnswer::default()
        }
        .encode_to_vec())
    }

    /// What a credential object of the core answers a host that asks it and
    /// whose source marked its refusal, as the bytes of a
    /// `bones.sdk.v1.CredentialAnswer`.
    #[must_use]
    pub fn credential_refusal(refusal: &Error) -> Vec<u8> {
        use pb::credential_answer::Answer;
        pb::CredentialAnswer {
            answer: Some(Answer::Refusal(Box::new(super::call_error(refusal)))),
            ..pb::CredentialAnswer::default()
        }
        .encode_to_vec()
    }

    /// What a host answered when the core asked for its credential.
    ///
    /// # Errors
    /// `failed_precondition` when the bytes are not a
    /// `bones.sdk.v1.CredentialAnswer` or the answer names no
    /// credential: nothing is sent as an unknown caller. A refusal answer is
    /// its refusal, marked with `source_refusal`.
    pub fn credential_read(bytes: &[u8]) -> Result<Credential, ConnectError> {
        use pb::credential_answer::Answer;
        let answer = pb::CredentialAnswer::decode_from_slice(bytes).map_err(|error| {
            crate::error::sdk_refusal(format!(
                "the host's credential answer is not a CredentialAnswer: {error}"
            ))
        })?;
        match answer.answer {
            Some(Answer::Credential(credential)) => {
                let mut headers: Vec<_> = credential
                    .headers
                    .iter()
                    .map(|(name, value)| (name.to_ascii_lowercase(), value.as_bytes().to_vec()))
                    .collect();
                headers.sort();
                Ok(Credential {
                    identity: Identity {
                        subject: credential.subject,
                        org: credential.org,
                    },
                    headers,
                })
            }
            Some(Answer::Refusal(refusal)) => Err(refusal
                .connect_code
                .parse::<connectrpc::ErrorCode>()
                .map_or_else(
                    |()| {
                        crate::error::sdk_refusal(
                            "the host's credential refusal names no Connect code",
                        )
                    },
                    |code| source_refusal(super::refusal_of(&refusal, code)),
                )),
            None => Err(crate::error::sdk_refusal(
                "the host's credential answer names no credential",
            )),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    #[test]
    fn what_a_credential_object_answers_reads_back_as_the_credential() {
        let credential = api_bones_batch::Credential {
            identity: api_bones_batch::Identity {
                subject: "ada".to_owned(),
                org: "acme".to_owned(),
            },
            headers: vec![("authorization".to_owned(), b"Bearer t".to_vec())],
        };
        let bytes = credential_answer(&credential).expect("an answer");
        let read = credential_read(&bytes).expect("a credential");
        assert_eq!(read.identity.subject, "ada");
        assert_eq!(read.identity.org, "acme");
        assert_eq!(read.headers, credential.headers);
        let binary = api_bones_batch::Credential {
            headers: vec![("authorization".to_owned(), vec![0xff])],
            ..credential
        };
        let error = credential_answer(&binary).expect_err("a header that is not text");
        assert_eq!(error.code, connectrpc::ErrorCode::FailedPrecondition);
    }

    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use api_bones::connect::ConnectCode;
    use buffa::MessageField;
    use connectrpc::{ConnectError, ErrorCode};
    use serde_json::json;

    use super::host::{attribute, timestamp};
    use super::*;
    use crate::span::{Attributes, SpanEnd, SpanKind, SpanStart, SpanStarted, SpanStatus};

    fn decode<M: buffa::Message>(bytes: &[u8]) -> M {
        M::decode_from_slice(bytes).expect("the bytes decode")
    }

    fn page(items: Vec<u32>, total: Option<Total>) -> Page<u32> {
        Page {
            from_cache: true,
            has_next: true,
            items: Arc::from(items),
            revision: "rev-1".to_owned(),
            total,
        }
    }

    /// `error` carrying one argument of each kind a call error names.
    fn with_every_kind_of_argument(mut error: Error) -> Error {
        error.args.insert("name".to_owned(), Arg::from("a"));
        error.args.insert("n".to_owned(), Arg::from(7_i64));
        error.args.insert("x".to_owned(), Arg::from(1.5));
        error.args.insert(
            "at".to_owned(),
            Arg::from(UNIX_EPOCH + Duration::new(10, 5)),
        );
        error
    }

    #[test]
    fn a_call_error_decodes_to_the_identity_and_arguments_it_was_encoded_from() {
        let error = with_every_kind_of_argument(Error::emitted(
            "pay",
            "GRANT_MISSING",
            "FORBIDDEN",
            "no grant",
            std::collections::BTreeMap::new(),
        ));
        let back = decode_call_error(&encode_call_error(&error)).expect("decodes");
        assert_eq!(back, error);
    }

    #[test]
    fn a_call_error_with_an_unknown_connect_code_keeps_the_platform_mapping_and_an_empty_argument_is_dropped()
     {
        let wire = pb::CallError {
            platform: "RESOURCE_NOT_FOUND".to_owned(),
            connect_code: "bogus".to_owned(),
            args: [("empty".to_owned(), bones::ErrorArg::default())]
                .into_iter()
                .collect(),
            ..pb::CallError::default()
        };
        let back = decode_call_error(&wire.encode_to_vec()).expect("decodes");
        assert_eq!(back.connect_code, ConnectCode::NotFound);
        assert!(back.args.is_empty());
    }

    #[test]
    fn a_call_error_keeps_the_page_it_failed_on_and_the_wait_it_names() {
        for kind in [
            PageKind::CursorInvalid,
            PageKind::CursorExpired,
            PageKind::CursorQueryMismatch,
            PageKind::Rpc,
        ] {
            let error = Error::local(ConnectCode::Unavailable, "GONE", "SERVICE_UNAVAILABLE", "x")
                .on_page(kind, 3, 90)
                .with_retry_after(Duration::new(6, 500));
            let back = decode_call_error(&encode_call_error(&error)).expect("decodes");
            assert_eq!(back.page(), error.page());
            assert_eq!(back.retry_after(), Some(Duration::new(6, 500)));
        }
        let plain = Error::local(ConnectCode::NotFound, "GONE", "NOT_FOUND", "x");
        let back = decode_call_error(&encode_call_error(&plain)).expect("decodes");
        assert_eq!(back.page(), None);
        assert_eq!(back.retry_after(), None);
    }

    #[test]
    fn a_page_of_no_known_kind_and_a_negative_wait_are_not_read_back() {
        for kind in [
            buffa::EnumValue::Known(pb::page_failure::Kind::KIND_UNSPECIFIED),
            buffa::EnumValue::Unknown(99),
        ] {
            let wire = pb::CallError {
                page: MessageField::some(pb::PageFailure {
                    kind,
                    delivered_pages: 1,
                    delivered_items: 2,
                    ..pb::PageFailure::default()
                }),
                retry_after: MessageField::some(ProtoDuration {
                    seconds: -1,
                    ..ProtoDuration::default()
                }),
                ..pb::CallError::default()
            };
            let back = decode_call_error(&wire.encode_to_vec()).expect("decodes");
            assert_eq!(back.page(), None);
            assert_eq!(back.retry_after(), None);
        }
    }

    #[test]
    fn a_call_error_keeps_the_plan_requirement_of_a_refusal() {
        for requirement in [
            PlanRequirement::not_included("scheduling", "custom_domain"),
            PlanRequirement::limit_reached("scheduling", "seats", 0, 0),
        ] {
            let refusal =
                ConnectError::new(requirement.code(), "short").with_detail(requirement.to_detail());
            let error = Error::from(refusal);
            let back = decode_call_error(&encode_call_error(&error)).expect("decodes");
            assert_eq!(back.plan_requirement(), Some(&requirement));
            assert!(!back.retryable());
        }
        let plain = Error::local(ConnectCode::NotFound, "GONE", "NOT_FOUND", "x");
        let back = decode_call_error(&encode_call_error(&plain)).expect("decodes");
        assert_eq!(back.plan_requirement(), None);
    }

    #[test]
    fn a_malformed_plan_requirement_is_not_read_back_nor_retried() {
        let nameless = PlanRequirement::limit_reached("", "seats", 5, 5);
        for wire_requirement in [
            bones::PlanRequirement::decode_from_slice(&nameless.encode()).expect("decodes"),
            bones::PlanRequirement::default(),
        ] {
            let wire = pb::CallError {
                connect_code: "resource_exhausted".to_owned(),
                plan_requirement: MessageField::some(wire_requirement),
                ..pb::CallError::default()
            };
            let back = decode_call_error(&wire.encode_to_vec()).expect("decodes");
            assert_eq!(back.plan_requirement(), None);
            assert!(!back.retryable());
            let again = decode_call_error(&encode_call_error(&back)).expect("decodes");
            assert_eq!(again.plan_requirement(), None);
            assert!(!again.retryable());
        }
    }

    #[test]
    fn a_call_error_keeps_each_violation_of_the_refusal_in_order() {
        let first = ValidationFailureDetail {
            field: "/name".to_owned(),
            message: "too short".to_owned(),
            rule: "min_length".to_owned(),
            ..ValidationFailureDetail::default()
        }
        .with_arg("min", 3_i64)
        .expect("in bounds");
        let second = ValidationFailureDetail {
            field: "/parts/0".to_owned(),
            rule: "format".to_owned(),
            ..ValidationFailureDetail::default()
        };
        let mut refusal = ConnectError::new(ErrorCode::InvalidArgument, "bad");
        refusal.details.push(first.to_detail().expect("attaches"));
        refusal.details.push(second.to_detail().expect("attaches"));
        let error = Error::from(refusal);
        assert_eq!(error.violations(), [first, second]);
        let back = decode_call_error(&encode_call_error(&error)).expect("decodes");
        assert_eq!(back.violations(), error.violations());
        let plain = Error::local(ConnectCode::NotFound, "GONE", "NOT_FOUND", "x");
        let back = decode_call_error(&encode_call_error(&plain)).expect("decodes");
        assert_eq!(back.violations(), []);
    }

    #[test]
    fn every_error_info_of_a_refusal_crosses_in_detail_order() {
        let first = ErrorInfo::from_code("GRANT_MISSING")
            .with_arg("n", 5_i64)
            .expect("in bounds");
        let second = ErrorInfo::from_code("QUOTA_SPENT");
        let mut refusal = ConnectError::new(ErrorCode::PermissionDenied, "no");
        refusal.details.push(first.to_detail());
        refusal.details.push(second.to_detail());
        let error = Error::from(refusal);
        assert_eq!(error.error_infos(), [first, second]);
        assert_eq!(error.code, "GRANT_MISSING");
        let back = decode_call_error(&encode_call_error(&error)).expect("decodes");
        assert_eq!(back.error_infos(), error.error_infos());
        let plain = Error::local(ConnectCode::NotFound, "GONE", "NOT_FOUND", "x");
        let back = decode_call_error(&encode_call_error(&plain)).expect("decodes");
        assert_eq!(back.error_infos(), []);
    }

    #[test]
    fn a_decoded_call_error_keeps_only_bounded_well_formed_infos() {
        let named = |code: &str| bones::ErrorInfo {
            code: code.to_owned(),
            ..bones::ErrorInfo::default()
        };
        let wire = pb::CallError {
            infos: ["bad", "A", "B", "C", "D", "E"].map(named).into(),
            ..pb::CallError::default()
        };
        let back = decode_call_error(&wire.encode_to_vec()).expect("decodes");
        let codes: Vec<_> = back.error_infos().iter().map(|info| &info.code).collect();
        assert_eq!(codes, ["A", "B", "C"]);
    }

    fn every_fact(stage: WireStage, remote: &str) -> WireFacts {
        WireFacts {
            remote: Some(remote.parse().expect("an address")),
            stage,
            tls_version: Some("TLSv1.3".parse().expect("a version")),
            alpn: Some("h2".to_owned()),
            bytes_written: Some(7),
            bytes_read: Some(0),
            error_code: WireErrorCode::ConnectionReset,
            presented: Some(PresentedIdentity {
                spiffe_id: Some("spiffe://brefwiz.test/svc/caller".to_owned()),
                leaf_sha256: "0a".repeat(32),
                not_after: UNIX_EPOCH + Duration::new(1_900_000_000, 0),
            }),
            certificate: None,
            hop_headers: vec![HopHeader {
                name: "via".to_owned(),
                value: "1.1 edge".to_owned(),
            }],
        }
    }

    fn failed_with(facts: WireFacts) -> Error {
        Error::local(ConnectCode::Unavailable, "GONE", "SERVICE_UNAVAILABLE", "x")
            .with_wire(Some(facts))
    }

    #[test]
    fn a_call_error_keeps_the_socket_facts_of_every_stage() {
        for stage in [
            WireStage::Dns,
            WireStage::TcpConnect,
            WireStage::TlsHandshake,
            WireStage::BeforeRequestWrite,
            WireStage::AfterRequestWrite,
            WireStage::AfterResponseHead,
            WireStage::ReusedBeforeRequestWrite,
            WireStage::ReusedAfterRequestWrite,
            WireStage::ReusedAfterResponseHead,
        ] {
            let error = failed_with(every_fact(stage, "192.0.2.7:443"));
            let back = decode_call_error(&encode_call_error(&error)).expect("decodes");
            assert_eq!(back.wire(), error.wire(), "{stage:?}");
        }
        let bare = WireFacts {
            remote: None,
            tls_version: None,
            alpn: None,
            bytes_written: None,
            bytes_read: None,
            presented: None,
            ..every_fact(WireStage::Dns, "192.0.2.7:443")
        };
        let back = decode_call_error(&encode_call_error(&failed_with(bare.clone())));
        assert_eq!(back.expect("decodes").wire(), Some(&bare));
    }

    #[test]
    fn a_call_error_keeps_every_certificate_fault() {
        for name in [
            "unknown_issuer",
            "expired",
            "not_yet_valid",
            "not_valid_for_name",
            "revoked",
            "bad_signature",
            "invalid_purpose",
            "other",
        ] {
            let error = failed_with(WireFacts {
                error_code: WireErrorCode::CertificateRefused,
                certificate: Some(name.parse().expect("a fault")),
                ..every_fact(WireStage::TlsHandshake, "192.0.2.7:443")
            });
            let back = decode_call_error(&encode_call_error(&error)).expect("decodes");
            assert_eq!(back.wire(), error.wire(), "{name}");
        }
    }

    #[test]
    fn an_ipv6_peer_crosses_without_brackets_and_a_leaf_without_a_spiffe_id() {
        let mut facts = every_fact(WireStage::TlsHandshake, "[2001:db8::7]:8443");
        facts.presented.as_mut().expect("presented").spiffe_id = None;
        let error = failed_with(facts);
        let wire: pb::CallError = decode(&encode_call_error(&error));
        let sent = wire.wire.as_option().expect("the facts cross");
        assert_eq!(sent.remote_address.as_deref(), Some("2001:db8::7"));
        assert_eq!(sent.remote_port, Some(8443));
        let back = decode_call_error(&wire.encode_to_vec()).expect("decodes");
        assert_eq!(back.wire(), error.wire());
    }

    #[test]
    fn an_unaddressed_call_error_carries_no_socket_facts() {
        let error = failed_with(every_fact(WireStage::TcpConnect, "192.0.2.10:8443"));
        let bytes = encode_unaddressed_call_error(&error);
        let wire: pb::CallError = decode(&bytes);
        assert!(wire.wire.as_option().is_none());
        let back = decode_call_error(&bytes).expect("decodes");
        assert_eq!(back.wire(), None);
        assert_eq!(back.code, error.code);

        let bare = Error::canceled();
        assert_eq!(
            encode_unaddressed_call_error(&bare),
            encode_call_error(&bare)
        );
    }

    #[test]
    fn the_error_code_vocabulary_of_the_proto_is_the_cores() {
        use buffa::Enumeration as _;
        let mut codes = std::collections::HashSet::new();
        for proto in (1..).map_while(pb::wire_facts::ErrorCode::from_i32) {
            let code = wire_error_code_of(proto.into())
                .unwrap_or_else(|| panic!("{}", proto.proto_name()));
            assert_eq!(wire_error_code(code), proto);
            let name = proto.proto_name().trim_start_matches("ERROR_CODE_");
            assert_eq!(code.as_str(), name.to_ascii_lowercase());
            assert!(codes.insert(code.as_str()), "{code:?}");
        }
        assert_eq!(codes.len(), 28);
        let unspecified = pb::wire_facts::ErrorCode::ERROR_CODE_UNSPECIFIED;
        assert_eq!(wire_error_code_of(unspecified.into()), None);
    }

    #[test]
    fn facts_with_one_unreadable_member_are_dropped_whole() {
        let error = failed_with(every_fact(WireStage::Dns, "192.0.2.7:443"));
        let sent = socket_facts(error.wire().expect("facts"));
        let identity = sent.presented.as_option().expect("presented").clone();
        let with_identity = |identity: pb::PresentedIdentity| pb::WireFacts {
            presented: identity.into(),
            ..sent.clone()
        };
        let unreadable = [
            pb::WireFacts {
                stage: pb::wire_facts::Stage::STAGE_UNSPECIFIED.into(),
                ..sent.clone()
            },
            pb::WireFacts {
                stage: buffa::EnumValue::Unknown(99),
                ..sent.clone()
            },
            pb::WireFacts {
                error_code: pb::wire_facts::ErrorCode::ERROR_CODE_UNSPECIFIED.into(),
                ..sent.clone()
            },
            pb::WireFacts {
                error_code: buffa::EnumValue::Unknown(99),
                ..sent.clone()
            },
            pb::WireFacts {
                tls_version: Some("TLSv1.1".to_owned()),
                ..sent.clone()
            },
            pb::WireFacts {
                remote_port: None,
                ..sent.clone()
            },
            pb::WireFacts {
                remote_address: None,
                ..sent.clone()
            },
            pb::WireFacts {
                remote_address: Some("peer.test".to_owned()),
                ..sent.clone()
            },
            pb::WireFacts {
                remote_port: Some(65_536),
                ..sent.clone()
            },
            with_identity(pb::PresentedIdentity {
                leaf_sha256: "0a".repeat(31),
                ..identity.clone()
            }),
            with_identity(pb::PresentedIdentity {
                leaf_sha256: "0A".repeat(32),
                ..identity.clone()
            }),
            with_identity(pb::PresentedIdentity {
                not_after: MessageField::none(),
                ..identity.clone()
            }),
        ];
        for facts in unreadable {
            assert_eq!(socket_facts_of(&facts), None, "{facts:?}");
        }
        assert_eq!(socket_facts_of(&sent).as_ref(), error.wire());
    }

    #[test]
    fn bytes_that_are_no_call_error_are_refused() {
        let error = decode_call_error(&[0x0a]).expect_err("truncated");
        assert!(error.message.contains("does not decode"), "{error}");
    }

    #[test]
    fn a_call_error_crosses_with_every_member_of_the_error() {
        let error = with_every_kind_of_argument(
            Error::local(ConnectCode::NotFound, "WIDGET_MISSING", "NOT_FOUND", "gone").on_page(
                PageKind::CursorExpired,
                2,
                40,
            ),
        );
        let wire: pb::CallError = decode(&encode_call_error(&error));
        assert_eq!(wire.code, "WIDGET_MISSING");
        assert_eq!(wire.emitter, error.emitter);
        assert_eq!(wire.platform, "NOT_FOUND");
        assert_eq!(wire.connect_code, "not_found");
        assert_eq!(wire.message, "gone");
        assert_eq!(wire.args.len(), 4);
        assert_eq!(
            wire.args["name"].value,
            Some(bones::error_arg::Value::String("a".to_owned()))
        );
        assert_eq!(
            wire.args["n"].value,
            Some(bones::error_arg::Value::Int64(7))
        );
        assert_eq!(
            wire.args["x"].value,
            Some(bones::error_arg::Value::Double(1.5))
        );
        let Some(bones::error_arg::Value::Timestamp(at)) = &wire.args["at"].value else {
            panic!("the timestamp argument keeps its kind");
        };
        assert_eq!((at.seconds, at.nanos), (10, 5));
        let page = wire.page.as_option().expect("a failed list names its page");
        assert_eq!(page.kind, pb::page_failure::Kind::KIND_CURSOR_EXPIRED);
        assert_eq!((page.delivered_pages, page.delivered_items), (2, 40));
        assert!(wire.retry_after.is_unset());
    }

    #[test]
    fn a_call_error_carries_the_wait_the_server_named_and_no_page_otherwise() {
        let mut error = Error::handle_busy();
        assert!(
            decode::<pb::CallError>(&encode_call_error(&error))
                .page
                .is_unset()
        );
        error = Error::from(
            ConnectError::resource_exhausted("slow down").with_headers(retry_after_headers("3")),
        );
        let wire: pb::CallError = decode(&encode_call_error(&error));
        let wait = wire.retry_after.as_option().expect("the wait crosses");
        assert_eq!((wait.seconds, wait.nanos), (3, 0));
        assert_eq!(wire.connect_code, "resource_exhausted");
    }

    fn retry_after_headers(seconds: &str) -> http::HeaderMap {
        let mut headers = http::HeaderMap::new();
        headers.insert("retry-after", seconds.parse().unwrap());
        headers
    }

    #[test]
    fn every_page_kind_has_its_own_wire_kind() {
        use pb::page_failure::Kind;
        for (kind, wire) in [
            (PageKind::CursorInvalid, Kind::KIND_CURSOR_INVALID),
            (PageKind::CursorExpired, Kind::KIND_CURSOR_EXPIRED),
            (
                PageKind::CursorQueryMismatch,
                Kind::KIND_CURSOR_QUERY_MISMATCH,
            ),
            (PageKind::Rpc, Kind::KIND_RPC),
        ] {
            assert_eq!(page_kind(kind), wire);
        }
    }

    #[test]
    fn a_page_crosses_as_its_encoded_items_and_its_cache_facts() {
        let wire: pb::Page = decode(&encode_page(&page(vec![1, 2], None), |n| {
            n.to_be_bytes().to_vec()
        }));
        assert_eq!(wire.items, [vec![0, 0, 0, 1], vec![0, 0, 0, 2]]);
        assert_eq!(wire.revision, "rev-1");
        assert!(wire.from_cache);
        assert!(wire.has_next);
        assert!(wire.total.is_unset());
    }

    #[test]
    fn a_page_total_keeps_its_value_and_how_it_was_obtained() {
        use bones::total::Kind;
        for (kind, wire) in [
            (TotalKind::Estimate, Kind::KIND_ESTIMATE),
            (TotalKind::Exact, Kind::KIND_EXACT),
        ] {
            let total = Total { value: 9, kind };
            let encoded = decode::<pb::Page>(&encode_page(&page(vec![], Some(total)), |n| {
                n.to_be_bytes().to_vec()
            }));
            let got = encoded.total.as_option().expect("the total crosses");
            assert_eq!(got.value, 9);
            assert_eq!(got.kind, wire);
        }
    }

    #[test]
    fn a_batch_chunk_holds_one_outcome_per_id_in_order() {
        use pb::batch_result::Outcome;
        let results = [Ok(5_u32), Err(Error::canceled()), Ok(6)];
        let wire: pb::BatchChunk =
            decode(&encode_batch_chunk(&results, |n| n.to_be_bytes().to_vec()));
        assert_eq!(wire.results.len(), 3);
        assert_eq!(
            wire.results[0].outcome,
            Some(Outcome::Item(vec![0, 0, 0, 5]))
        );
        let Some(Outcome::Error(error)) = &wire.results[1].outcome else {
            panic!("a failed id crosses as its error");
        };
        assert_eq!(error.code, crate::CANCELED);
        assert_eq!(
            wire.results[2].outcome,
            Some(Outcome::Item(vec![0, 0, 0, 6]))
        );
    }

    #[test]
    fn the_build_info_stamps_the_boundary_version() {
        let wire: pb::BuildInfo = decode(&encode_build_info("core", "1.2.3"));
        assert_eq!(wire.name, "core");
        assert_eq!(wire.version, "1.2.3");
        assert_eq!(wire.boundary, BOUNDARY);
    }

    #[test]
    fn a_formatted_message_carries_its_text_and_hint() {
        let wire: pb::FormatResult = decode(&encode_format_text("bonjour", Some("essayez")));
        let Some(pb::format_result::Outcome::Formatted(formatted)) = wire.outcome else {
            panic!("the outcome is a formatted message");
        };
        assert_eq!(formatted.text, "bonjour");
        assert_eq!(formatted.hint.as_deref(), Some("essayez"));
        let wire: pb::FormatResult = decode(&encode_format_text("hello", None));
        let Some(pb::format_result::Outcome::Formatted(formatted)) = wire.outcome else {
            panic!("the outcome is a formatted message");
        };
        assert_eq!(formatted.hint, None);
    }

    #[test]
    fn a_refused_format_names_its_rule() {
        let wire: pb::FormatResult = decode(&encode_format_refused("locale"));
        assert!(matches!(
            wire.outcome,
            Some(pb::format_result::Outcome::RefusedRule(rule)) if rule == "locale"
        ));
    }

    #[test]
    fn a_span_start_carries_its_parent_its_kind_and_its_attributes() {
        let mut attributes = Attributes::new();
        attributes.insert("rpc.system".to_owned(), json!("connect_rpc"));
        let start = SpanStart {
            name: "pkg.Svc/Get".to_owned(),
            start_time_ms: 1500.0,
            kind: SpanKind::Client,
            parent: Some("00-parent".to_owned()),
            tracestate: Some("k=v".to_owned()),
            attributes,
        };
        let wire: pb::SpanStart = decode(&span_start(&start));
        assert_eq!(wire.name, "pkg.Svc/Get");
        let at = wire.start_time.as_option().expect("the start time crosses");
        assert_eq!((at.seconds, at.nanos), (1, 500_000_000));
        assert_eq!(wire.kind, pb::span_start::Kind::KIND_CLIENT);
        assert_eq!(wire.parent.as_deref(), Some("00-parent"));
        assert_eq!(wire.tracestate.as_deref(), Some("k=v"));
        assert_eq!(
            wire.attributes["rpc.system"].value,
            Some(pb::attribute_value::Value::String("connect_rpc".to_owned()))
        );
    }

    #[test]
    fn a_root_internal_span_start_names_no_parent() {
        let start = SpanStart {
            name: "walk".to_owned(),
            start_time_ms: 0.0,
            kind: SpanKind::Internal,
            parent: None,
            tracestate: None,
            attributes: Attributes::new(),
        };
        let wire: pb::SpanStart = decode(&span_start(&start));
        assert_eq!(wire.kind, pb::span_start::Kind::KIND_INTERNAL);
        assert_eq!(wire.parent, None);
        assert_eq!(wire.tracestate, None);
        assert!(wire.attributes.is_empty());
    }

    #[test]
    fn an_instant_that_is_not_a_finite_count_is_the_epoch() {
        for ms in [f64::NAN, f64::INFINITY, -1.0, f64::MAX] {
            let at: MessageField<Timestamp> = timestamp(ms);
            let at = at.as_option().expect("a timestamp is always set");
            assert_eq!((at.seconds, at.nanos), (0, 0), "{ms}");
        }
    }

    #[test]
    fn an_attribute_keeps_its_kind_and_a_non_scalar_crosses_as_text() {
        use pb::attribute_value::Value as Wire;
        for (value, wire) in [
            (json!("text"), Wire::String("text".to_owned())),
            (json!(true), Wire::Bool(true)),
            (json!(-3), Wire::Int64(-3)),
            (json!(u64::MAX), Wire::Double(1.844_674_407_370_955_2e19)),
            (json!(2.5), Wire::Double(2.5)),
            (json!(null), Wire::String("null".to_owned())),
            (json!([1, 2]), Wire::String("[1,2]".to_owned())),
        ] {
            assert_eq!(attribute(&value).value, Some(wire), "{value}");
        }
    }

    #[test]
    fn a_span_end_carries_its_status_its_error_and_its_attributes() {
        let mut attributes = Attributes::new();
        attributes.insert("pages".to_owned(), json!(3));
        for (status, wire) in [
            (SpanStatus::Ok, pb::span_end::Status::STATUS_OK),
            (SpanStatus::Error, pb::span_end::Status::STATUS_ERROR),
            (SpanStatus::Unset, pb::span_end::Status::STATUS_UNSET),
        ] {
            let end = SpanEnd {
                traceparent: "00-span".to_owned(),
                end_time_ms: 2000.0,
                status,
                error: Some("unavailable SERVICE_UNAVAILABLE".to_owned()),
                attributes: attributes.clone(),
            };
            let decoded: pb::SpanEnd = decode(&span_end(&end));
            assert_eq!(decoded.traceparent, "00-span");
            assert_eq!(decoded.status, wire);
            assert_eq!(
                decoded.error.as_deref(),
                Some("unavailable SERVICE_UNAVAILABLE")
            );
            let at = decoded.end_time.as_option().expect("the end time crosses");
            assert_eq!(at.seconds, 2);
            assert_eq!(
                decoded.attributes["pages"].value,
                Some(pb::attribute_value::Value::Int64(3))
            );
        }
        let ok = SpanEnd {
            traceparent: String::new(),
            end_time_ms: 1.0,
            status: SpanStatus::Ok,
            error: None,
            attributes: Attributes::new(),
        };
        let decoded: pb::SpanEnd = decode(&span_end(&ok));
        assert_eq!(decoded.error, None);
        assert!(decoded.attributes.is_empty());
    }

    #[test]
    fn a_sinks_answer_is_read_and_unreadable_bytes_are_none() {
        let recording = pb::SpanStarted {
            traceparent: "00-tp".to_owned(),
            recording: true,
            ..pb::SpanStarted::default()
        };
        assert_eq!(
            span_started(&recording.encode_to_vec()),
            Some(SpanStarted::recording("00-tp"))
        );
        assert_eq!(span_started(&[]), Some(SpanStarted::default()));
        assert_eq!(span_started(&[0xff, 0xff]), None);
    }

    fn answer(answer: Option<pb::credential_answer::Answer>) -> Vec<u8> {
        pb::CredentialAnswer {
            answer,
            ..pb::CredentialAnswer::default()
        }
        .encode_to_vec()
    }

    #[test]
    fn a_credential_answer_gives_the_identity_and_the_headers_in_name_order() {
        use pb::credential_answer::Answer;
        let credential = pb::Credential {
            subject: "user-1".to_owned(),
            org: "org-1".to_owned(),
            headers: [
                ("Brefwiz-Relayed-Credential".to_owned(), "relay".to_owned()),
                ("authorization".to_owned(), "Bearer t".to_owned()),
            ]
            .into_iter()
            .collect(),
            ..pb::Credential::default()
        };
        let credential = credential_read(&answer(Some(Answer::Credential(Box::new(credential)))))
            .expect("a credential reads");
        assert_eq!(credential.identity.subject, "user-1");
        assert_eq!(credential.identity.org, "org-1");
        assert_eq!(
            credential.headers,
            [
                ("authorization".to_owned(), b"Bearer t".to_vec()),
                ("brefwiz-relayed-credential".to_owned(), b"relay".to_vec()),
            ]
        );
    }

    #[test]
    fn an_answer_without_a_credential_or_that_is_not_an_answer_fails_closed() {
        for bytes in [answer(None), vec![0xff, 0xff]] {
            let error = credential_read(&bytes).expect_err("nothing is sent as an unknown caller");
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert!(crate::error::is_sdk_refusal(&error), "{error:?}");
        }
    }

    fn item_of(bytes: &[u8]) -> Result<u32, Error> {
        <[u8; 4]>::try_from(bytes)
            .map(u32::from_be_bytes)
            .map_err(|_| Error::invalid_argument("not an item"))
    }

    #[test]
    fn a_page_decodes_to_the_page_it_was_encoded_from() {
        let item_bytes = |item: &u32| item.to_be_bytes().to_vec();
        for total in [
            None,
            Some(Total {
                value: 9,
                kind: TotalKind::Estimate,
            }),
            Some(Total {
                value: 10,
                kind: TotalKind::Exact,
            }),
        ] {
            let sent = page(vec![1, 2, 3], total);
            let back = decode_page(&encode_page(&sent, item_bytes), item_of).expect("decodes");
            assert_eq!(&*back.items, &[1, 2, 3]);
            assert_eq!(back.revision, "rev-1");
            assert!(back.from_cache && back.has_next);
            assert_eq!(back.total, total);
        }
    }

    #[test]
    fn a_page_that_does_not_decode_or_holds_a_bad_item_or_total_is_refused() {
        let error = decode_page(&[0x0a], item_of).expect_err("truncated");
        assert!(error.message.contains("page does not decode"), "{error}");

        let bad_item = pb::Page {
            items: vec![vec![1]],
            ..pb::Page::default()
        };
        let error = decode_page(&bad_item.encode_to_vec(), item_of).expect_err("a bad item");
        assert!(error.message.contains("not an item"), "{error}");

        let no_kind = pb::Page {
            total: MessageField::some(bones::Total {
                value: 3,
                ..bones::Total::default()
            }),
            ..pb::Page::default()
        };
        let error = decode_page(&no_kind.encode_to_vec(), item_of).expect_err("no kind");
        assert!(error.message.contains("no kind"), "{error}");
    }

    #[test]
    fn a_batch_chunk_decodes_item_and_error_results_in_request_order() {
        let item_bytes = |item: &u32| item.to_be_bytes().to_vec();
        let results = vec![Ok(5_u32), Err(Error::internal("widget w-2 is gone")), Ok(7)];
        let back = decode_batch_chunk(&encode_batch_chunk(&results, item_bytes), item_of)
            .expect("decodes");
        assert_eq!(back.len(), 3);
        assert_eq!(back[0], Ok(5));
        assert_eq!(
            back[1].as_ref().expect_err("a refusal").platform,
            "INTERNAL_SERVER_ERROR"
        );
        assert_eq!(back[2], Ok(7));
    }

    #[test]
    fn a_batch_chunk_that_does_not_decode_or_has_a_result_without_outcome_is_refused() {
        let error = decode_batch_chunk(&[0x0a], item_of).expect_err("truncated");
        assert!(error.message.contains("chunk does not decode"), "{error}");

        let bare = pb::BatchChunk {
            results: vec![pb::BatchResult::default()],
            ..pb::BatchChunk::default()
        };
        let error = decode_batch_chunk(&bare.encode_to_vec(), item_of).expect_err("no outcome");
        assert!(error.message.contains("no outcome"), "{error}");

        let bad = pb::BatchChunk {
            results: vec![pb::BatchResult {
                outcome: Some(pb::batch_result::Outcome::Item(vec![1])),
                ..pb::BatchResult::default()
            }],
            ..pb::BatchChunk::default()
        };
        let back = decode_batch_chunk(&bad.encode_to_vec(), item_of).expect("a chunk");
        assert!(
            back[0].is_err(),
            "an item that does not decode is its own refusal"
        );
    }
}

#[cfg(test)]
mod refusal_tests {
    use std::sync::Arc;
    use std::time::Duration;

    use api_bones::connect::{
        ErrorInfo, PlanRequirement, ValidationFailureDetail, carries_plan_requirement, error_info,
        is_source_refusal, plan_requirement_of as required_by, retry_after, source_refusal,
        violations_of, with_error_info, with_retry_after,
    };
    use api_bones_batch::{Credential, CredentialAsk};
    use buffa::Message as _;
    use connectrpc::{ConnectError, ErrorCode};

    use super::{credential_read, pb};
    use crate::__private::object_credential;

    async fn answered(error: ConnectError) -> Result<Vec<u8>, crate::error::Error> {
        let source = Arc::new(move |_: CredentialAsk| {
            let error = error.clone();
            async move { Err::<Credential, _>(error) }
        });
        object_credential(source, false).await
    }

    fn read(refusal: pb::CallError) -> ConnectError {
        let bytes = pb::CredentialAnswer {
            answer: Some(pb::credential_answer::Answer::Refusal(Box::new(refusal))),
            ..pb::CredentialAnswer::default()
        }
        .encode_to_vec();
        credential_read(&bytes).expect_err("a refusal")
    }

    #[tokio::test]
    async fn a_marked_refusal_crosses_the_boundary_and_stays_marked() {
        let info = ErrorInfo {
            code: "SEATS_SPENT".to_owned(),
            emitter: "widgets".to_owned(),
            ..ErrorInfo::default()
        }
        .with_arg("seats", 3_i64)
        .expect("valid arg");
        let violation = ValidationFailureDetail {
            field: "/seats".to_owned(),
            message: "too many".to_owned(),
            rule: "maximum".to_owned(),
            ..ValidationFailureDetail::default()
        };
        let refused = with_retry_after(
            with_error_info(ConnectError::resource_exhausted("no seat"), &info)
                .with_detail(violation.to_detail().expect("bounds")),
            Duration::from_secs(4),
        );
        let bytes = answered(source_refusal(refused)).await.expect("an answer");
        let read = credential_read(&bytes).expect_err("a refusal");
        assert!(is_source_refusal(&read));
        assert_eq!(read.code, ErrorCode::ResourceExhausted);
        assert_eq!(read.message.as_deref(), Some("no seat"));
        assert_eq!(error_info(&read), Some(info));
        assert_eq!(violations_of(&read), vec![violation]);
        assert_eq!(retry_after(&read), Some(Duration::from_secs(4)));
        assert!(!carries_plan_requirement(&read));
    }

    #[tokio::test]
    async fn an_unmarked_failure_is_no_refusal_answer() {
        answered(ConnectError::unauthenticated("signed out"))
            .await
            .expect_err("rejected");
    }

    #[test]
    fn an_identity_stated_without_infos_travels_as_an_error_info() {
        let read = read(pb::CallError {
            code: "SESSION_ENDED".to_owned(),
            emitter: "widgets".to_owned(),
            platform: "UNAUTHORIZED".to_owned(),
            connect_code: "unauthenticated".to_owned(),
            ..pb::CallError::default()
        });
        assert!(is_source_refusal(&read));
        let info = error_info(&read).expect("info");
        assert_eq!(
            (info.code.as_str(), info.emitter.as_str()),
            ("SESSION_ENDED", "widgets")
        );
    }

    #[test]
    fn a_platform_code_alone_carries_no_detail() {
        let read = read(pb::CallError {
            code: "UNAUTHORIZED".to_owned(),
            platform: "UNAUTHORIZED".to_owned(),
            connect_code: "unauthenticated".to_owned(),
            ..pb::CallError::default()
        });
        assert!(is_source_refusal(&read));
        assert!(read.details.is_empty());
    }

    #[test]
    fn a_refusal_without_a_connect_code_refuses_the_answer() {
        for connect_code in ["", "ok", "teapot"] {
            let read = read(pb::CallError {
                code: "SESSION_ENDED".to_owned(),
                connect_code: connect_code.to_owned(),
                ..pb::CallError::default()
            });
            assert!(crate::error::is_sdk_refusal(&read), "{connect_code:?}");
            assert!(!is_source_refusal(&read), "{connect_code:?}");
        }
    }

    #[test]
    fn a_plan_requirement_crosses_readable_or_not() {
        let refusal = |requirement: Option<&PlanRequirement>| pb::CallError {
            connect_code: "permission_denied".to_owned(),
            plan_requirement: requirement
                .map(|requirement| super::plan_requirement(requirement).expect("a requirement"))
                .unwrap_or_default()
                .into(),
            ..pb::CallError::default()
        };
        let unreadable = read(refusal(None));
        assert!(carries_plan_requirement(&unreadable));
        assert_eq!(required_by(&unreadable), None);

        let requirement = PlanRequirement::not_included("widgets", "exports");
        let readable = read(refusal(Some(&requirement)));
        assert_eq!(required_by(&readable), Some(requirement));
    }
}

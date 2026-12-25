// SPDX-License-Identifier: MIT
//! The socket facts of a failed call, recorded by the transport where the
//! failure arose and read back from the failure's `source()` chain.
//!
//! Absent for a server-answered error and for a refusal made before any dial.
//! A browser's `fetch` exposes no socket, so there the only facts are those of
//! a non-Connect HTTP 5xx.

use std::error::Error;
use std::fmt;
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
use sha2::{Digest as _, Sha256};
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
use x509_parser::prelude::{FromDer as _, X509Certificate};
use x509_parser::time::ASN1Time;

/// How far the failed attempt got. `Reused*`: the connection existed before
/// the attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireStage {
    /// `dns`.
    Dns,
    /// `tcp_connect`.
    TcpConnect,
    /// `tls_handshake`.
    TlsHandshake,
    /// `before_request_write`.
    BeforeRequestWrite,
    /// `after_request_write`.
    AfterRequestWrite,
    /// `after_response_head`.
    AfterResponseHead,
    /// `reused_before_request_write`.
    ReusedBeforeRequestWrite,
    /// `reused_after_request_write`.
    ReusedAfterRequestWrite,
    /// `reused_after_response_head`.
    ReusedAfterResponseHead,
}

impl WireStage {
    /// The name, identical on every target.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dns => "dns",
            Self::TcpConnect => "tcp_connect",
            Self::TlsHandshake => "tls_handshake",
            Self::BeforeRequestWrite => "before_request_write",
            Self::AfterRequestWrite => "after_request_write",
            Self::AfterResponseHead => "after_response_head",
            Self::ReusedBeforeRequestWrite => "reused_before_request_write",
            Self::ReusedAfterRequestWrite => "reused_after_request_write",
            Self::ReusedAfterResponseHead => "reused_after_response_head",
        }
    }
}

/// The negotiated TLS version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsVersion {
    /// `TLSv1.2`.
    Tls12,
    /// `TLSv1.3`.
    Tls13,
}

impl TlsVersion {
    /// The name, identical on every target.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tls12 => "TLSv1.2",
            Self::Tls13 => "TLSv1.3",
        }
    }
}

/// The inverse of [`TlsVersion::as_str`].
impl FromStr for TlsVersion {
    type Err = ();

    fn from_str(name: &str) -> Result<Self, ()> {
        [Self::Tls12, Self::Tls13]
            .into_iter()
            .find(|version| version.as_str() == name)
            .ok_or(())
    }
}

/// The closed failure vocabulary, normalized the same way on every lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireErrorCode {
    /// `connection_reset`.
    ConnectionReset,
    /// `connection_refused`.
    ConnectionRefused,
    /// `connection_aborted`.
    ConnectionAborted,
    /// `broken_pipe`.
    BrokenPipe,
    /// `timed_out`.
    TimedOut,
    /// `unexpected_eof`.
    UnexpectedEof,
    /// `host_unreachable`.
    HostUnreachable,
    /// `network_unreachable`.
    NetworkUnreachable,
    /// `address_unavailable`.
    AddressUnavailable,
    /// `dns_failed`.
    DnsFailed,
    /// `tls_alert`.
    TlsAlert,
    /// `certificate_refused`.
    CertificateRefused,
    /// `canceled`.
    Canceled,
    /// `h2_no_error`.
    H2NoError,
    /// `h2_protocol_error`.
    H2ProtocolError,
    /// `h2_internal_error`.
    H2InternalError,
    /// `h2_flow_control_error`.
    H2FlowControlError,
    /// `h2_settings_timeout`.
    H2SettingsTimeout,
    /// `h2_stream_closed`.
    H2StreamClosed,
    /// `h2_frame_size_error`.
    H2FrameSizeError,
    /// `h2_refused_stream`.
    H2RefusedStream,
    /// `h2_cancel`.
    H2Cancel,
    /// `h2_compression_error`.
    H2CompressionError,
    /// `h2_connect_error`.
    H2ConnectError,
    /// `h2_enhance_your_calm`.
    H2EnhanceYourCalm,
    /// `h2_inadequate_security`.
    H2InadequateSecurity,
    /// `h2_http_1_1_required`.
    H2Http11Required,
    /// `other`.
    Other,
}

impl WireErrorCode {
    /// The name, identical on every target.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConnectionReset => "connection_reset",
            Self::ConnectionRefused => "connection_refused",
            Self::ConnectionAborted => "connection_aborted",
            Self::BrokenPipe => "broken_pipe",
            Self::TimedOut => "timed_out",
            Self::UnexpectedEof => "unexpected_eof",
            Self::HostUnreachable => "host_unreachable",
            Self::NetworkUnreachable => "network_unreachable",
            Self::AddressUnavailable => "address_unavailable",
            Self::DnsFailed => "dns_failed",
            Self::TlsAlert => "tls_alert",
            Self::CertificateRefused => "certificate_refused",
            Self::Canceled => "canceled",
            Self::H2NoError => "h2_no_error",
            Self::H2ProtocolError => "h2_protocol_error",
            Self::H2InternalError => "h2_internal_error",
            Self::H2FlowControlError => "h2_flow_control_error",
            Self::H2SettingsTimeout => "h2_settings_timeout",
            Self::H2StreamClosed => "h2_stream_closed",
            Self::H2FrameSizeError => "h2_frame_size_error",
            Self::H2RefusedStream => "h2_refused_stream",
            Self::H2Cancel => "h2_cancel",
            Self::H2CompressionError => "h2_compression_error",
            Self::H2ConnectError => "h2_connect_error",
            Self::H2EnhanceYourCalm => "h2_enhance_your_calm",
            Self::H2InadequateSecurity => "h2_inadequate_security",
            Self::H2Http11Required => "h2_http_1_1_required",
            Self::Other => "other",
        }
    }
}

impl WireErrorCode {
    const ALL: [Self; 28] = [
        Self::ConnectionReset,
        Self::ConnectionRefused,
        Self::ConnectionAborted,
        Self::BrokenPipe,
        Self::TimedOut,
        Self::UnexpectedEof,
        Self::HostUnreachable,
        Self::NetworkUnreachable,
        Self::AddressUnavailable,
        Self::DnsFailed,
        Self::TlsAlert,
        Self::CertificateRefused,
        Self::Canceled,
        Self::H2NoError,
        Self::H2ProtocolError,
        Self::H2InternalError,
        Self::H2FlowControlError,
        Self::H2SettingsTimeout,
        Self::H2StreamClosed,
        Self::H2FrameSizeError,
        Self::H2RefusedStream,
        Self::H2Cancel,
        Self::H2CompressionError,
        Self::H2ConnectError,
        Self::H2EnhanceYourCalm,
        Self::H2InadequateSecurity,
        Self::H2Http11Required,
        Self::Other,
    ];
}

/// The inverse of [`WireErrorCode::as_str`].
impl FromStr for WireErrorCode {
    type Err = ();

    fn from_str(name: &str) -> Result<Self, ()> {
        Self::ALL
            .into_iter()
            .find(|code| code.as_str() == name)
            .ok_or(())
    }
}

impl WireStage {
    /// The stage a host names, the inverse of [`WireStage::as_str`].
    #[cfg(any(
        all(target_arch = "wasm32", feature = "node-exchange"),
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        [
            Self::Dns,
            Self::TcpConnect,
            Self::TlsHandshake,
            Self::BeforeRequestWrite,
            Self::AfterRequestWrite,
            Self::AfterResponseHead,
            Self::ReusedBeforeRequestWrite,
            Self::ReusedAfterRequestWrite,
            Self::ReusedAfterResponseHead,
        ]
        .into_iter()
        .find(|stage| stage.as_str() == name)
    }

    /// The same stage on a connection that existed before the attempt.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) const fn reused(self) -> Self {
        match self {
            Self::BeforeRequestWrite => Self::ReusedBeforeRequestWrite,
            Self::AfterRequestWrite => Self::ReusedAfterRequestWrite,
            Self::AfterResponseHead => Self::ReusedAfterResponseHead,
            other => other,
        }
    }
}

#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
/// A typed refusal's facts, between the refusal and its own source, so the
/// refusal keeps its code and classification. The link reads as the refusal's
/// cause and its `source()` is that cause, so the refusal's reason is still
/// the first `source()` of the error.
#[derive(Debug)]
pub(crate) struct Carried {
    pub(crate) facts: WireFacts,
    pub(crate) refusal: connectrpc::ConnectError,
    /// The host states that neither this client nor a GOAWAY reset the stream.
    stream_reset: bool,
}

#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
impl Carried {
    /// `refusal` with `facts` in its `source()` chain.
    pub(crate) fn attach(
        refusal: connectrpc::ConnectError,
        facts: WireFacts,
    ) -> connectrpc::ConnectError {
        Self::of_stream(refusal, facts, false)
    }

    /// As [`attach`](Self::attach), with whether the stream was reset by
    /// neither this client nor a GOAWAY.
    pub(crate) fn of_stream(
        refusal: connectrpc::ConnectError,
        facts: WireFacts,
        stream_reset: bool,
    ) -> connectrpc::ConnectError {
        refusal.clone().with_source(Self {
            facts,
            refusal,
            stream_reset,
        })
    }
}

#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
impl fmt::Display for Carried {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.refusal.source() {
            Some(cause) => fmt::Display::fmt(cause, f),
            None => fmt::Display::fmt(&self.refusal, f),
        }
    }
}

#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
impl Error for Carried {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.refusal.source()
    }
}

impl WireErrorCode {
    /// What an HTTP/2 error code says, in the words of `h2::Reason`; `None`
    /// for a code that is not HTTP/2's.
    #[must_use]
    pub const fn h2_reason(self) -> Option<&'static str> {
        Some(match self {
            Self::H2NoError => "not a result of an error",
            Self::H2ProtocolError => "unspecific protocol error detected",
            Self::H2InternalError => "unexpected internal error encountered",
            Self::H2FlowControlError => "flow-control protocol violated",
            Self::H2SettingsTimeout => "settings ACK not received in timely manner",
            Self::H2StreamClosed => "received frame when stream half-closed",
            Self::H2FrameSizeError => "frame with invalid size",
            Self::H2RefusedStream => "refused stream before processing any application logic",
            Self::H2Cancel => "stream no longer needed",
            Self::H2CompressionError => "unable to maintain the header compression context",
            Self::H2ConnectError => {
                "connection established in response to a CONNECT request was reset or abnormally closed"
            }
            Self::H2EnhanceYourCalm => "detected excessive load generating behavior",
            Self::H2InadequateSecurity => "security properties do not meet minimum requirements",
            Self::H2Http11Required => "endpoint requires HTTP/1.1",
            _ => return None,
        })
    }

    /// The code of an HTTP/2 `RST_STREAM` or GOAWAY error code.
    #[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
    pub(crate) const fn from_h2_code(code: u32) -> Self {
        match code {
            0 => Self::H2NoError,
            1 => Self::H2ProtocolError,
            2 => Self::H2InternalError,
            3 => Self::H2FlowControlError,
            4 => Self::H2SettingsTimeout,
            5 => Self::H2StreamClosed,
            6 => Self::H2FrameSizeError,
            7 => Self::H2RefusedStream,
            8 => Self::H2Cancel,
            9 => Self::H2CompressionError,
            10 => Self::H2ConnectError,
            11 => Self::H2EnhanceYourCalm,
            12 => Self::H2InadequateSecurity,
            13 => Self::H2Http11Required,
            _ => Self::Other,
        }
    }

    /// The code of a failure at `stage` whose cause names `found`. A failed
    /// resolution is `dns_failed`, unless a bound elapsed during it.
    #[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
    pub(crate) fn at(stage: WireStage, found: Option<Self>) -> Self {
        match (stage, found) {
            (WireStage::Dns, Some(Self::TimedOut)) => Self::TimedOut,
            (WireStage::Dns, _) => Self::DnsFailed,
            (_, found) => found.unwrap_or(Self::Other),
        }
    }

    /// The code of a Node error `code`; `None` for one that names no cause, so
    /// the HTTP/2 code can.
    #[cfg(any(
        all(target_arch = "wasm32", feature = "node-exchange"),
        all(test, not(target_arch = "wasm32"))
    ))]
    fn from_node_code(code: &str) -> Option<Self> {
        Some(match code {
            "ECONNRESET" => Self::ConnectionReset,
            "ECONNREFUSED" => Self::ConnectionRefused,
            "ECONNABORTED" => Self::ConnectionAborted,
            "EPIPE" => Self::BrokenPipe,
            "ERR_STREAM_PREMATURE_CLOSE" => Self::UnexpectedEof,
            "EHOSTUNREACH" => Self::HostUnreachable,
            "ENETUNREACH" => Self::NetworkUnreachable,
            "EADDRNOTAVAIL" => Self::AddressUnavailable,
            "ETIMEDOUT" => Self::TimedOut,
            "ENOTFOUND" | "EAI_AGAIN" => Self::DnsFailed,
            code if crate::identity::is_verification_failure(code) => Self::CertificateRefused,
            code if code.starts_with("ERR_SSL_") => Self::TlsAlert,
            _ => return None,
        })
    }

    /// The code of a failed Node exchange, from the most telling fact down:
    /// the host's abort, a refusal this side made, the Node error code, the
    /// HTTP/2 error code.
    #[cfg(any(
        all(target_arch = "wasm32", feature = "node-exchange"),
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(crate) fn of_exchange(
        stage: WireStage,
        aborted: bool,
        refused: Option<Self>,
        code: Option<&str>,
        h2_code: Option<u32>,
    ) -> Self {
        if aborted {
            return Self::Canceled;
        }
        refused.unwrap_or_else(|| {
            let found = code
                .and_then(Self::from_node_code)
                .or_else(|| h2_code.map(Self::from_h2_code));
            Self::at(stage, found)
        })
    }

    /// The code of an I/O failure by its kind.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_io_kind(kind: std::io::ErrorKind) -> Self {
        use std::io::ErrorKind as Kind;
        match kind {
            Kind::ConnectionReset => Self::ConnectionReset,
            Kind::ConnectionRefused => Self::ConnectionRefused,
            Kind::ConnectionAborted => Self::ConnectionAborted,
            Kind::BrokenPipe => Self::BrokenPipe,
            Kind::UnexpectedEof => Self::UnexpectedEof,
            Kind::TimedOut => Self::TimedOut,
            Kind::HostUnreachable => Self::HostUnreachable,
            Kind::NetworkUnreachable => Self::NetworkUnreachable,
            Kind::AddrNotAvailable => Self::AddressUnavailable,
            _ => Self::Other,
        }
    }

    /// The code of an I/O failure: a TLS failure it wraps, else its kind.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_io(error: &std::io::Error) -> Self {
        use connectrpc::rustls::Error as Tls;
        match error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Tls>())
        {
            Some(Tls::InvalidCertificate(_)) => Self::CertificateRefused,
            Some(_) => Self::TlsAlert,
            None => Self::from_io_kind(error.kind()),
        }
    }
}

/// Why a certificate was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateFault {
    /// `unknown_issuer`.
    UnknownIssuer,
    /// `expired`.
    Expired,
    /// `not_yet_valid`.
    NotYetValid,
    /// `not_valid_for_name`.
    NotValidForName,
    /// `revoked`.
    Revoked,
    /// `bad_signature`.
    BadSignature,
    /// `invalid_purpose`.
    InvalidPurpose,
    /// `other`.
    Other,
}

impl CertificateFault {
    const ALL: [Self; 8] = [
        Self::UnknownIssuer,
        Self::Expired,
        Self::NotYetValid,
        Self::NotValidForName,
        Self::Revoked,
        Self::BadSignature,
        Self::InvalidPurpose,
        Self::Other,
    ];

    /// The name, identical on every target.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnknownIssuer => "unknown_issuer",
            Self::Expired => "expired",
            Self::NotYetValid => "not_yet_valid",
            Self::NotValidForName => "not_valid_for_name",
            Self::Revoked => "revoked",
            Self::BadSignature => "bad_signature",
            Self::InvalidPurpose => "invalid_purpose",
            Self::Other => "other",
        }
    }

    /// The fault a Node verification error `code` names.
    #[cfg(any(
        all(target_arch = "wasm32", feature = "node-exchange"),
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(crate) fn from_node_code(code: &str) -> Self {
        match code {
            "UNABLE_TO_GET_ISSUER_CERT"
            | "UNABLE_TO_GET_ISSUER_CERT_LOCALLY"
            | "UNABLE_TO_VERIFY_LEAF_SIGNATURE"
            | "SELF_SIGNED_CERT_IN_CHAIN"
            | "DEPTH_ZERO_SELF_SIGNED_CERT" => Self::UnknownIssuer,
            "CERT_HAS_EXPIRED" => Self::Expired,
            "CERT_NOT_YET_VALID" => Self::NotYetValid,
            "ERR_TLS_CERT_ALTNAME_INVALID" => Self::NotValidForName,
            "CERT_REVOKED" => Self::Revoked,
            "CERT_SIGNATURE_FAILURE" => Self::BadSignature,
            _ => Self::Other,
        }
    }

    /// The fault of the certificate refusal `error` wraps, if it wraps one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_io(error: &std::io::Error) -> Option<Self> {
        use connectrpc::rustls::{CertificateError as Refused, Error as Tls};
        let Tls::InvalidCertificate(refused) = error.get_ref()?.downcast_ref::<Tls>()? else {
            return None;
        };
        Some(match refused {
            Refused::UnknownIssuer => Self::UnknownIssuer,
            Refused::Expired | Refused::ExpiredContext { .. } => Self::Expired,
            Refused::NotValidYet | Refused::NotValidYetContext { .. } => Self::NotYetValid,
            Refused::NotValidForName | Refused::NotValidForNameContext { .. } => {
                Self::NotValidForName
            }
            Refused::Revoked => Self::Revoked,
            Refused::BadSignature => Self::BadSignature,
            Refused::InvalidPurpose | Refused::InvalidPurposeContext { .. } => Self::InvalidPurpose,
            _ => Self::Other,
        })
    }
}

/// The inverse of [`CertificateFault::as_str`].
impl FromStr for CertificateFault {
    type Err = ();

    fn from_str(name: &str) -> Result<Self, ()> {
        Self::ALL
            .into_iter()
            .find(|fault| fault.as_str() == name)
            .ok_or(())
    }
}

/// The client certificate the handshake sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentedIdentity {
    /// The leaf's `spiffe://` URI subjectAltName.
    pub spiffe_id: Option<String>,
    /// SHA-256 of the leaf DER, 64 lowercase hex characters.
    pub leaf_sha256: String,
    /// When the leaf expires.
    pub not_after: SystemTime,
}

/// The response headers [`hop_headers`] keeps, besides every `x-envoy-*`.
const HOP_HEADERS: [&str; 4] = ["server", "via", "content-type", "x-request-id"];

const HOP_HEADER_FAMILY: &str = "x-envoy-";

/// The most headers [`hop_headers`] keeps.
const MAX_HOP_HEADERS: usize = 16;

/// The most characters of a name or value [`hop_headers`] keeps.
const MAX_HOP_TEXT: usize = 256;

/// A response header naming a hop on the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HopHeader {
    /// The name, in lower case.
    pub name: String,
    /// The value, without control characters.
    pub value: String,
}

/// The headers of a response that name the hops it crossed: `server`, `via`,
/// `content-type`, `x-request-id` and `x-envoy-*`, at most 16 of at most 256
/// characters each, without control characters. Every other header is left
/// out.
#[must_use]
pub fn hop_headers(headers: &http::HeaderMap) -> Vec<HopHeader> {
    let bounded = |text: &str| {
        text.chars()
            .filter(|c| !c.is_control())
            .take(MAX_HOP_TEXT)
            .collect::<String>()
    };
    headers
        .iter()
        .filter(|(name, _)| {
            HOP_HEADERS.contains(&name.as_str()) || name.as_str().starts_with(HOP_HEADER_FAMILY)
        })
        .take(MAX_HOP_HEADERS)
        .map(|(name, value)| HopHeader {
            name: bounded(name.as_str()),
            value: bounded(&String::from_utf8_lossy(value.as_bytes())),
        })
        .collect()
}

/// The socket facts of one failed attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireFacts {
    /// The peer's address.
    pub remote: Option<SocketAddr>,
    /// How far the attempt got.
    pub stage: WireStage,
    /// The TLS version, once the handshake completed.
    pub tls_version: Option<TlsVersion>,
    /// The negotiated ALPN protocol.
    pub alpn: Option<String>,
    /// Bytes the connection's socket has written, once connected.
    pub bytes_written: Option<u64>,
    /// Bytes the connection's socket has read, once connected.
    pub bytes_read: Option<u64>,
    /// What failed.
    pub error_code: WireErrorCode,
    /// The client certificate the handshake sent.
    pub presented: Option<PresentedIdentity>,
    /// Why the certificate was refused; set only when `error_code` is
    /// [`WireErrorCode::CertificateRefused`].
    pub certificate: Option<CertificateFault>,
    /// The [`hop_headers`] of a non-Connect HTTP 5xx; empty for any other
    /// failure.
    pub hop_headers: Vec<HopHeader>,
}

impl WireFacts {
    /// The facts of a hop's answer, from its response headers alone.
    #[must_use]
    pub fn of_hop_answer(headers: &http::HeaderMap) -> Self {
        Self {
            remote: None,
            stage: WireStage::AfterResponseHead,
            tls_version: None,
            alpn: None,
            bytes_written: None,
            bytes_read: None,
            error_code: WireErrorCode::Other,
            presented: None,
            certificate: None,
            hop_headers: hop_headers(headers),
        }
    }
}

impl fmt::Display for WireFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unknown = || "unknown".to_owned();
        let shown = |value: Option<u64>| value.map_or_else(unknown, |v| v.to_string());
        let presented = self.presented.as_ref();
        write!(
            f,
            "remote={} stage={} tls_version={} alpn={} bytes_written={} bytes_read={} \
             error_code={} spiffe_id={} leaf_sha256={} not_after={}",
            self.remote.map_or_else(unknown, |v| v.to_string()),
            self.stage.as_str(),
            self.tls_version.map_or("unknown", TlsVersion::as_str),
            self.alpn.as_deref().unwrap_or("unknown"),
            shown(self.bytes_written),
            shown(self.bytes_read),
            self.error_code.as_str(),
            presented
                .and_then(|p| p.spiffe_id.as_deref())
                .unwrap_or("unknown"),
            presented.map_or("unknown", |p| p.leaf_sha256.as_str()),
            presented.map_or_else(unknown, |p| rfc3339(p.not_after)),
        )?;
        match self.certificate {
            Some(fault) => write!(f, " certificate={}", fault.as_str()),
            None => Ok(()),
        }
    }
}

/// What a handshake that sends the DER certificate `leaf` presents.
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub(crate) fn presented(leaf: &[u8]) -> Option<PresentedIdentity> {
    let (_, certificate) = X509Certificate::from_der(leaf).ok()?;
    let not_after = u64::try_from(certificate.validity().not_after.timestamp()).ok()?;
    Some(PresentedIdentity {
        spiffe_id: crate::identity::spiffe_id_of(leaf).filter(|id| id.starts_with("spiffe://")),
        leaf_sha256: Sha256::digest(leaf)
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            }),
        not_after: UNIX_EPOCH + Duration::from_secs(not_after),
    })
}

/// Receives the facts of an attempt its caller abandons, which no error
/// carries. Put a clone in the request's extensions; the transport fills it
/// when the send is dropped after a dial started or a connection was picked,
/// and when the response body is dropped before its end.
#[derive(Clone, Default, Debug)]
pub struct WireRecorder(Arc<Mutex<Option<WireFacts>>>);

impl WireRecorder {
    /// The facts recorded since the last call, if any.
    #[must_use]
    pub fn take(&self) -> Option<WireFacts> {
        // Every update is a single assignment, so a poisoned slot is whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    #[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
    pub(crate) fn record(&self, facts: WireFacts) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(facts);
    }

    /// What was recorded, left for [`take`](Self::take).
    #[cfg(any(
        all(target_arch = "wasm32", feature = "node-exchange"),
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(crate) fn recorded(&self) -> Option<WireFacts> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// `at` in UTC to the second; a time before 1970 prints as 1970, and one past
/// the calendar's range as `unknown`.
fn rfc3339(at: SystemTime) -> String {
    let seconds = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let utc = i64::try_from(seconds)
        .ok()
        .and_then(|seconds| ASN1Time::from_timestamp(seconds).ok());
    utc.map_or_else(
        || "unknown".to_owned(),
        |utc| {
            let utc = utc.to_datetime();
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                utc.year(),
                u8::from(utc.month()),
                utc.day(),
                utc.hour(),
                utc.minute(),
                utc.second()
            )
        },
    )
}

/// The facts `error` carries, found by walking its `source()` chain.
#[must_use]
pub fn wire_facts<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a WireFacts> {
    let mut current: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(link) = current {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(transport) = link.downcast_ref::<crate::classify::TransportError>() {
                return transport.wire();
            }
            if let Some(body) = link.downcast_ref::<crate::body::ResponseBodyError>() {
                return Some(body.wire());
            }
        }
        #[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
        if let Some(carried) = link.downcast_ref::<Carried>() {
            return Some(&carried.facts);
        }
        current = link.source();
    }
    None
}

/// Whether the Node host exchange states that the stream `error` failed on was
/// reset by neither this client nor a GOAWAY.
#[doc(hidden)]
#[must_use]
pub fn stream_was_reset<'a>(error: &'a (dyn Error + 'static)) -> bool {
    let mut current: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(link) = current {
        #[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
        if let Some(carried) = link.downcast_ref::<Carried>() {
            return carried.stream_reset;
        }
        current = link.source();
    }
    false
}

#[cfg(all(test, any(not(target_arch = "wasm32"), feature = "node-exchange")))]
mod tests {
    use super::*;

    #[test]
    fn the_line_has_a_fixed_order_and_prints_unknown() {
        let mut facts = WireFacts {
            remote: Some("[::1]:443".parse().expect("address")),
            stage: WireStage::TcpConnect,
            tls_version: None,
            alpn: None,
            bytes_written: None,
            bytes_read: None,
            error_code: WireErrorCode::ConnectionRefused,
            presented: None,
            certificate: None,
            hop_headers: Vec::new(),
        };
        assert_eq!(
            facts.to_string(),
            "remote=[::1]:443 stage=tcp_connect tls_version=unknown alpn=unknown \
             bytes_written=unknown bytes_read=unknown error_code=connection_refused \
             spiffe_id=unknown leaf_sha256=unknown not_after=unknown"
        );
        facts.presented = Some(PresentedIdentity {
            spiffe_id: None,
            leaf_sha256: "ab".to_owned(),
            not_after: UNIX_EPOCH + Duration::from_secs(951_827_696),
        });
        assert!(
            facts
                .to_string()
                .ends_with("leaf_sha256=ab not_after=2000-02-29T12:34:56Z")
        );
        assert_eq!(
            rfc3339(UNIX_EPOCH + Duration::from_secs(1 << 50)),
            "unknown"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn every_h2_code_says_what_h2_says_of_it() {
        for code in 0..14_u32 {
            let said = h2::Reason::from(code).to_string();
            assert_eq!(
                WireErrorCode::from_h2_code(code).h2_reason(),
                Some(said.as_str()),
                "{code}"
            );
        }
        let h2_codes = WireErrorCode::ALL
            .iter()
            .filter(|code| code.h2_reason().is_some());
        assert_eq!(h2_codes.count(), 14);
        assert_eq!(WireErrorCode::ConnectionReset.h2_reason(), None);
        assert_eq!(WireErrorCode::Other.h2_reason(), None);
    }

    #[test]
    fn a_stream_reset_is_read_only_from_facts_that_state_it() {
        let facts = WireFacts {
            remote: None,
            stage: WireStage::AfterResponseHead,
            tls_version: None,
            alpn: None,
            bytes_written: None,
            bytes_read: None,
            error_code: WireErrorCode::H2InternalError,
            presented: None,
            certificate: None,
            hop_headers: Vec::new(),
        };
        let failure = || connectrpc::ConnectError::unavailable("closed");
        let reset = Carried::of_stream(failure(), facts.clone(), true);
        assert!(stream_was_reset(&reset));
        assert!(!stream_was_reset(&Carried::attach(failure(), facts)));
        assert!(!stream_was_reset(&failure()));
    }

    #[test]
    fn the_facts_link_reads_as_the_cause_it_stands_before() {
        let facts = WireFacts {
            remote: None,
            stage: WireStage::TlsHandshake,
            tls_version: None,
            alpn: None,
            bytes_written: None,
            bytes_read: None,
            error_code: WireErrorCode::CertificateRefused,
            presented: None,
            certificate: None,
            hop_headers: Vec::new(),
        };
        let caused = connectrpc::ConnectError::unavailable("refused")
            .with_source(std::io::Error::other("the issuer is revoked"));
        let caused = Carried::attach(caused, facts.clone());
        let link = caused.source().expect("the facts link");
        assert_eq!(link.to_string(), "the issuer is revoked");
        assert_eq!(wire_facts(&caused), Some(&facts));
        let cause = link.source().expect("the cause");
        assert!(cause.downcast_ref::<std::io::Error>().is_some());

        let bare = Carried::attach(connectrpc::ConnectError::unavailable("closed"), facts);
        let link = bare.source().expect("the facts link");
        assert_eq!(link.to_string(), bare.to_string());
        assert!(link.source().is_none());
    }

    #[test]
    fn stages_and_tls_versions_have_the_wire_names() {
        use WireStage as Stage;
        let stages = [
            (Stage::Dns, "dns"),
            (Stage::TcpConnect, "tcp_connect"),
            (Stage::TlsHandshake, "tls_handshake"),
            (Stage::BeforeRequestWrite, "before_request_write"),
            (Stage::AfterRequestWrite, "after_request_write"),
            (Stage::AfterResponseHead, "after_response_head"),
            (
                Stage::ReusedBeforeRequestWrite,
                "reused_before_request_write",
            ),
            (Stage::ReusedAfterRequestWrite, "reused_after_request_write"),
            (Stage::ReusedAfterResponseHead, "reused_after_response_head"),
        ];
        for (stage, name) in stages {
            assert_eq!(stage.as_str(), name);
        }
        assert_eq!(TlsVersion::Tls12.as_str(), "TLSv1.2");
        assert_eq!(TlsVersion::Tls13.as_str(), "TLSv1.3");
    }

    #[test]
    fn every_tls_version_and_error_code_parses_back_from_its_name() {
        for version in [TlsVersion::Tls12, TlsVersion::Tls13] {
            assert_eq!(version.as_str().parse::<TlsVersion>(), Ok(version));
        }
        let mut names = std::collections::HashSet::new();
        for code in WireErrorCode::ALL {
            assert_eq!(code.as_str().parse::<WireErrorCode>(), Ok(code));
            assert!(names.insert(code.as_str()), "{code:?}");
        }
        assert_eq!("TLSv1.1".parse::<TlsVersion>(), Err(()));
        assert_eq!("reset".parse::<WireErrorCode>(), Err(()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn only_the_stages_of_a_connection_have_a_reused_form() {
        use WireStage as Stage;
        let reused = [
            (Stage::BeforeRequestWrite, Stage::ReusedBeforeRequestWrite),
            (Stage::AfterRequestWrite, Stage::ReusedAfterRequestWrite),
            (Stage::AfterResponseHead, Stage::ReusedAfterResponseHead),
            (Stage::Dns, Stage::Dns),
            (Stage::TcpConnect, Stage::TcpConnect),
            (Stage::TlsHandshake, Stage::TlsHandshake),
        ];
        for (stage, expected) in reused {
            assert_eq!(stage.reused(), expected);
        }
    }

    #[test]
    fn a_node_failure_takes_the_most_telling_code() {
        use WireStage as Stage;
        let code = |stage, aborted, refused, node, h2| {
            WireErrorCode::of_exchange(stage, aborted, refused, node, h2).as_str()
        };
        let late = Stage::AfterRequestWrite;
        let refused = Some(WireErrorCode::CertificateRefused);
        assert_eq!(
            code(Stage::Dns, true, refused, Some("ECONNRESET"), Some(2)),
            "canceled"
        );
        assert_eq!(
            code(late, false, refused, Some("ECONNRESET"), Some(2)),
            "certificate_refused"
        );
        assert_eq!(
            code(late, false, None, Some("ECONNRESET"), Some(2)),
            "connection_reset"
        );
        assert_eq!(
            code(late, false, None, Some("ERR_HTTP2_STREAM_ERROR"), Some(2)),
            "h2_internal_error"
        );
        assert_eq!(code(late, false, None, None, None), "other");
        assert_eq!(code(Stage::Dns, false, None, None, None), "dns_failed");
        assert_eq!(
            code(Stage::Dns, false, None, Some("ECONNREFUSED"), None),
            "dns_failed"
        );
        assert_eq!(
            code(Stage::Dns, false, None, Some("ETIMEDOUT"), None),
            "timed_out"
        );
    }

    #[test]
    fn every_node_code_maps_to_its_name() {
        let codes = [
            ("ECONNRESET", "connection_reset"),
            ("ECONNREFUSED", "connection_refused"),
            ("ECONNABORTED", "connection_aborted"),
            ("EPIPE", "broken_pipe"),
            ("ERR_STREAM_PREMATURE_CLOSE", "unexpected_eof"),
            ("EHOSTUNREACH", "host_unreachable"),
            ("ENETUNREACH", "network_unreachable"),
            ("EADDRNOTAVAIL", "address_unavailable"),
            ("ETIMEDOUT", "timed_out"),
            ("ENOTFOUND", "dns_failed"),
            ("EAI_AGAIN", "dns_failed"),
            ("CERT_HAS_EXPIRED", "certificate_refused"),
            ("ERR_TLS_CERT_ALTNAME_INVALID", "certificate_refused"),
            ("ERR_SSL_TLSV1_ALERT_UNKNOWN_CA", "tls_alert"),
        ];
        for (code, name) in codes {
            let mapped = WireErrorCode::from_node_code(code).map(WireErrorCode::as_str);
            assert_eq!(mapped, Some(name), "{code}");
        }
        assert_eq!(WireErrorCode::from_node_code("ERR_HTTP2_ERROR"), None);
    }

    #[test]
    fn a_stage_parses_back_from_its_name_and_a_recording_can_be_read_twice() {
        for name in ["dns", "tcp_connect", "reused_after_response_head"] {
            assert_eq!(
                WireStage::from_name(name).map(WireStage::as_str),
                Some(name)
            );
        }
        assert_eq!(WireStage::from_name("connect"), None);

        let recorder = WireRecorder::default();
        let facts = WireFacts {
            remote: None,
            stage: WireStage::Dns,
            tls_version: None,
            alpn: None,
            bytes_written: None,
            bytes_read: None,
            error_code: WireErrorCode::Canceled,
            presented: None,
            certificate: None,
            hop_headers: Vec::new(),
        };
        recorder.record(facts.clone());
        assert_eq!(recorder.recorded(), Some(facts.clone()));
        assert_eq!(recorder.take(), Some(facts));
        assert_eq!(recorder.recorded(), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn every_h2_code_maps_to_its_name() {
        let names = [
            "h2_no_error",
            "h2_protocol_error",
            "h2_internal_error",
            "h2_flow_control_error",
            "h2_settings_timeout",
            "h2_stream_closed",
            "h2_frame_size_error",
            "h2_refused_stream",
            "h2_cancel",
            "h2_compression_error",
            "h2_connect_error",
            "h2_enhance_your_calm",
            "h2_inadequate_security",
            "h2_http_1_1_required",
            "other",
        ];
        for (code, name) in (0_u32..).zip(names) {
            assert_eq!(WireErrorCode::from_h2_code(code).as_str(), name, "{code}");
        }
    }

    #[test]
    fn a_certificate_fault_parses_back_and_a_node_code_names_one() {
        for fault in CertificateFault::ALL {
            assert_eq!(fault.as_str().parse(), Ok(fault));
        }
        assert_eq!("expired_context".parse::<CertificateFault>(), Err(()));
        for (code, name) in [
            ("UNABLE_TO_GET_ISSUER_CERT_LOCALLY", "unknown_issuer"),
            ("UNABLE_TO_VERIFY_LEAF_SIGNATURE", "unknown_issuer"),
            ("CERT_HAS_EXPIRED", "expired"),
            ("CERT_NOT_YET_VALID", "not_yet_valid"),
            ("ERR_TLS_CERT_ALTNAME_INVALID", "not_valid_for_name"),
            ("CERT_REVOKED", "revoked"),
            ("CERT_SIGNATURE_FAILURE", "bad_signature"),
            ("CERT_UNTRUSTED", "other"),
        ] {
            assert_eq!(CertificateFault::from_node_code(code).as_str(), name);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_wrapped_certificate_refusal_names_its_fault() {
        use connectrpc::rustls::{CertificateError as Refused, Error as Tls};
        use std::io::{Error as Io, ErrorKind as Kind};

        for (refused, fault) in [
            (Refused::UnknownIssuer, CertificateFault::UnknownIssuer),
            (Refused::Expired, CertificateFault::Expired),
            (Refused::NotValidYet, CertificateFault::NotYetValid),
            (Refused::NotValidForName, CertificateFault::NotValidForName),
            (Refused::Revoked, CertificateFault::Revoked),
            (Refused::BadSignature, CertificateFault::BadSignature),
            (Refused::InvalidPurpose, CertificateFault::InvalidPurpose),
            (Refused::BadEncoding, CertificateFault::Other),
        ] {
            let wrapped = Io::new(Kind::InvalidData, Tls::InvalidCertificate(refused));
            assert_eq!(CertificateFault::from_io(&wrapped), Some(fault));
        }
        assert_eq!(CertificateFault::from_io(&Io::from(Kind::TimedOut)), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn io_failures_map_by_kind_and_tls_failures_by_what_they_wrap() {
        use connectrpc::rustls::{AlertDescription, CertificateError, Error as Tls};
        use std::io::{Error as Io, ErrorKind as Kind};

        let kinds = [
            (Kind::ConnectionReset, "connection_reset"),
            (Kind::ConnectionRefused, "connection_refused"),
            (Kind::ConnectionAborted, "connection_aborted"),
            (Kind::BrokenPipe, "broken_pipe"),
            (Kind::UnexpectedEof, "unexpected_eof"),
            (Kind::TimedOut, "timed_out"),
            (Kind::HostUnreachable, "host_unreachable"),
            (Kind::NetworkUnreachable, "network_unreachable"),
            (Kind::AddrNotAvailable, "address_unavailable"),
            (Kind::PermissionDenied, "other"),
        ];
        for (kind, name) in kinds {
            assert_eq!(WireErrorCode::from_io(&Io::from(kind)).as_str(), name);
        }
        let wrapped = |tls: Tls| WireErrorCode::from_io(&Io::new(Kind::InvalidData, tls));
        assert_eq!(
            wrapped(Tls::InvalidCertificate(CertificateError::Expired)),
            WireErrorCode::CertificateRefused
        );
        assert_eq!(
            wrapped(Tls::AlertReceived(AlertDescription::HandshakeFailure)),
            WireErrorCode::TlsAlert
        );
    }
}

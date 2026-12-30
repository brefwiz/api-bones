// SPDX-License-Identifier: MIT
//! Proto adapter primitives for Connect RPC services (ADR-0096).
//!
//! Enable with `features = ["connect"]`:
//!
//! ```toml
//! api-bones = { version = "6", features = ["connect"] }
//! ```
//!
//! # Usage
//!
//! ```rust,ignore
//! use api_bones::connect::{
//!     chrono_to_timestamp, chrono_opt_to_timestamp,
//!     parse_uuid, parse_rfc3339,
//!     build_page, build_offset_page, OffsetPage,
//!     ConnectOptionExt as _,
//!     invalid_field, encode_json,
//!     check_if_match, etag_from_updated_at,
//! };
//!
//! // Timestamp conversion
//! let ts = chrono_to_timestamp(record.created_at);
//!
//! // UUID parsing with field attribution in the error message
//! let org_id = parse_uuid(request.org_id, "org_id")?;
//!
//! // RFC-3339 datetime parsing
//! let starts_at = parse_rfc3339(request.starts_at, "starts_at")?;
//!
//! // Pagination — OffsetPage has a private constructor; build_page is the only entry point
//! let page = build_page(req.page.limit, req.page.offset, items.len(), total);
//! let (total_count, has_more, limit, offset) = page.into_parts();
//!
//! // Option → not_found
//! let record = store.get(id).await.map_err(core_to_connect)?.or_not_found("not found")?;
//!
//! // Build InvalidArgument for a named field
//! let err = invalid_field("quantity_rule");
//!
//! // Serialize a domain type to a JSON string for an opaque proto field
//! let json = encode_json(&quantity_rule, "quantity_rule")?;
//!
//! // ETag / If-Match — generate and enforce optimistic-concurrency headers
//! let etag = etag_from_updated_at(record.updated_at);
//! // FailedPrecondition if header absent, InvalidArgument if malformed,
//! // Aborted on mismatch (RFC 9110 weak comparison).
//! check_if_match(&ctx, &etag)?;
//! ```
//!
//! # Enforcement (ADR-0096)
//!
//! Two primitives carry compile-time enforcement:
//!
//! - [`OffsetPage`] has a private constructor — only [`build_page`] /
//!   [`build_offset_page`] can produce one. Call sites expecting `OffsetPage`
//!   cannot be satisfied by hand-rolled construction.
//!
//! - [`ConnectOptionExt`] is sealed — reimplementing the trait in service code
//!   produces a different trait that will not satisfy imports of this path.
//!
//! A CI grep gate (`connect-bones-check`) additionally bans raw
//! `Uuid::parse_str(` and `Timestamp::from_unix(` calls in adapter modules.

mod code;
mod domain_error;
mod error_info;
mod etag;
mod ext;
mod get_read_client;
#[cfg(feature = "i18n")]
mod i18n;
mod keepalive;
mod page;
mod parse;
mod plan_requirement;
pub mod precondition_client;
pub mod public_write;
mod retry_after;
mod retry_eligibility;
mod scoped;
mod sends_through;
mod source_refusal;
pub mod stream_control;
#[cfg(test)]
mod test_capture;
#[cfg(not(target_arch = "wasm32"))]
mod throttle_retry;
mod timestamp;
#[cfg(any(feature = "tls-native-roots", feature = "tls-webpki-roots"))]
pub mod transport;
mod uuid;
#[cfg(all(
    feature = "tls-webpki-roots",
    any(test, not(feature = "tls-native-roots"))
))]
mod webpki_store;

pub use crate::error::{ErrorArg, ErrorArgError};
pub use code::{ConnectCode, ParseConnectCodeError, platform_of_connect};
pub use domain_error::{DomainErrorKind, IntoDomainErrorKind, domain_to_connect};
pub use error_info::{
    CarriesErrorInfo, ERROR_INFO_TYPE, ErrorInfo, MAX_ERROR_INFOS, VALIDATION_FAILURE_TYPE,
    ValidationFailureDetail, error_info, error_infos, try_with_error_info, violations_of,
    with_error_info,
};
pub use etag::{check_if_match, etag_from_updated_at};
pub use ext::ConnectOptionExt;
pub use get_read_client::{
    GetReadTransport, MAX_CONNECT_GET_URL_BYTES, PublicReadTransport, ReadPolicy,
    index_public_read_policy, index_read_policy,
};
pub use keepalive::{is_keepalive_message, skip_keepalives, with_stream_keepalive};
pub use page::{DEFAULT_LIMIT, MAX_LIMIT, OffsetPage, build_offset_page, build_page};
pub use parse::parse_rfc3339;
#[doc(hidden)]
pub use plan_requirement::carries_plan_requirement;
pub use plan_requirement::{
    MAX_PLAN_REQUIREMENTS, PLAN_REQUIREMENT_TYPE, PlanRequirement, PlanRequirementKind,
    plan_requirement_of,
};
pub use precondition_client::{
    IF_MATCH_ANY, Idempotency, PreconditionedTransport, SUPPORTED_POLICY_SCHEMA_VERSIONS,
    UnsupportedPolicySchema, index_generated_policy,
};
pub use public_write::PublicWriteTransport;
pub use retry_after::{
    RETRY_INFO_TYPE, RetryInfo, resource_exhausted_retry_after, retry_after, retry_after_seconds,
    with_retry_after,
};
pub use retry_eligibility::{
    LocalPeerRefusal, MAX_THROTTLE_WAIT, connection_failure_as_unavailable, fetch_with_retry,
    is_connection_write_failure, is_local_peer_refusal, is_replayable_transport_failure,
    is_unprompted_retryable, retries_for,
};
pub use scoped::{CallCredential, ScopeCall, ScopedClient, TokenInjector};
pub use sends_through::SendsThrough;
#[doc(hidden)]
pub use source_refusal::honour_source_refusal;
pub use source_refusal::{is_honoured_refusal, is_source_refusal, source_refusal};
pub use stream_control::{
    CONTROL_FIELD_JSON_NAME, MalformedControl, STREAM_CONTROL_FIELD_NUMBER, STREAM_CONTROL_HEADER,
    STREAM_CONTROL_HEADER_VALUE, STREAM_KEEPALIVE_FIELD_NUMBER, STREAM_KEEPALIVE_HEADER,
    STREAM_KEEPALIVE_HEADER_VALUE, STREAM_KEEPALIVE_INTERVAL, STREAM_KEEPALIVE_PAYLOAD,
    StreamControl, is_keepalive_payload,
};
#[cfg(not(target_arch = "wasm32"))]
pub use throttle_retry::ThrottleRetryTransport;
pub use timestamp::{chrono_opt_to_timestamp, chrono_to_timestamp};
#[cfg(any(feature = "tls-native-roots", feature = "tls-webpki-roots"))]
pub use transport::{
    ConnectConfigExt, RootStoreError, client_tls_config, is_caller_rejection, root_store,
};
pub use uuid::parse_uuid;

/// Build an `InvalidArgument` `ConnectError` attributing the error to a named request field.
#[must_use]
pub fn invalid_field(field: &str) -> connectrpc::ConnectError {
    connectrpc::ConnectError::new(
        connectrpc::ErrorCode::InvalidArgument,
        format!("invalid `{field}`"),
    )
}

/// Serialize a value to a JSON string for use in opaque proto string fields.
/// Returns `Internal` if serialization fails (rare — only on non-serializable types).
pub fn encode_json<T: serde::Serialize>(
    v: &T,
    what: &str,
) -> Result<String, connectrpc::ConnectError> {
    serde_json::to_string(v).map_err(|e| {
        connectrpc::ConnectError::new(
            connectrpc::ErrorCode::Internal,
            format!("serialize {what}: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use connectrpc::ErrorCode;

    #[test]
    fn invalid_field_code_and_message() {
        let err = invalid_field("org_id");
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let msg = err.message.as_deref().unwrap_or("");
        assert!(msg.contains("org_id"), "message: {msg}");
    }

    #[test]
    fn encode_json_simple_struct() {
        #[derive(serde::Serialize)]
        struct Foo {
            bar: u32,
        }
        let result = encode_json(&Foo { bar: 42 }, "foo").unwrap();
        assert_eq!(result, r#"{"bar":42}"#);
    }
}

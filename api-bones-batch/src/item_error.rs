// SPDX-License-Identifier: MIT
//! `bones.v1.ItemError` as the `ConnectError` the single call raises, and the
//! errors the runtime raises itself.

use api_bones::connect::{
    ErrorInfo, ValidationFailureDetail, honour_source_refusal, is_honoured_refusal,
    is_source_refusal, with_error_info,
};
use api_bones_transport::identity::PEER_SET_UNANCHORED;
use connectrpc::{ConnectError, ErrorCode};

use crate::key::CredentialSource;

/// `ErrorInfo.code` of a whole-call refusal for too many items.
pub const BATCH_TOO_LARGE: &str = "BATCH_TOO_LARGE";
/// `ErrorInfo.code` of an id whose request alone exceeds the size limit.
pub const BATCH_ITEM_TOO_LARGE: &str = "BATCH_ITEM_TOO_LARGE";
/// `ErrorInfo.code` of a response that does not answer the request's ids in order.
pub const BATCH_RESPONSE_MISMATCH: &str = "BATCH_RESPONSE_MISMATCH";
/// `ErrorInfo.code` of a call whose identity changed before it was sent or answered.
pub const BATCH_IDENTITY_CHANGED: &str = "BATCH_IDENTITY_CHANGED";

/// The fields of a generated `bones.v1.ItemError`, read without naming its type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemErrorParts {
    /// The Connect code token.
    pub code: String,
    /// The message the single call raises for the same cause.
    pub message: String,
    /// The item's `ErrorInfo` with its typed arguments, when it carries one.
    /// An `ErrorInfo` whose arguments break the bounds is treated as absent.
    pub info: Option<ErrorInfo>,
    /// Each `ValidationFailure` with its typed arguments. One whose arguments
    /// break the bounds is dropped.
    pub violations: Vec<ValidationFailureDetail>,
}

/// The error the single call raises for the same cause.
///
/// The code is the Connect token, the message is kept, `info` becomes the
/// `bones.v1.ErrorInfo` detail and each violation a `bones.v1.ValidationFailure`
/// detail, typed arguments included. An unknown token maps to `unknown`,
/// failing closed. Arguments that break the bounds make the result an
/// `internal` error that names the bound.
#[must_use]
pub fn item_error_to_connect(parts: &ItemErrorParts) -> ConnectError {
    let code = parts
        .code
        .parse::<ErrorCode>()
        .unwrap_or(ErrorCode::Unknown);
    let mut error = ConnectError::new(code, parts.message.clone());
    if let Some(info) = &parts.info {
        error = with_error_info(error, info);
    }
    for violation in &parts.violations {
        match violation.to_detail() {
            Ok(detail) => error = error.with_detail(detail),
            Err(bound) => {
                return ConnectError::internal(format!("invalid ValidationFailure args: {bound}"));
            }
        }
    }
    error
}

fn coded(error: ConnectError, code: &str) -> ConnectError {
    with_error_info(error, &ErrorInfo::from_code(code))
}

pub(crate) fn item_too_large(item_bytes: usize) -> ConnectError {
    coded(
        ConnectError::invalid_argument(format!(
            "an item of {item_bytes} bytes does not fit one batch request"
        )),
        BATCH_ITEM_TOO_LARGE,
    )
}

pub(crate) fn response_mismatch() -> ConnectError {
    coded(
        ConnectError::internal("the batch response does not answer the requested ids in order"),
        BATCH_RESPONSE_MISMATCH,
    )
}

pub(crate) fn identity_changed() -> ConnectError {
    coded(
        ConnectError::unauthenticated("the caller identity changed before the batch was sent"),
        BATCH_IDENTITY_CHANGED,
    )
}

/// The refusal of a credential source that declares peers: a batched client
/// has no way to verify them on its wire.
pub(crate) fn peer_set_unanchored() -> ConnectError {
    let mut info = ErrorInfo::from_code(PEER_SET_UNANCHORED);
    "bones".clone_into(&mut info.emitter);
    with_error_info(
        ConnectError::failed_precondition(format!(
            "{PEER_SET_UNANCHORED}: a batched client cannot verify a credential's peers; \
             call it through the generated SDK session"
        )),
        &info,
    )
}

/// What a caller is told when its credential source could not answer: the
/// fixed `unavailable` refusal, so none of the source's own text reaches the
/// caller.
#[must_use]
pub fn unanswered() -> ConnectError {
    ConnectError::unavailable(UNANSWERED)
}

const UNANSWERED: &str = "the host's credential source could not answer";

/// What a caller is told when its credential source failed with `error`: a
/// refusal the source marked with `source_refusal`, honoured; anything else,
/// [`unanswered`].
#[must_use]
pub fn source_failure(error: ConnectError) -> ConnectError {
    honour_source_refusal(error).unwrap_or_else(|_| unanswered())
}

/// Whether `error` is the fixed refusal for a credential source that could not
/// answer.
pub(crate) fn is_unanswered(error: &ConnectError) -> bool {
    error.code == ErrorCode::Unavailable && error.message.as_deref() == Some(UNANSWERED)
}

pub(crate) fn queue_full() -> ConnectError {
    ConnectError::resource_exhausted("too many batch requests are queued for this identity")
}

pub(crate) fn abandoned() -> ConnectError {
    ConnectError::new(ErrorCode::Canceled, "the batch request was abandoned")
}

pub(crate) fn is_identity_changed(error: &ConnectError) -> bool {
    api_bones::connect::error_info(error).is_some_and(|i| i.code == BATCH_IDENTITY_CHANGED)
}

/// Whether `error` is a server refusing the credential `source` sent it: an
/// `unauthenticated` answer, as opposed to the SDK refusing a changed
/// identity, that the source claims. A credential source's own refusal is
/// never one.
#[must_use]
pub fn refused_credential(source: &dyn CredentialSource, error: &ConnectError) -> bool {
    error.code == ErrorCode::Unauthenticated
        && !is_identity_changed(error)
        && !is_source_refusal(error)
        && !is_honoured_refusal(error)
        && source.refuses_credential(error)
}

/// Whether a failed chunk may be retried by a retry policy: `unauthenticated`,
/// an identity change and a credential source's honoured refusal never are.
#[must_use]
pub fn is_never_retried(error: &ConnectError) -> bool {
    error.code == ErrorCode::Unauthenticated
        || is_identity_changed(error)
        || is_honoured_refusal(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_bones::connect::error_info;

    use api_bones::connect::{ErrorArg, VALIDATION_FAILURE_TYPE};

    fn parts(code: &str) -> ItemErrorParts {
        ItemErrorParts {
            code: code.to_owned(),
            message: "no such widget".to_owned(),
            info: Some(
                ErrorInfo {
                    code: "WIDGET_MISSING".to_owned(),
                    emitter: "widgets".to_owned(),
                    ..Default::default()
                }
                .with_arg("widget_id", "w-1")
                .expect("valid arg")
                .with_arg("attempts", 3_i64)
                .expect("valid arg"),
            ),
            violations: vec![
                ValidationFailureDetail {
                    field: "/id".to_owned(),
                    message: "must be a uuid".to_owned(),
                    rule: "format".to_owned(),
                    ..Default::default()
                }
                .with_arg("expected", "uuid")
                .expect("valid arg"),
            ],
        }
    }

    #[test]
    fn code_message_and_info_survive() {
        let error = item_error_to_connect(&parts("not_found"));
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.message.as_deref(), Some("no such widget"));
        let info = error_info(&error).expect("info");
        assert_eq!(
            (info.code.as_str(), info.emitter.as_str()),
            ("WIDGET_MISSING", "widgets")
        );
    }

    #[test]
    fn info_args_survive() {
        let info = error_info(&item_error_to_connect(&parts("not_found"))).expect("info");
        assert_eq!(info.args.len(), 2);
        assert_eq!(info.args["widget_id"], ErrorArg::from("w-1"));
        assert_eq!(info.args["attempts"], ErrorArg::Int64(3));
    }

    #[test]
    fn violations_become_details_with_their_args() {
        let error = item_error_to_connect(&parts("invalid_argument"));
        let failures: Vec<_> = error
            .details
            .iter()
            .filter(|d| d.type_url == VALIDATION_FAILURE_TYPE)
            .collect();
        assert_eq!(failures.len(), 1);
        let bytes = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD_NO_PAD,
            failures[0].value.as_deref().expect("value"),
        )
        .expect("base64");
        let failure = ValidationFailureDetail::decode(&bytes).expect("decodes");
        assert_eq!(failure.rule, "format");
        assert_eq!(failure.args["expected"], ErrorArg::from("uuid"));
    }

    #[test]
    fn out_of_bounds_args_fail_loudly() {
        let mut broken = parts("invalid_argument");
        broken.violations[0]
            .args
            .insert("Bad Key".to_owned(), ErrorArg::Int64(1));
        let error = item_error_to_connect(&broken);
        assert_eq!(error.code, ErrorCode::Internal);
        assert!(
            error
                .message
                .as_deref()
                .is_some_and(|m| m.contains("Bad Key"))
        );

        let mut broken = parts("not_found");
        if let Some(info) = &mut broken.info {
            info.args.insert("Bad Key".to_owned(), ErrorArg::Int64(1));
        }
        assert_eq!(item_error_to_connect(&broken).code, ErrorCode::Internal);
    }

    #[test]
    fn an_unknown_token_fails_closed_as_unknown_keeping_the_message() {
        let error = item_error_to_connect(&parts("teapot"));
        assert_eq!(error.code, ErrorCode::Unknown);
        assert_eq!(error.message.as_deref(), Some("no such widget"));
    }

    #[test]
    fn identity_changes_and_unauthenticated_are_never_retried() {
        assert!(is_never_retried(&identity_changed()));
        assert!(is_never_retried(&ConnectError::unauthenticated("no")));
        assert!(!is_never_retried(&ConnectError::unavailable("down")));
    }

    #[test]
    fn an_unanswered_source_is_the_fixed_unavailable_refusal() {
        let error = unanswered();
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert!(!is_identity_changed(&error));
        assert!(is_unanswered(&error));
        assert!(!is_unanswered(&ConnectError::unavailable("down")));
        assert!(!is_unanswered(&identity_changed()));
    }

    #[test]
    fn a_marked_source_failure_is_honoured_and_any_other_is_unanswered() {
        use api_bones::connect::source_refusal;

        let refusal = source_failure(source_refusal(ConnectError::unauthenticated("signed out")));
        assert!(is_honoured_refusal(&refusal));
        assert_eq!(refusal.message.as_deref(), Some("signed out"));
        assert!(is_never_retried(&refusal));
        assert!(!refused_credential(&crate::key::Anonymous, &refusal));

        assert!(is_unanswered(&source_failure(
            ConnectError::unauthenticated("signed out")
        )));
        // A nested call's refusal returned as it is.
        assert!(is_unanswered(&source_failure(refusal)));
    }

    #[test]
    fn only_a_servers_unauthenticated_refusal_is_a_refused_credential() {
        let refused = |error| refused_credential(&crate::key::Anonymous, &error);
        assert!(refused(ConnectError::unauthenticated("no")));
        assert!(!refused(identity_changed()));
        assert!(!refused(ConnectError::unavailable("down")));
    }

    #[test]
    fn runtime_errors_carry_their_codes() {
        let cases = [
            (item_too_large(5), BATCH_ITEM_TOO_LARGE),
            (response_mismatch(), BATCH_RESPONSE_MISMATCH),
            (identity_changed(), BATCH_IDENTITY_CHANGED),
        ];
        for (error, code) in cases {
            assert_eq!(error_info(&error).expect("info").code, code);
        }
        assert_eq!(queue_full().code, ErrorCode::ResourceExhausted);
    }
}

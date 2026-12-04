// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A refusal as the ffi backend reports it: projected from the
//! `bones.sdk.v1.CallError` bytes the core failed with, so what the decoded
//! error drops (the page detail, the wait) is read from the wire.

use api_bones_sdk::__private::{decode_call_error, encode_call_error};
use api_bones_sdk::Error;
use buffa::Message as _;
use serde_json::{Map, Value};

use crate::formatted::formatted_in;
use api_bones_sdk_testkit::outcome::Refusal;
use api_bones_sdk_testkit::wire::boundary as bpb;

/// The locales a refusal is formatted for.
const LOCALES: [&str; 2] = ["en", "fr"];

/// The refusal of `bytes`, the `CallError` an export or a handle failed with.
pub(super) fn refusal(bytes: &[u8]) -> Refusal {
    let Ok(wire) = bpb::CallError::decode_from_slice(bytes) else {
        return Refusal {
            class: "undecodable".to_owned(),
            code: "UNDECODABLE".to_owned(),
            platform: String::new(),
            connect: String::new(),
            emitter: String::new(),
            page_kind: None,
            delivered_pages: None,
            delivered_items: None,
            violations: Vec::new(),
            retryable: false,
            wait_ms: None,
            message: "the error does not decode".to_owned(),
            formatted: Value::Null,
        };
    };
    let page = wire.page.as_option();
    Refusal {
        class: if page.is_some() { "page" } else { "call" }.to_owned(),
        code: wire.code.clone(),
        platform: wire.platform.clone(),
        connect: wire.connect_code.clone(),
        emitter: wire.emitter.clone(),
        page_kind: page.map(|page| page_kind(page).to_owned()),
        delivered_pages: page.map(|page| u64::from(page.delivered_pages)),
        delivered_items: page.map(|page| page.delivered_items),
        violations: decode_call_error(bytes)
            .map(|error| crate::formatted::violations_of(&error))
            .unwrap_or_default(),
        retryable: matches!(
            wire.connect_code.as_str(),
            "unavailable" | "resource_exhausted"
        ),
        wait_ms: wire.retry_after.as_option().map(|wait| {
            let seconds = u64::try_from(wait.seconds).unwrap_or(0);
            let nanos = u64::try_from(wait.nanos).unwrap_or(0);
            seconds * 1000 + nanos / 1_000_000
        }),
        message: wire.message.clone(),
        formatted: formatted(bytes),
    }
}

/// The refusal of a decoded error, as its bytes would have carried it.
pub(super) fn refusal_of_error(error: &Error) -> Refusal {
    refusal(&encode_call_error(error))
}

fn page_kind(page: &bpb::PageFailure) -> &'static str {
    use bpb::page_failure::Kind;
    match page.kind.as_known() {
        Some(Kind::KIND_CURSOR_INVALID) => "cursor_invalid",
        Some(Kind::KIND_CURSOR_EXPIRED) => "cursor_expired",
        Some(Kind::KIND_CURSOR_QUERY_MISMATCH) => "cursor_query_mismatch",
        _ => "rpc",
    }
}

/// The refusal in each locale: `{en: {text, hint}, fr: ..}`, or the rule that
/// refused to format it.
fn formatted(bytes: &[u8]) -> Value {
    let mut locales = Map::new();
    for locale in LOCALES {
        locales.insert(
            locale.to_owned(),
            formatted_in(bytes.to_vec(), locale, None),
        );
    }
    Value::Object(locales)
}

#[cfg(test)]
mod tests {
    use api_bones_sdk::PageKind;
    use buffa_types::google::protobuf::Duration;

    use super::*;

    #[test]
    fn bytes_that_are_no_call_error_are_undecodable() {
        let refusal = refusal(&[0xff, 0xff, 0xff]);
        assert_eq!(refusal.class, "undecodable");
        assert!(!refusal.retryable);
        assert_eq!(refusal.formatted, Value::Null);
    }

    #[test]
    fn a_call_error_names_its_codes_and_a_throttle_names_its_wait() {
        let plain = refusal_of_error(&Error::invalid_argument("bad"));
        assert_eq!(plain.class, "call");
        assert_eq!(plain.connect, "invalid_argument");
        assert_eq!(plain.message, "bad");
        assert_eq!(
            (plain.page_kind, plain.delivered_pages, plain.wait_ms),
            (None, None, None)
        );
        assert!(!plain.retryable);
        assert_eq!(
            refusal_of_error(&Error::canceled()).code,
            api_bones_sdk::CANCELED
        );
    }

    #[test]
    fn a_page_failure_names_its_kind_and_what_was_delivered() {
        for (kind, name) in [
            (PageKind::CursorInvalid, "cursor_invalid"),
            (PageKind::CursorExpired, "cursor_expired"),
            (PageKind::CursorQueryMismatch, "cursor_query_mismatch"),
            (PageKind::Rpc, "rpc"),
        ] {
            let refusal = refusal_of_error(&Error::internal("x").on_page(kind, 2, 5));
            assert_eq!(refusal.class, "page");
            assert_eq!(refusal.page_kind.as_deref(), Some(name));
            assert_eq!(
                (refusal.delivered_pages, refusal.delivered_items),
                (Some(2), Some(5))
            );
        }
    }

    fn throttled(connect_code: &str, wait: Option<Duration>) -> Vec<u8> {
        bpb::CallError {
            code: "RATE_LIMITED".to_owned(),
            connect_code: connect_code.to_owned(),
            message: "slow down".to_owned(),
            retry_after: wait.into(),
            ..bpb::CallError::default()
        }
        .encode_to_vec()
    }

    #[test]
    fn a_throttle_names_its_wait_in_milliseconds() {
        let wait = Duration {
            seconds: 2,
            nanos: 500_000_000,
            ..Duration::default()
        };
        let refusal = refusal(&throttled("resource_exhausted", Some(wait)));
        assert_eq!(refusal.wait_ms, Some(2500));
        assert_eq!(refusal.code, "RATE_LIMITED");
        assert_eq!(refusal.message, "slow down");
        assert_eq!(refusal.class, "call");
    }

    #[test]
    fn a_negative_wait_counts_as_zero_and_a_missing_one_is_absent() {
        let negative = Duration {
            seconds: -1,
            nanos: -5,
            ..Duration::default()
        };
        assert_eq!(
            refusal(&throttled("unavailable", Some(negative))).wait_ms,
            Some(0)
        );
        assert_eq!(refusal(&throttled("unavailable", None)).wait_ms, None);
    }

    #[test]
    fn only_an_unavailable_or_exhausted_service_is_retryable() {
        for (connect, retryable) in [
            ("unavailable", true),
            ("resource_exhausted", true),
            ("invalid_argument", false),
            ("", false),
        ] {
            assert_eq!(
                refusal(&throttled(connect, None)).retryable,
                retryable,
                "{connect}"
            );
        }
    }

    #[test]
    fn a_refusal_is_formatted_for_every_locale() {
        let refusal = refusal_of_error(&Error::internal("x"));
        let formatted = refusal.formatted.as_object().expect("an object");
        assert_eq!(
            formatted.keys().map(String::as_str).collect::<Vec<_>>(),
            ["en", "fr"]
        );
    }
}

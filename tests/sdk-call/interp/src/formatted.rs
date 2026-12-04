// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A refusal formatted through the core's formatter, as every backend reports
//! it.

use api_bones_sdk::{Arg, Error};
use api_bones_sdk_ffi::format::format_error_bytes as format_error;
use buffa::Message as _;
use serde_json::{Map, Value, json};

use api_bones_sdk_testkit::catalog;
use api_bones_sdk_testkit::outcome::{Outcome, Refusal, Violation};
use api_bones_sdk_testkit::program::Op;
use api_bones_sdk_testkit::wire::boundary as bpb;
use api_bones_test_service_l2::ERROR_CATALOGS;

/// The violations `error` carries, as a refusal reports them.
pub(super) fn violations_of(error: &Error) -> Vec<Violation> {
    error
        .violations()
        .iter()
        .map(|failure| Violation {
            field: failure.field.clone(),
            rule: failure.rule.clone(),
            message: failure.message.clone(),
            args: Value::Object(
                failure
                    .args
                    .iter()
                    .map(|(name, arg)| (name.clone(), argument(Arg::from(arg.clone()))))
                    .collect(),
            ),
        })
        .collect()
}

fn argument(arg: Arg) -> Value {
    match arg {
        Arg::String(text) => Value::String(text),
        Arg::Int64(n) => json!(n),
        Arg::Double(x) => json!(x),
        Arg::Timestamp { seconds, nanos } => json!({"seconds": seconds, "nanos": nanos}),
    }
}

/// `call_error`, the `CallError` bytes of a refusal, formatted in `locale`
/// and in `time_zone` when one is named: `{text, hint}`, or the rule that
/// refused to produce a message. The catalogs of the test service are
/// registered with the core first: the formatter resolves a code only through
/// the catalogs its emitter registered.
pub(super) fn formatted_in(call_error: Vec<u8>, locale: &str, time_zone: Option<&str>) -> Value {
    api_bones_test_service_l2::__api_bones_l2_register();
    let wire = format_error(call_error, locale, time_zone.map(str::to_owned));
    formatted_of(&wire)
}

/// The projection of the `FormatResult` bytes a formatter answered with:
/// `{text, hint}`, or the rule that refused to produce a message.
pub(super) fn formatted_of(wire: &[u8]) -> Value {
    use bpb::format_result::Outcome as Formatting;
    let Ok(result) = bpb::FormatResult::decode_from_slice(wire) else {
        return json!({"refused": "malformed_format_result"});
    };
    match result.outcome {
        Some(Formatting::Formatted(text)) => {
            let mut out = Map::new();
            out.insert("text".to_owned(), Value::String(text.text.clone()));
            if let Some(hint) = &text.hint {
                out.insert("hint".to_owned(), Value::String(hint.clone()));
            }
            Value::Object(out)
        }
        Some(Formatting::RefusedRule(rule)) => json!({"refused": rule}),
        None => json!({"refused": "no_outcome"}),
    }
}

/// The outcome of `catalog.render`: the formatted `{text, hint}` (`hint` is
/// null when the message has none), or the refusal of the formatter itself,
/// of class `format` and the rule that refused.
pub(super) fn rendering(formatted: &Value) -> Outcome {
    if let Some(rule) = formatted["refused"].as_str() {
        return Outcome::Refused {
            refusal: Refusal {
                class: "format".to_owned(),
                code: rule.to_owned(),
                platform: String::new(),
                connect: String::new(),
                emitter: String::new(),
                page_kind: None,
                delivered_pages: None,
                delivered_items: None,
                violations: Vec::new(),
                retryable: false,
                wait_ms: None,
                message: format!("the formatter refused: {rule}"),
                formatted: Value::Null,
            },
        };
    }
    Outcome::Value {
        message: "bones.sdk.v1.FormattedError".to_owned(),
        fields: json!({"text": formatted["text"], "hint": formatted["hint"]}),
    }
}

/// `op` with the catalog-title marker of its expected text replaced by the
/// title of the fixture catalog, or `None` when it holds no marker.
///
/// # Errors
/// When the marker names a locale, or a code, the fixture catalog lacks.
pub(super) fn with_catalog_title(op: &Op) -> Result<Option<Op>, String> {
    catalog::with_catalog_title(op, ERROR_CATALOGS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalog_title_is_read_from_the_catalogs_of_the_fixture() {
        let marked = Op::ExpectValue {
            of: "w".to_owned(),
            fields: json!({"text": {"$catalog_title": {
                "code": "WIDGET_LOCKED", "locale": "fr", "args": {"holder": "ada"}
            }}}),
        };
        let Some(Op::ExpectValue { fields, .. }) = with_catalog_title(&marked).unwrap() else {
            panic!("an expected value");
        };
        assert_eq!(fields["text"], "Widget verrouillé par ada");
    }

    #[test]
    fn a_format_result_is_read_as_text_a_rule_or_a_malformed_answer() {
        use bpb::format_result::{Formatted, Outcome as Formatting};
        let encode = |outcome| {
            bpb::FormatResult {
                outcome,
                ..bpb::FormatResult::default()
            }
            .encode_to_vec()
        };
        let text = Formatted {
            text: "Hi".to_owned(),
            hint: Some("Wave".to_owned()),
            ..Formatted::default()
        };
        let formatted = encode(Some(Formatting::Formatted(Box::new(text))));
        assert_eq!(
            formatted_of(&formatted),
            json!({"text": "Hi", "hint": "Wave"})
        );
        let bare = Formatted {
            text: "Hi".to_owned(),
            ..Formatted::default()
        };
        let formatted = encode(Some(Formatting::Formatted(Box::new(bare))));
        assert_eq!(formatted_of(&formatted), json!({"text": "Hi"}));
        let refused = encode(Some(Formatting::RefusedRule(
            "unknown_time_zone".to_owned(),
        )));
        assert_eq!(
            formatted_of(&refused),
            json!({"refused": "unknown_time_zone"})
        );
        assert_eq!(
            formatted_of(&encode(None)),
            json!({"refused": "no_outcome"})
        );
        assert_eq!(
            formatted_of(&[0xff, 0xff]),
            json!({"refused": "malformed_format_result"})
        );
    }

    #[test]
    fn a_formatted_message_is_a_value_with_a_null_hint_when_it_has_none() {
        let Outcome::Value { message, fields } = rendering(&json!({"text": "Hello"})) else {
            panic!("a value");
        };
        assert_eq!(message, "bones.sdk.v1.FormattedError");
        assert_eq!(fields, json!({"text": "Hello", "hint": null}));
        let Outcome::Value { fields, .. } = rendering(&json!({"text": "Hi", "hint": "Wave"}))
        else {
            panic!("a value");
        };
        assert_eq!(fields, json!({"text": "Hi", "hint": "Wave"}));
    }

    #[test]
    fn a_rule_the_formatter_refused_with_is_a_format_refusal() {
        let outcome = rendering(&json!({"refused": "unknown_time_zone"}));
        let refusal = outcome.refusal().expect("a refusal");
        assert_eq!(refusal.class, "format");
        assert_eq!(refusal.code, "unknown_time_zone");
    }
}

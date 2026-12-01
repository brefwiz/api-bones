// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A refusal formatted through the core's formatter, as every backend reports
//! it.

use api_bones_sdk_ffi::format_error;
use buffa::Message as _;
use serde_json::{Map, Value, json};

use crate::wire::boundary as bpb;

/// `call_error`, the `CallError` bytes of a refusal, formatted in `locale`:
/// `{text, hint}`, or the rule that refused to produce a message.
pub(super) fn formatted_in(call_error: Vec<u8>, locale: &str) -> Value {
    use bpb::format_result::Outcome as Formatting;
    let wire = format_error(call_error, locale, None);
    let Ok(result) = bpb::FormatResult::decode_from_slice(&wire) else {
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

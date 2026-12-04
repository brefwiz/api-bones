// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The arguments messages of the test service's exports, encoded by hand from
//! the JSON a program names them with: the generated types of the arguments
//! are private to the service crate, and only their field numbers cross.

use api_bones_test_service_l2 as l2;
use buffa::Message as _;
use serde_json::{Value, json};

fn varint(mut n: u64, out: &mut Vec<u8>) {
    loop {
        let low = u8::try_from(n & 0x7f).unwrap_or(0);
        n >>= 7;
        if n == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

fn string_field(field: u64, text: &str, out: &mut Vec<u8>) {
    varint((field << 3) | 2, out);
    varint(u64::try_from(text.len()).unwrap_or(0), out);
    out.extend_from_slice(text.as_bytes());
}

fn uint_field(field: u64, value: u64, out: &mut Vec<u8>) {
    varint(field << 3, out);
    varint(value, out);
}

fn text(args: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| args.get(key).and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

/// A number the program wrote as a number or, for 64-bit values, as a string.
fn uint(args: &Value, key: &str) -> u64 {
    match args.get(key) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn int(args: &Value, key: &str) -> i64 {
    match args.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

/// `GetWidgetArgs`.
pub(super) fn get_widget(args: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    string_field(1, &text(args, &["id"]), &mut out);
    out
}

/// `OpenViewArgs`.
pub(super) fn open_view(args: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    string_field(1, &text(args, &["id"]), &mut out);
    out
}

/// `KindIsArgs`.
pub(super) fn kind_is(args: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    string_field(1, &text(args, &["kind"]), &mut out);
    out
}

/// `ListWidgetPartsArgs`.
pub(super) fn list_widget_parts(args: &Value, page_size: Option<u32>) -> Vec<u8> {
    let mut out = Vec::new();
    string_field(1, &text(args, &["widget_id"]), &mut out);
    if let Some(size) = page_size {
        uint_field(2, u64::from(size), &mut out);
    }
    out
}

/// `ListNumbersArgs`.
pub(super) fn list_numbers(page_size: Option<u32>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(size) = page_size {
        uint_field(1, u64::from(size), &mut out);
    }
    out
}

/// `BatchGetWidgetsArgs`.
pub(super) fn batch_get_widgets(ids: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for id in ids {
        string_field(1, id, &mut out);
    }
    out
}

/// `WatchArgs`.
pub(super) fn watch(ticks: u32) -> Vec<u8> {
    let mut out = Vec::new();
    uint_field(1, u64::from(ticks), &mut out);
    out
}

/// `DoubledArgs`.
pub(super) fn doubled(args: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    uint_field(1, uint(args, "value"), &mut out);
    out
}

/// `ClampArgs`.
pub(super) fn clamp(args: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    for (field, key) in [(1, "value"), (2, "low"), (3, "high")] {
        uint_field(field, uint(args, key), &mut out);
    }
    out
}

/// `NumbersOptions`.
pub(super) fn numbers_options(default_page_size: Option<u32>) -> Vec<u8> {
    l2::NumbersOptions {
        default_page_size,
        ..l2::NumbersOptions::default()
    }
    .encode_to_vec()
}

/// `EightFields`, every field the program names.
pub(super) fn eight_fields(args: &Value) -> Vec<u8> {
    l2::EightFields {
        name: text(args, &["name"]),
        quantity: u32::try_from(uint(args, "quantity")).unwrap_or(0),
        active: args.get("active").and_then(Value::as_bool).unwrap_or(false),
        ratio: args.get("ratio").and_then(Value::as_f64).unwrap_or(0.0),
        offset: int(args, "offset"),
        note: text(args, &["note"]),
        limit: i32::try_from(int(args, "limit")).unwrap_or(0),
        serial: uint(args, "serial"),
        ..l2::EightFields::default()
    }
    .encode_to_vec()
}

/// The fields of an `EightFields` by proto name, every one present and the
/// 64-bit ones as strings.
pub(super) fn eight_fields_json(fields: &l2::EightFields) -> Value {
    json!({
        "name": fields.name,
        "quantity": fields.quantity,
        "active": fields.active,
        "ratio": fields.ratio,
        "offset": fields.offset.to_string(),
        "note": fields.note,
        "limit": fields.limit,
        "serial": fields.serial.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_varint_of_more_than_seven_bits_spans_bytes() {
        let mut out = Vec::new();
        varint(300, &mut out);
        assert_eq!(out, [0xac, 0x02]);
    }

    #[test]
    fn a_widget_is_asked_for_by_its_id() {
        assert_eq!(get_widget(&json!({"id": "w1"})), [0x0a, 2, b'w', b'1']);
    }

    #[test]
    fn a_view_is_opened_by_its_id_and_a_kind_is_asked_by_its_name() {
        assert_eq!(open_view(&json!({"id": "w1"})), [0x0a, 2, b'w', b'1']);
        assert_eq!(open_view(&json!({})), [0x0a, 0]);
        assert_eq!(
            kind_is(&json!({"kind": "gear"})),
            [0x0a, 4, b'g', b'e', b'a', b'r']
        );
        assert_eq!(kind_is(&json!({})), [0x0a, 0]);
    }

    #[test]
    fn widget_parts_name_the_widget_and_the_page_size_when_there_is_one() {
        let sized = list_widget_parts(&json!({"widget_id": "w"}), Some(2));
        assert_eq!(sized, [0x0a, 1, b'w', 0x10, 2]);
        assert_eq!(
            list_widget_parts(&json!({"widget_id": "w"}), None),
            [0x0a, 1, b'w']
        );
    }

    #[test]
    fn numbers_name_the_page_size_only_when_there_is_one() {
        assert_eq!(list_numbers(Some(3)), [0x08, 3]);
        assert_eq!(list_numbers(None), [] as [u8; 0]);
    }

    #[test]
    fn a_batch_repeats_one_field_per_id() {
        assert_eq!(
            batch_get_widgets(&["a".to_owned(), "b".to_owned()]),
            [0x0a, 1, b'a', 0x0a, 1, b'b']
        );
    }

    #[test]
    fn a_watch_names_its_ticks_and_a_clamp_its_three_bounds() {
        assert_eq!(watch(4), [0x08, 4]);
        assert_eq!(
            clamp(&json!({"value": 9, "low": 1, "high": 5})),
            [0x08, 9, 0x10, 1, 0x18, 5]
        );
    }

    #[test]
    fn eight_fields_survive_a_round_trip_with_64_bit_values_as_strings() {
        let args = json!({
            "name": "n", "quantity": 3, "active": true, "ratio": 1.5, "offset": "-7",
            "note": "x", "limit": -2, "serial": "18446744073709551615",
        });
        let decoded = l2::EightFields::decode_from_slice(&eight_fields(&args)).expect("decodes");
        assert_eq!(
            eight_fields_json(&decoded),
            json!({
                "name": "n", "quantity": 3, "active": true, "ratio": 1.5, "offset": "-7",
                "note": "x", "limit": -2, "serial": "18446744073709551615",
            })
        );
    }

    #[test]
    fn the_options_carry_the_default_page_size_when_there_is_one() {
        assert_eq!(numbers_options(Some(1)), [0x08, 1]);
        assert_eq!(numbers_options(None), [] as [u8; 0]);
    }
}

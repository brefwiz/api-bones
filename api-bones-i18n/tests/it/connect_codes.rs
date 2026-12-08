// SPDX-License-Identifier: MIT
//! The canonical status names, read from the embedded catalogs the way a
//! consumer reads them.

use std::collections::BTreeMap;

use api_bones_i18n::platform_catalogs;

const STATUS_NAMES: [&str; 16] = [
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

#[test]
fn every_status_name_has_an_english_title_and_description() {
    let (_, json) = platform_catalogs()
        .iter()
        .find(|(locale, _)| *locale == "en")
        .expect("the en catalog is embedded");
    let entries: BTreeMap<String, String> = serde_json::from_str(json).expect("a flat catalog");
    for code in STATUS_NAMES {
        for part in ["title", "description"] {
            let key = format!("bones.errors.{code}.{part}");
            let text = entries.get(&key).unwrap_or_else(|| panic!("no {key}"));
            assert!(!text.is_empty() && !text.contains('{'), "{key}: {text}");
        }
    }
}

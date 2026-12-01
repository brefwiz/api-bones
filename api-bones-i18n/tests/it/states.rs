// SPDX-License-Identifier: MIT
//! The shipped `@state` catalogs, read the way a consumer reads them.

use std::path::Path;

use api_bones_i18n::PLATFORM_LOCALES;
use api_bones_i18n::states::{STATE_CODES, check_state_catalogs, phrase};

const CATALOGS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/catalogs/states");

#[test]
fn the_shipped_catalogs_pass_the_check() {
    check_state_catalogs(Path::new(CATALOGS)).unwrap();
}

#[test]
fn every_platform_locale_answers_every_state() {
    for code in STATE_CODES {
        for locale in PLATFORM_LOCALES {
            let text = phrase(code, locale).unwrap_or_else(|| panic!("{code} in {locale}"));
            assert_ne!(text, "", "{code} in {locale}");
        }
    }
}

#[test]
fn a_locale_without_a_catalog_never_answers_with_english() {
    assert!(phrase("not_found", "en").is_some());
    assert_eq!(phrase("not_found", "de-AT"), None);
    assert_eq!(phrase("not_found", "fr-CA"), None);
}

#[test]
fn the_phrases_describe_the_situation() {
    assert_eq!(
        phrase("unauthenticated", "en"),
        Some("The caller is not signed in")
    );
    assert_eq!(
        phrase("permission_denied", "en"),
        Some("The caller is signed in but is not allowed to do this")
    );
}

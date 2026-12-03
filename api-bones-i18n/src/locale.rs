// SPDX-License-Identifier: MIT
//! The platform locale registry and Accept-Language negotiation. The registry
//! is the committed copy of core-ui's `platformLocales.ts`; the unit test
//! below asserts both stay equal.

/// The locale every negotiation falls back to.
pub const DEFAULT_LOCALE: &str = "en";

/// The 29 platform locales, in registry order.
pub const PLATFORM_LOCALES: [&str; 29] = [
    "en", "fr", "de", "es", "it", "pt-BR", "nl", "sv", "da", "fi", "nb", "pl", "cs", "sk", "sl",
    "hr", "hu", "ro", "bg", "el", "et", "lv", "lt", "tr", "ja", "ko", "zh-Hans", "he", "ar",
];

/// The locales kept for UI and error text beside the platform set.
pub const KEPT_LOCALES: [&str; 1] = ["ty-PF"];

/// Every locale UI and error text is negotiated over: [`PLATFORM_LOCALES`] in
/// registry order, then [`KEPT_LOCALES`].
pub const UI_LOCALES: [&str; 30] = [
    "en", "fr", "de", "es", "it", "pt-BR", "nl", "sv", "da", "fi", "nb", "pl", "cs", "sk", "sl",
    "hr", "hu", "ro", "bg", "el", "et", "lv", "lt", "tr", "ja", "ko", "zh-Hans", "he", "ar",
    "ty-PF",
];

/// How a kept locale CLDR has no data for is formatted: `(locale, locale whose
/// number, date and time data it uses, locale whose plural rules it uses)`.
/// `ja` selects the `other` category only, so a `ty-PF` message writes `other`
/// and, where it needs them, `=N` branches.
pub const FORMAT_LOCALES: [(&str, &str, &str); 1] = [("ty-PF", "fr-PF", "ja")];

/// The `(formatting, plural rules)` locales of `locale`: its
/// [`FORMAT_LOCALES`] entry, else `locale` itself for both.
pub(crate) fn formatting_locales(locale: &str) -> (&str, &str) {
    FORMAT_LOCALES
        .iter()
        .find(|(code, _, _)| code.eq_ignore_ascii_case(locale))
        .map_or((locale, locale), |&(_, format, plural)| (format, plural))
}

/// Lower-case alias to platform locale.
pub const ALIASES: [(&str, &str); 7] = [
    ("no", "nb"),
    ("nn", "nb"),
    ("iw", "he"),
    ("pt", "pt-BR"),
    ("zh", "zh-Hans"),
    ("zh-cn", "zh-Hans"),
    ("zh-sg", "zh-Hans"),
];

fn exact(lower: &str) -> Option<&'static str> {
    UI_LOCALES
        .iter()
        .copied()
        .find(|code| code.eq_ignore_ascii_case(lower))
        .or_else(|| {
            ALIASES
                .iter()
                .find(|(alias, _)| *alias == lower)
                .map(|&(_, code)| code)
        })
}

/// The UI locale one tag selects: trim, `_` to `-`, case-insensitive; the
/// exact code, else an alias, else the language subtag (through the aliases,
/// else the kept locale of that language). A `zh-*` tag selects `zh-Hans` by its language only when a subtag
/// is `hans`. `*` and the empty tag select nothing.
#[must_use]
pub fn match_locale(tag: &str) -> Option<&'static str> {
    let lower = tag.trim().replace('_', "-").to_ascii_lowercase();
    if lower.is_empty() || lower == "*" {
        return None;
    }
    if let Some(code) = exact(&lower) {
        return Some(code);
    }
    let mut subtags = lower.split('-');
    let primary = subtags.next()?;
    if primary == "zh" {
        return subtags.any(|subtag| subtag == "hans").then_some("zh-Hans");
    }
    exact(primary).or_else(|| {
        KEPT_LOCALES
            .iter()
            .copied()
            .find(|code| language(code) == primary)
    })
}

fn quality(params: &str) -> Option<f64> {
    let mut q = 1.0;
    for param in params.split(';') {
        let param = param.trim();
        if let Some(value) = param
            .strip_prefix("q=")
            .or_else(|| param.strip_prefix("Q="))
        {
            q = value.trim().parse::<f64>().ok()?;
        }
    }
    (q.is_finite() && q > 0.0 && q <= 1.0).then_some(q)
}

/// The UI locale for a BCP 47 tag or an Accept-Language value: entries
/// by descending `q` (ties in header order, `q=0` refused), the first that
/// matches, else [`DEFAULT_LOCALE`].
#[must_use]
pub fn negotiate_locale(requested: &str) -> &'static str {
    let mut entries: Vec<(f64, &str)> = requested
        .split(',')
        .filter_map(|entry| {
            let (tag, params) = entry.split_once(';').unwrap_or((entry, ""));
            Some((quality(params)?, tag))
        })
        .collect();
    entries.sort_by(|a, b| b.0.total_cmp(&a.0));
    entries
        .into_iter()
        .find_map(|(_, tag)| match_locale(tag))
        .unwrap_or(DEFAULT_LOCALE)
}

/// The longest language tag [`canonical_tag`] accepts.
const MAX_TAG_LEN: usize = 35;

/// The text is not a well-formed language tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidLanguageTag {
    /// The text as given.
    pub tag: String,
}

impl std::fmt::Display for InvalidLanguageTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "'{}' is not a language tag", self.tag)
    }
}

impl std::error::Error for InvalidLanguageTag {}

/// The canonical BCP 47 form of a language tag, for stored content.
///
/// The language is lower case, a four-letter script title case, a two-letter
/// region upper case, everything else lower case; `_` reads as `-` and
/// surrounding blanks are trimmed. Any well-formed tag is accepted, not only
/// the platform's locales: a tour written for French Polynesia is `ty-PF`.
///
/// # Errors
/// [`InvalidLanguageTag`] naming the text when it is not a language tag.
pub fn canonical_tag(raw: &str) -> Result<String, InvalidLanguageTag> {
    let bad = || InvalidLanguageTag {
        tag: raw.to_owned(),
    };
    let tag = raw.trim().replace('_', "-");
    if tag.is_empty() || tag.len() > MAX_TAG_LEN {
        return Err(bad());
    }
    let mut out = Vec::new();
    let mut after_singleton = false;
    for (index, subtag) in tag.split('-').enumerate() {
        if subtag.is_empty()
            || subtag.len() > 8
            || !subtag.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(bad());
        }
        let lower = subtag.to_ascii_lowercase();
        let alphabetic = subtag.chars().all(|c| c.is_ascii_alphabetic());
        if index == 0 {
            if !(2..=3).contains(&subtag.len()) || !alphabetic {
                return Err(bad());
            }
            out.push(lower);
        } else if after_singleton {
            out.push(lower);
        } else if subtag.len() == 1 {
            after_singleton = true;
            out.push(lower);
        } else if subtag.len() == 4 && alphabetic {
            let mut chars = lower.chars();
            let head = chars.next().map(|c| c.to_ascii_uppercase());
            out.push(head.into_iter().chain(chars).collect());
        } else if subtag.len() == 2 && alphabetic {
            out.push(subtag.to_ascii_uppercase());
        } else {
            out.push(lower);
        }
    }
    if after_singleton && out.last().is_some_and(|last| last.len() == 1) {
        return Err(bad());
    }
    Ok(out.join("-"))
}

fn language(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

/// Whether two tags are the same language for stored content: both select the
/// same platform locale, or both are outside the registry and share their
/// language subtag.
fn same_language(a: &str, b: &str) -> bool {
    match (match_locale(a), match_locale(b)) {
        (Some(x), Some(y)) => x == y,
        (None, None) => language(a.trim()).eq_ignore_ascii_case(language(b.trim())),
        _ => false,
    }
}

/// The canonical tags an Accept-Language value asks for, best first (by
/// descending `q`, ties in header order; `q=0` and `*` are not asked for; a
/// malformed entry is skipped).
fn requested_tags(accept_language: &str) -> Vec<String> {
    let mut entries: Vec<(f64, String)> = accept_language
        .split(',')
        .filter_map(|entry| {
            let (tag, params) = entry.split_once(';').unwrap_or((entry, ""));
            Some((quality(params)?, canonical_tag(tag).ok()?))
        })
        .collect();
    entries.sort_by(|a, b| b.0.total_cmp(&a.0));
    entries.into_iter().map(|(_, tag)| tag).collect()
}

/// The locale of stored per-locale content a reader is served.
///
/// Stored content tags are not UI locales: `fr-CA` and `ty-PF` are kept as
/// written. For each tag the reader asks for (`accept_language`, by `q`):
/// the same canonical tag in `available`, else the first available tag of the
/// same language (both select the same platform locale through
/// [`match_locale`], or both are outside the registry with the same language
/// subtag; `zh-Hant` is not `zh-Hans`). When nothing matches: `primary` if
/// available, else the first available tag. Never empty: with nothing
/// available the answer is `primary`.
#[must_use]
pub fn pick_content_locale(accept_language: &str, available: &[String], primary: &str) -> String {
    let canonical = |tag: &str| canonical_tag(tag).unwrap_or_else(|_| tag.to_owned());
    let keys: Vec<String> = available.iter().map(|tag| canonical(tag)).collect();
    for wanted in requested_tags(accept_language) {
        if let Some(at) = keys.iter().position(|have| *have == wanted) {
            return available[at].clone();
        }
        if let Some(at) = keys.iter().position(|have| same_language(have, &wanted)) {
            return available[at].clone();
        }
    }
    let primary_key = canonical(primary);
    keys.iter()
        .position(|have| *have == primary_key)
        .or(if available.is_empty() { None } else { Some(0) })
        .map_or_else(|| primary.to_owned(), |at| available[at].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_equals_the_committed_core_ui_copy() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/features/fixtures/error_localization/platform_locales.json"
        ))
        .unwrap();
        assert_eq!(fixture["default"], DEFAULT_LOCALE);
        let locales: Vec<&str> = fixture["locales"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(locales, PLATFORM_LOCALES);
        assert_eq!(fixture["kept"], serde_json::json!(KEPT_LOCALES));
        assert_eq!(
            UI_LOCALES.to_vec(),
            [&PLATFORM_LOCALES[..], &KEPT_LOCALES[..]].concat()
        );
        let formats = fixture["formats"].as_object().unwrap();
        assert_eq!(formats.len(), FORMAT_LOCALES.len());
        for (code, format, plural) in FORMAT_LOCALES {
            assert_eq!(formats[code]["format"], format, "{code}");
            assert_eq!(formats[code]["plural"], plural, "{code}");
            assert_eq!(formatting_locales(code), (format, plural));
        }
        assert_eq!(formatting_locales("fr"), ("fr", "fr"));
        let aliases = fixture["aliases"].as_object().unwrap();
        assert_eq!(aliases.len(), ALIASES.len());
        for (alias, code) in ALIASES {
            assert_eq!(aliases[alias], code, "{alias}");
        }
    }

    #[test]
    fn matches_exact_alias_and_language() {
        let cases = [
            ("fr", Some("fr")),
            (" FR ", Some("fr")),
            ("pt_br", Some("pt-BR")),
            ("pt-PT", Some("pt-BR")),
            ("pt", Some("pt-BR")),
            ("fr-CA", Some("fr")),
            ("en-GB", Some("en")),
            ("no", Some("nb")),
            ("no-NO", Some("nb")),
            ("nn-NO", Some("nb")),
            ("iw", Some("he")),
            ("zh", Some("zh-Hans")),
            ("zh-CN", Some("zh-Hans")),
            ("zh-sg", Some("zh-Hans")),
            ("zh-Hans-CN", Some("zh-Hans")),
            ("zh-hans", Some("zh-Hans")),
            ("zh-Hant", None),
            ("zh-TW", None),
            ("ty-PF", Some("ty-PF")),
            (" TY_pf ", Some("ty-PF")),
            ("ty", Some("ty-PF")),
            ("ty-FR", Some("ty-PF")),
            ("fr-PF", Some("fr")),
            ("*", None),
            ("", None),
            ("  ", None),
            ("xx", None),
        ];
        for (tag, want) in cases {
            assert_eq!(match_locale(tag), want, "{tag:?}");
        }
    }

    #[test]
    fn negotiates_a_tag_and_a_header() {
        assert_eq!(negotiate_locale("fr"), "fr");
        assert_eq!(negotiate_locale("ty-PF, fr;q=0.8"), "ty-PF");
        assert_eq!(negotiate_locale("xx"), "en");
        assert_eq!(negotiate_locale(""), "en");
        assert_eq!(negotiate_locale("de;q=0.5, fr;q=0.9"), "fr");
        assert_eq!(negotiate_locale("de, fr"), "de", "ties keep header order");
        assert_eq!(
            negotiate_locale("xx, fr;q=0.3"),
            "fr",
            "an unmatched entry is skipped"
        );
        assert_eq!(negotiate_locale("fr;q=0, de;q=0.1"), "de", "q=0 is refused");
        assert_eq!(negotiate_locale("fr;q=0"), "en");
        assert_eq!(negotiate_locale("*, es;q=0.4"), "es");
        assert_eq!(
            negotiate_locale("fr;q=abc, it"),
            "it",
            "a malformed q refuses the entry"
        );
        assert_eq!(negotiate_locale("zh-TW, ja;q=0.2"), "ja");
    }

    /// The shared contract for content-locale negotiation. This unit test, the
    /// Gherkin scenarios and the TypeScript twin in `api-bones-connect-ts` all
    /// drive the cases of `content_locale_cases.json`.
    #[test]
    fn every_content_locale_case_holds() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../tests/features/fixtures/error_localization/content_locale_cases.json"
        ))
        .unwrap();
        assert!(cases.len() > 30);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let expect = case["expect"].as_str().map(str::to_owned);
            let got = if case["fn"] == "canonical_tag" {
                canonical_tag(case["tag"].as_str().unwrap()).ok()
            } else {
                assert_eq!(case["fn"], "pick_content_locale", "{name}");
                let available: Vec<String> = case["available"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect();
                Some(pick_content_locale(
                    case["accept_language"].as_str().unwrap(),
                    &available,
                    case["primary"].as_str().unwrap(),
                ))
            };
            assert_eq!(got, expect, "{name}");
        }
    }

    #[test]
    fn a_refused_tag_names_itself() {
        let err = canonical_tag("fr CA").unwrap_err();
        assert_eq!(err.tag, "fr CA");
        assert_eq!(err.to_string(), "'fr CA' is not a language tag");
    }
}

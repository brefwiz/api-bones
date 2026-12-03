// SPDX-License-Identifier: MIT
//! The canonical `@state` catalog: one developer-facing phrase per scenario
//! state, in the UI locales.
//!
//! A state is `happy` or one of the sixteen lowercase Connect error codes
//! ([`STATE_CODES`], a closed set). Its phrase describes the situation the
//! scenario puts the call in ("the caller is not signed in"), not the error
//! shown to a viewer. The catalogs are `catalogs/states/<locale>.json`: a flat
//! map `bones.states.<code>.title` to a plain-text phrase with no
//! placeholders or markup, written as pretty JSON with LF line ends, NFC text
//! and keys in code-point order. A non-English locale carries a
//! `<locale>.sources.json` sidecar mapping each key to the
//! [`source_hash`] of the English phrase it was made from, so a changed
//! English phrase marks the translation stale.
//!
//! [`phrase`] answers from the catalogs embedded at compile time, for the
//! exact locale asked: it never falls back to English, so a caller that wants
//! the fallback asks for `en` itself. [`check_state_catalogs`] is the check
//! every catalog change must pass.
//!
//! Locales whose translation is still owed are listed in
//! `pending.locales.json`, dated and shrink-only: the list may only lose
//! locales of the [`PENDING_BASELINE`], and a locale whose catalog exists
//! must leave it.
//! The file is absent while every UI locale ships a catalog. A kept locale
//! is outside the baseline, so its catalog cannot be owed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::OnceLock;
use std::{fmt, fs};

use unicode_normalization::UnicodeNormalization as _;

use crate::locale::UI_LOCALES;

/// The closed set of scenario states: `happy` and the sixteen Connect codes,
/// each matching `^[a-z][a-z0-9_]{0,63}$`.
pub const STATE_CODES: [&str; 17] = [
    "happy",
    "canceled",
    "unknown",
    "invalid_argument",
    "deadline_exceeded",
    "not_found",
    "already_exists",
    "permission_denied",
    "resource_exhausted",
    "failed_precondition",
    "aborted",
    "out_of_range",
    "unimplemented",
    "internal",
    "unavailable",
    "data_loss",
    "unauthenticated",
];

/// The platform locales other than `en` and `fr`. `pending.locales.json` may
/// list any subset of them and no other locale, so the allowlist can only
/// shrink.
pub const PENDING_BASELINE: [&str; 27] = [
    "de", "es", "it", "pt-BR", "nl", "sv", "da", "fi", "nb", "pl", "cs", "sk", "sl", "hr", "hu",
    "ro", "bg", "el", "et", "lv", "lt", "tr", "ja", "ko", "zh-Hans", "he", "ar",
];

/// The allowlist file of the locales still owed, beside the catalogs.
const PENDING_FILE: &str = "pending.locales.json";

/// The `(locale, json)` pairs of `catalogs/states`, sorted by locale.
const EMBEDDED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/state_catalogs.rs"));

type Phrases = HashMap<&'static str, &'static str>;

/// The catalog key of `code`'s phrase.
fn key_of(code: &str) -> String {
    format!("bones.states.{code}.title")
}

/// The phrase of state `code` in exactly `locale`, or `None` when `code` is
/// not a [`STATE_CODES`] entry or no catalog of that locale is embedded. There
/// is no fallback: `fr-FR` and `pt` are not `fr` and `pt-BR`, and a locale
/// without a catalog does not answer with the English phrase.
#[must_use]
pub fn phrase(code: &str, locale: &str) -> Option<&'static str> {
    static CATALOGS: OnceLock<HashMap<&'static str, Phrases>> = OnceLock::new();
    CATALOGS
        .get_or_init(|| {
            EMBEDDED
                .iter()
                .map(|&(locale, json)| (locale, phrases(json)))
                .collect()
        })
        .get(locale)?
        .get(code)
        .copied()
}

/// The phrases of one embedded catalog, keyed by state code. The strings are
/// leaked once, when the catalogs are first read, so a phrase is `'static`.
fn phrases(json: &str) -> Phrases {
    let entries: BTreeMap<String, String> = serde_json::from_str(json).unwrap_or_default();
    STATE_CODES
        .iter()
        .filter_map(|&code| {
            let text = entries.get(&key_of(code))?;
            Some((code, &*Box::leak(text.clone().into_boxed_str())))
        })
        .collect()
}

/// The `sourceHash` of `text`: `fnv1a-64/utf8/nfc/lf:v1`. The text is put in
/// NFC, CRLF and a lone CR become LF, the UTF-8 bytes are hashed with 64-bit
/// FNV-1a, and the digest is 16 lowercase hex digits.
#[must_use]
pub fn source_hash(text: &str) -> String {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let normalised: String = text.nfc().collect();
    let normalised = normalised.replace("\r\n", "\n").replace('\r', "\n");
    let hash = normalised.bytes().fold(OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    format!("{hash:016x}")
}

/// What is wrong with a state catalog directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateProblem {
    /// The directory or a file in it cannot be read.
    Unreadable(String),
    /// A `.json` file that is neither a catalog, a sidecar nor the allowlist.
    UnexpectedFile,
    /// A catalog whose locale is not one of the [`UI_LOCALES`].
    NotPlatformLocale,
    /// The directory has no `en.json`.
    NoEnglish,
    /// An English catalog has a sidecar: English is the source.
    EnglishSidecar,
    /// The file is not a JSON object of strings.
    NotACatalog,
    /// The file is not pretty JSON with two-space indent, a final LF and keys
    /// in code-point order.
    NotCanonical,
    /// A state code with no phrase.
    MissingKey(String),
    /// A key that is not `bones.states.<code>.title` of a [`STATE_CODES`] entry.
    KeyOutsideCodes(String),
    /// An empty phrase, or one with leading or trailing whitespace.
    BlankPhrase(String),
    /// A phrase with a placeholder, markup or control character.
    NotPlainText {
        /// The catalog key.
        key: String,
        /// The first offending character.
        found: char,
    },
    /// A phrase that is not in Unicode NFC.
    NotNfc(String),
    /// A translation with no sidecar.
    MissingSources,
    /// A sidecar with no catalog beside it.
    SourcesWithoutCatalog,
    /// A key of the catalog with no source hash.
    MissingSourceHash(String),
    /// A sidecar key that is not a catalog key.
    SourceKeyOutsideCatalog(String),
    /// A source hash that is not the hash of the current English phrase.
    StaleSourceHash {
        /// The catalog key.
        key: String,
        /// The hash of the current English phrase.
        expected: String,
        /// The hash the sidecar records.
        found: String,
    },
    /// A platform locale with neither a catalog nor a place in the allowlist.
    MissingLocale,
    /// The allowlist is not `{"since": "YYYY-MM-DD", "locales": [...]}`.
    PendingMalformed,
    /// An allowlisted locale that is not in [`PENDING_BASELINE`]: the list may
    /// only shrink.
    PendingNotInBaseline(String),
    /// An allowlisted locale listed twice.
    PendingDuplicate(String),
    /// An allowlisted locale whose catalog exists: remove it from the list.
    PendingButPresent(String),
}

impl fmt::Display for StateProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(why) => write!(f, "cannot be read: {why}"),
            Self::UnexpectedFile => f.write_str("is not a catalog, a sidecar or the allowlist"),
            Self::NotPlatformLocale => f.write_str("is not named after a platform or kept locale"),
            Self::NoEnglish => f.write_str("the English catalog en.json is missing"),
            Self::EnglishSidecar => f.write_str("English is the source and has no sidecar"),
            Self::NotACatalog => f.write_str("is not a JSON object of strings"),
            Self::NotCanonical => {
                f.write_str("is not pretty JSON with a final LF and keys in code-point order")
            }
            Self::MissingKey(code) => write!(f, "no phrase for the state `{code}`"),
            Self::KeyOutsideCodes(key) => write!(f, "`{key}` is not the title of a state code"),
            Self::BlankPhrase(key) => write!(f, "`{key}` is empty or padded with whitespace"),
            Self::NotPlainText { key, found } => write!(
                f,
                "`{key}` holds `{}`: a phrase is plain text with no placeholder or markup",
                found.escape_debug()
            ),
            Self::NotNfc(key) => write!(f, "`{key}` is not in Unicode NFC"),
            Self::MissingSources => f.write_str("a translation needs a .sources.json sidecar"),
            Self::SourcesWithoutCatalog => f.write_str("has no catalog beside it"),
            Self::MissingSourceHash(key) => write!(f, "no source hash for `{key}`"),
            Self::SourceKeyOutsideCatalog(key) => {
                write!(f, "`{key}` is not a key of the catalog")
            }
            Self::StaleSourceHash {
                key,
                expected,
                found,
            } => write!(
                f,
                "`{key}` records source hash {found} but the English phrase hashes to {expected}"
            ),
            Self::MissingLocale => {
                f.write_str("no catalog, and the locale is not in the pending allowlist")
            }
            Self::PendingMalformed => {
                f.write_str("the allowlist is not {\"since\": \"YYYY-MM-DD\", \"locales\": [...]}")
            }
            Self::PendingNotInBaseline(locale) => write!(
                f,
                "`{locale}` is not in the pending baseline: the allowlist may only shrink"
            ),
            Self::PendingDuplicate(locale) => write!(f, "`{locale}` is listed twice"),
            Self::PendingButPresent(locale) => write!(
                f,
                "`{locale}` has a catalog and must leave the pending allowlist"
            ),
        }
    }
}

/// One refusal: the file it concerns and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateIssue {
    /// The file name in the directory, or the locale for a missing catalog.
    pub file: String,
    /// What is wrong.
    pub problem: StateProblem,
}

impl fmt::Display for StateIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file, self.problem)
    }
}

/// What a directory listing found.
#[derive(Default)]
struct Listing {
    catalogs: BTreeSet<String>,
    sidecars: BTreeSet<String>,
    pending: bool,
    stray: Vec<String>,
}

fn list(dir: &Path) -> std::io::Result<Listing> {
    let mut listing = Listing::default();
    for entry in fs::read_dir(dir)? {
        let Ok(name) = entry?.file_name().into_string() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if name == PENDING_FILE {
            listing.pending = true;
        } else if let Some(locale) = stem.strip_suffix(".sources").filter(|l| plain_stem(l)) {
            listing.sidecars.insert(locale.to_owned());
        } else if plain_stem(stem) {
            listing.catalogs.insert(stem.to_owned());
        } else {
            listing.stray.push(name);
        }
    }
    Ok(listing)
}

fn plain_stem(stem: &str) -> bool {
    !stem.is_empty() && !stem.contains('.')
}

/// Check the state catalogs in `dir`: `en.json`, each translation with its
/// `<locale>.sources.json` sidecar, and `pending.locales.json`.
///
/// Every catalog must be canonical JSON holding exactly one plain-text,
/// NFC phrase for each of [`STATE_CODES`] and nothing else, and be named after
/// a UI locale. Each translation's sidecar must hold, for every key, the
/// [`source_hash`] of the current English phrase. Every UI locale
/// without a catalog must be in the pending allowlist, and the allowlist must
/// hold only [`PENDING_BASELINE`] locales that have no catalog.
///
/// # Errors
///
/// Every [`StateIssue`] found, in file order.
pub fn check_state_catalogs(dir: &Path) -> Result<(), Vec<StateIssue>> {
    let listing = match list(dir) {
        Ok(listing) => listing,
        Err(err) => {
            return Err(vec![issue(
                &dir.display().to_string(),
                StateProblem::Unreadable(err.to_string()),
            )]);
        }
    };
    let mut issues: Vec<StateIssue> = listing
        .stray
        .iter()
        .map(|name| issue(name, StateProblem::UnexpectedFile))
        .collect();
    let english = if listing.catalogs.contains("en") {
        read_catalog(dir, "en", &mut issues)
    } else {
        issues.push(issue("en.json", StateProblem::NoEnglish));
        None
    };
    if listing.sidecars.contains("en") {
        issues.push(issue("en.sources.json", StateProblem::EnglishSidecar));
    }
    for locale in &listing.catalogs {
        if !UI_LOCALES.contains(&locale.as_str()) {
            issues.push(issue(
                &format!("{locale}.json"),
                StateProblem::NotPlatformLocale,
            ));
        } else if locale != "en" {
            check_translation(dir, locale, &listing, english.as_ref(), &mut issues);
        }
    }
    for locale in listing.sidecars.difference(&listing.catalogs) {
        issues.push(issue(
            &format!("{locale}.sources.json"),
            StateProblem::SourcesWithoutCatalog,
        ));
    }
    check_pending(dir, &listing, &mut issues);
    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}

fn issue(file: &str, problem: StateProblem) -> StateIssue {
    StateIssue {
        file: file.to_owned(),
        problem,
    }
}

/// The text of `<dir>/<name>` as a flat map, with every way the file departs
/// from the canonical shape pushed to `issues`; `None` when it cannot be read
/// as a map at all.
fn read_map(
    dir: &Path,
    name: &str,
    issues: &mut Vec<StateIssue>,
) -> Option<BTreeMap<String, String>> {
    let text = match fs::read_to_string(dir.join(name)) {
        Ok(text) => text,
        Err(err) => {
            issues.push(issue(name, StateProblem::Unreadable(err.to_string())));
            return None;
        }
    };
    let Ok(map) = serde_json::from_str::<BTreeMap<String, String>>(&text) else {
        issues.push(issue(name, StateProblem::NotACatalog));
        return None;
    };
    let canonical = serde_json::to_string_pretty(&map)
        .ok()
        .map(|json| format!("{json}\n"));
    if canonical.as_deref() != Some(text.as_str()) {
        issues.push(issue(name, StateProblem::NotCanonical));
    }
    Some(map)
}

/// A catalog read and judged on its own: its keys are the state codes, each
/// phrase plain NFC text.
fn read_catalog(
    dir: &Path,
    locale: &str,
    issues: &mut Vec<StateIssue>,
) -> Option<BTreeMap<String, String>> {
    let name = format!("{locale}.json");
    let map = read_map(dir, &name, issues)?;
    let expected: BTreeSet<String> = STATE_CODES.iter().map(|code| key_of(code)).collect();
    for code in STATE_CODES {
        if !map.contains_key(&key_of(code)) {
            issues.push(issue(&name, StateProblem::MissingKey(code.to_owned())));
        }
    }
    for (key, text) in &map {
        if !expected.contains(key) {
            issues.push(issue(&name, StateProblem::KeyOutsideCodes(key.clone())));
            continue;
        }
        if let Some(problem) = phrase_problem(key, text) {
            issues.push(issue(&name, problem));
        }
    }
    Some(map)
}

fn phrase_problem(key: &str, text: &str) -> Option<StateProblem> {
    if text.is_empty() || text.trim() != text {
        return Some(StateProblem::BlankPhrase(key.to_owned()));
    }
    if let Some(found) = text
        .chars()
        .find(|c| c.is_control() || matches!(c, '{' | '}' | '<' | '>' | '`' | '\\'))
    {
        return Some(StateProblem::NotPlainText {
            key: key.to_owned(),
            found,
        });
    }
    (!text.nfc().eq(text.chars())).then(|| StateProblem::NotNfc(key.to_owned()))
}

fn check_translation(
    dir: &Path,
    locale: &str,
    listing: &Listing,
    english: Option<&BTreeMap<String, String>>,
    issues: &mut Vec<StateIssue>,
) {
    let catalog = read_catalog(dir, locale, issues);
    let name = format!("{locale}.sources.json");
    if !listing.sidecars.contains(locale) {
        issues.push(issue(
            &format!("{locale}.json"),
            StateProblem::MissingSources,
        ));
        return;
    }
    let (Some(catalog), Some(sources)) = (catalog, read_map(dir, &name, issues)) else {
        return;
    };
    for key in sources.keys().filter(|key| !catalog.contains_key(*key)) {
        issues.push(issue(
            &name,
            StateProblem::SourceKeyOutsideCatalog(key.clone()),
        ));
    }
    for key in catalog.keys() {
        let Some(found) = sources.get(key) else {
            issues.push(issue(&name, StateProblem::MissingSourceHash(key.clone())));
            continue;
        };
        let Some(source) = english.and_then(|english| english.get(key)) else {
            continue;
        };
        let expected = source_hash(source);
        if *found != expected {
            issues.push(issue(
                &name,
                StateProblem::StaleSourceHash {
                    key: key.clone(),
                    expected,
                    found: found.clone(),
                },
            ));
        }
    }
}

/// The allowlist's locales: none when the file is absent, and none with the
/// refusal pushed to `issues` when it is malformed.
fn read_pending(dir: &Path, listing: &Listing, issues: &mut Vec<StateIssue>) -> Vec<String> {
    if !listing.pending {
        return Vec::new();
    }
    let parsed = fs::read_to_string(dir.join(PENDING_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    let locales = parsed.as_ref().and_then(|value| {
        let object = value.as_object()?;
        let dated = object.get("since")?.as_str().is_some_and(is_date);
        let locales = object.get("locales")?.as_array()?;
        let names: Option<Vec<String>> = locales
            .iter()
            .map(|locale| locale.as_str().map(str::to_owned))
            .collect();
        (dated && object.len() == 2).then_some(names?)
    });
    locales.unwrap_or_else(|| {
        issues.push(issue(PENDING_FILE, StateProblem::PendingMalformed));
        Vec::new()
    })
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

fn check_pending(dir: &Path, listing: &Listing, issues: &mut Vec<StateIssue>) {
    let pending = read_pending(dir, listing, issues);
    let mut seen = BTreeSet::new();
    for locale in &pending {
        if !seen.insert(locale.as_str()) {
            issues.push(issue(
                PENDING_FILE,
                StateProblem::PendingDuplicate(locale.clone()),
            ));
        } else if !PENDING_BASELINE.contains(&locale.as_str()) {
            issues.push(issue(
                PENDING_FILE,
                StateProblem::PendingNotInBaseline(locale.clone()),
            ));
        } else if listing.catalogs.contains(locale) {
            issues.push(issue(
                PENDING_FILE,
                StateProblem::PendingButPresent(locale.clone()),
            ));
        }
    }
    for locale in UI_LOCALES {
        if !listing.catalogs.contains(locale) && !seen.contains(locale) && locale != "en" {
            issues.push(issue(locale, StateProblem::MissingLocale));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::PLATFORM_LOCALES;
    use crate::test_support::scratch_dir;

    const SHIPPED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/catalogs/states");

    /// A scratch copy of the shipped catalogs, for a test to break one file.
    fn copy_of_shipped(name: &str) -> std::path::PathBuf {
        let dir = scratch_dir("states", name, &[]);
        for entry in fs::read_dir(SHIPPED).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
        }
        dir
    }

    /// Removes a shipped locale's catalog and sidecar from a scratch copy.
    fn drop_catalog(dir: &Path, locale: &str) {
        fs::remove_file(dir.join(format!("{locale}.json"))).unwrap();
        fs::remove_file(dir.join(format!("{locale}.sources.json"))).unwrap();
    }

    fn problems(dir: &Path) -> Vec<StateIssue> {
        check_state_catalogs(dir).expect_err("the directory is refused")
    }

    fn replace_in(dir: &Path, file: &str, from: &str, to: &str) {
        let path = dir.join(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{file} lacks {from}");
        fs::write(path, text.replacen(from, to, 1)).unwrap();
    }

    #[test]
    fn the_shipped_catalogs_pass() {
        check_state_catalogs(Path::new(SHIPPED)).unwrap();
    }

    #[test]
    fn the_state_codes_are_happy_and_the_sixteen_connect_codes() {
        let mut codes: Vec<&str> = STATE_CODES.to_vec();
        codes.sort_unstable();
        let mut expected = vec![
            "happy",
            "canceled",
            "unknown",
            "invalid_argument",
            "deadline_exceeded",
            "not_found",
            "already_exists",
            "permission_denied",
            "resource_exhausted",
            "failed_precondition",
            "aborted",
            "out_of_range",
            "unimplemented",
            "internal",
            "unavailable",
            "data_loss",
            "unauthenticated",
        ];
        expected.sort_unstable();
        assert_eq!(codes, expected);
        assert!(STATE_CODES.iter().all(|code| {
            code.len() <= 64
                && code.starts_with(|c: char| c.is_ascii_lowercase())
                && code
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        }));
    }

    #[test]
    fn the_pending_baseline_is_every_platform_locale_but_en_and_fr() {
        let mut expected: Vec<&str> = PLATFORM_LOCALES
            .iter()
            .copied()
            .filter(|locale| !matches!(*locale, "en" | "fr"))
            .collect();
        let mut baseline = PENDING_BASELINE.to_vec();
        expected.sort_unstable();
        baseline.sort_unstable();
        assert_eq!(baseline, expected);
    }

    #[test]
    fn phrase_answers_the_exact_locale_only() {
        assert_eq!(
            phrase("unauthenticated", "en"),
            Some("The caller is not signed in")
        );
        assert_eq!(
            phrase("unauthenticated", "fr"),
            Some("L'appelant n'est pas connecté")
        );
        assert_eq!(
            phrase("unauthenticated", "de"),
            Some("Der Aufrufer ist nicht angemeldet")
        );
        assert_eq!(phrase("unauthenticated", "de-AT"), None);
        assert_eq!(phrase("unauthenticated", "fr-FR"), None);
        assert_eq!(phrase("unauthenticated", "FR"), None);
        assert_eq!(phrase("unauthenticated", ""), None);
        assert_eq!(phrase("nonsense", "en"), None);
        assert_eq!(phrase("UNAUTHENTICATED", "en"), None);
    }

    #[test]
    fn every_state_has_a_distinct_phrase_in_each_shipped_locale() {
        for locale in UI_LOCALES {
            let all: BTreeSet<&str> = STATE_CODES
                .iter()
                .map(|code| phrase(code, locale).expect("a phrase"))
                .collect();
            assert_eq!(all.len(), STATE_CODES.len(), "{locale}");
        }
    }

    #[test]
    fn source_hash_matches_the_shared_golden_vectors() {
        for (text, hash) in [
            ("", "cbf29ce484222325"),
            ("a", "af63dc4c8601ec8c"),
            ("foobar", "85944171f73967e8"),
            ("\u{e9}", "0ac21707b7181e01"),
            ("e\u{301}", "0ac21707b7181e01"),
            ("\u{1112}\u{1161}\u{11ab}", "5b5d751b8a341171"),
            ("a\r\nb", "e5beb1190415e670"),
            ("a\rb", "e5beb1190415e670"),
            ("a\nb", "e5beb1190415e670"),
            ("\u{65e5}\u{672c}\u{8a9e}", "ee9ee2b5c854ef87"),
            ("\u{1f600}", "feff073875020288"),
        ] {
            assert_eq!(source_hash(text), hash, "{text:?}");
        }
    }

    #[test]
    fn a_missing_english_catalog_is_refused() {
        let dir = copy_of_shipped("no-en");
        fs::remove_file(dir.join("en.json")).unwrap();
        assert!(problems(&dir).contains(&issue("en.json", StateProblem::NoEnglish)));
    }

    #[test]
    fn a_missing_state_is_refused() {
        let dir = copy_of_shipped("missing-key");
        replace_in(
            &dir,
            "en.json",
            "  \"bones.states.aborted.title\": \"The call conflicted with a concurrent change and was aborted\",\n",
            "",
        );
        assert!(problems(&dir).contains(&issue(
            "en.json",
            StateProblem::MissingKey("aborted".to_owned())
        )));
    }

    #[test]
    fn a_key_outside_the_state_codes_is_refused() {
        let dir = copy_of_shipped("extra-key");
        replace_in(
            &dir,
            "en.json",
            "bones.states.aborted.title",
            "bones.states.teapot.title",
        );
        let found = problems(&dir);
        assert!(found.contains(&issue(
            "en.json",
            StateProblem::KeyOutsideCodes("bones.states.teapot.title".to_owned())
        )));
    }

    #[test]
    fn a_description_key_is_refused() {
        let dir = copy_of_shipped("description");
        replace_in(
            &dir,
            "en.json",
            "\"bones.states.aborted.title\"",
            "\"bones.states.aborted.description\"",
        );
        assert!(problems(&dir).iter().any(|found| matches!(
            &found.problem,
            StateProblem::KeyOutsideCodes(key) if key == "bones.states.aborted.description"
        )));
    }

    #[test]
    fn a_placeholder_or_markup_is_refused() {
        for (name, from, to, found) in [
            (
                "brace",
                "The caller is not signed in",
                "The caller {name} is not signed in",
                '{',
            ),
            (
                "tag",
                "The caller is not signed in",
                "The <b>caller</b> is not signed in",
                '<',
            ),
            (
                "tick",
                "The caller is not signed in",
                "The `caller` is not signed in",
                '`',
            ),
            (
                "ctl",
                "The caller is not signed in",
                "The caller\\tis not signed in",
                '\t',
            ),
        ] {
            let dir = copy_of_shipped(name);
            replace_in(&dir, "en.json", from, to);
            assert!(
                problems(&dir).iter().any(|issue| matches!(
                    &issue.problem,
                    StateProblem::NotPlainText { key, found: c }
                        if key == "bones.states.unauthenticated.title" && *c == found
                )),
                "{name}"
            );
        }
    }

    #[test]
    fn a_padded_or_empty_phrase_is_refused() {
        let dir = copy_of_shipped("padded");
        replace_in(
            &dir,
            "en.json",
            "\"The caller is not signed in\"",
            "\" The caller is not signed in\"",
        );
        assert!(problems(&dir).contains(&issue(
            "en.json",
            StateProblem::BlankPhrase("bones.states.unauthenticated.title".to_owned())
        )));
        let dir = copy_of_shipped("empty");
        replace_in(&dir, "en.json", "\"The caller is not signed in\"", "\"\"");
        assert!(problems(&dir).contains(&issue(
            "en.json",
            StateProblem::BlankPhrase("bones.states.unauthenticated.title".to_owned())
        )));
    }

    #[test]
    fn a_decomposed_phrase_is_refused() {
        let dir = copy_of_shipped("nfd");
        replace_in(&dir, "fr.json", "créer", "cre\u{301}er");
        let found = problems(&dir);
        assert!(found.contains(&issue(
            "fr.json",
            StateProblem::NotNfc("bones.states.already_exists.title".to_owned())
        )));
    }

    #[test]
    fn a_stale_source_hash_is_refused() {
        let dir = copy_of_shipped("stale");
        replace_in(
            &dir,
            "en.json",
            "The caller is not signed in",
            "The caller has not signed in",
        );
        let found = problems(&dir);
        let stale = found
            .iter()
            .find_map(|found| match &found.problem {
                StateProblem::StaleSourceHash {
                    key,
                    expected,
                    found: old,
                } if key == "bones.states.unauthenticated.title" => {
                    Some((expected.clone(), old.clone()))
                }
                _ => None,
            })
            .expect("a stale source hash");
        assert_eq!(stale.0, source_hash("The caller has not signed in"));
        assert_eq!(stale.1, source_hash("The caller is not signed in"));
    }

    #[test]
    fn a_translation_without_a_sidecar_is_refused() {
        let dir = copy_of_shipped("no-sidecar");
        fs::remove_file(dir.join("fr.sources.json")).unwrap();
        assert!(problems(&dir).contains(&issue("fr.json", StateProblem::MissingSources)));
    }

    #[test]
    fn a_missing_source_hash_and_a_foreign_source_key_are_refused() {
        let dir = copy_of_shipped("sidecar-keys");
        let text = fs::read_to_string(dir.join("fr.sources.json")).unwrap();
        let kept: Vec<&str> = text
            .lines()
            .filter(|line| !line.contains("bones.states.aborted.title"))
            .collect();
        let joined = kept.join("\n").replace(
            "\"bones.states.canceled.title\"",
            "\"bones.states.teapot.title\": \"0000000000000000\",\n  \"bones.states.canceled.title\"",
        );
        fs::write(dir.join("fr.sources.json"), format!("{joined}\n")).unwrap();
        let found = problems(&dir);
        assert!(found.contains(&issue(
            "fr.sources.json",
            StateProblem::MissingSourceHash("bones.states.aborted.title".to_owned())
        )));
        assert!(found.contains(&issue(
            "fr.sources.json",
            StateProblem::SourceKeyOutsideCatalog("bones.states.teapot.title".to_owned())
        )));
    }

    #[test]
    fn a_sidecar_without_a_catalog_and_an_english_sidecar_are_refused() {
        let dir = copy_of_shipped("orphan-sidecar");
        drop_catalog(&dir, "de");
        fs::copy(dir.join("fr.sources.json"), dir.join("de.sources.json")).unwrap();
        fs::copy(dir.join("fr.sources.json"), dir.join("en.sources.json")).unwrap();
        let found = problems(&dir);
        assert!(found.contains(&issue(
            "de.sources.json",
            StateProblem::SourcesWithoutCatalog
        )));
        assert!(found.contains(&issue("en.sources.json", StateProblem::EnglishSidecar)));
    }

    #[test]
    fn a_locale_file_that_is_not_a_platform_code_is_refused() {
        let dir = copy_of_shipped("klingon");
        fs::copy(dir.join("fr.json"), dir.join("tlh.json")).unwrap();
        fs::copy(dir.join("fr.sources.json"), dir.join("tlh.sources.json")).unwrap();
        assert!(problems(&dir).contains(&issue("tlh.json", StateProblem::NotPlatformLocale)));
    }

    #[test]
    fn a_stray_json_file_is_refused() {
        let dir = copy_of_shipped("stray");
        fs::write(dir.join("notes.draft.json"), "{}").unwrap();
        assert!(problems(&dir).contains(&issue("notes.draft.json", StateProblem::UnexpectedFile)));
    }

    #[test]
    fn a_catalog_that_is_not_canonical_is_refused() {
        let dir = copy_of_shipped("canonical");
        let text = fs::read_to_string(dir.join("en.json")).unwrap();
        fs::write(dir.join("en.json"), text.trim_end()).unwrap();
        assert!(problems(&dir).contains(&issue("en.json", StateProblem::NotCanonical)));
        let crlf = text.replace('\n', "\r\n");
        fs::write(dir.join("en.json"), crlf).unwrap();
        assert!(problems(&dir).contains(&issue("en.json", StateProblem::NotCanonical)));
    }

    #[test]
    fn keys_out_of_code_point_order_are_refused() {
        let dir = copy_of_shipped("order");
        let text = fs::read_to_string(dir.join("en.json")).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        lines.swap(1, 2);
        fs::write(dir.join("en.json"), format!("{}\n", lines.join("\n"))).unwrap();
        assert!(problems(&dir).contains(&issue("en.json", StateProblem::NotCanonical)));
    }

    #[test]
    fn a_file_that_is_not_a_map_of_strings_is_refused() {
        let dir = copy_of_shipped("not-a-map");
        fs::write(dir.join("en.json"), "[1]\n").unwrap();
        assert!(problems(&dir).contains(&issue("en.json", StateProblem::NotACatalog)));
    }

    #[test]
    fn a_missing_directory_is_refused() {
        let found = problems(Path::new("/nonexistent/api-bones-i18n/states"));
        assert!(matches!(found[0].problem, StateProblem::Unreadable(_)));
    }

    #[test]
    fn a_locale_neither_shipped_nor_pending_is_refused() {
        let dir = copy_of_shipped("unlisted");
        drop_catalog(&dir, "de");
        assert!(problems(&dir).contains(&issue("de", StateProblem::MissingLocale)));
    }

    #[test]
    fn without_the_allowlist_every_unshipped_locale_is_missing() {
        let dir = copy_of_shipped("no-allowlist");
        for locale in PENDING_BASELINE {
            drop_catalog(&dir, locale);
        }
        let missing = problems(&dir)
            .into_iter()
            .filter(|found| found.problem == StateProblem::MissingLocale)
            .count();
        assert_eq!(missing, PENDING_BASELINE.len());
    }

    #[test]
    fn the_allowlist_may_not_grow() {
        let dir = copy_of_shipped("grow");
        drop_catalog(&dir, "de");
        fs::write(
            dir.join(PENDING_FILE),
            "{\"since\": \"2026-11-30\", \"locales\": [\"de\", \"fr\", \"tlh\"]}",
        )
        .unwrap();
        let found = problems(&dir);
        assert!(found.contains(&issue(
            PENDING_FILE,
            StateProblem::PendingNotInBaseline("fr".to_owned())
        )));
        assert!(found.contains(&issue(
            PENDING_FILE,
            StateProblem::PendingNotInBaseline("tlh".to_owned())
        )));
    }

    #[test]
    fn a_shipped_locale_must_leave_the_allowlist() {
        let dir = copy_of_shipped("shipped-and-pending");
        fs::write(
            dir.join(PENDING_FILE),
            "{\"since\": \"2026-11-30\", \"locales\": [\"de\"]}",
        )
        .unwrap();
        assert!(problems(&dir).contains(&issue(
            PENDING_FILE,
            StateProblem::PendingButPresent("de".to_owned())
        )));
    }

    #[test]
    fn a_shipped_locale_that_left_the_allowlist_passes() {
        let dir = copy_of_shipped("shipped");
        assert!(!dir.join(PENDING_FILE).exists());
        check_state_catalogs(&dir).unwrap();
    }

    #[test]
    fn a_duplicate_or_undated_or_malformed_allowlist_is_refused() {
        let dir = copy_of_shipped("dup");
        drop_catalog(&dir, "de");
        fs::write(
            dir.join(PENDING_FILE),
            "{\"since\": \"2026-11-30\", \"locales\": [\"de\", \"de\"]}",
        )
        .unwrap();
        assert!(problems(&dir).contains(&issue(
            PENDING_FILE,
            StateProblem::PendingDuplicate("de".to_owned())
        )));
        for body in [
            "{\"locales\": []}",
            "{\"since\": \"soon\", \"locales\": []}",
            "{\"since\": \"2026-11-30\", \"locales\": [1]}",
            "{\"since\": \"2026-11-30\", \"locales\": [], \"note\": \"x\"}",
            "not json",
        ] {
            let dir = copy_of_shipped("malformed");
            fs::write(dir.join(PENDING_FILE), body).unwrap();
            assert!(
                problems(&dir).contains(&issue(PENDING_FILE, StateProblem::PendingMalformed)),
                "{body}"
            );
        }
    }

    #[test]
    fn every_problem_reads_as_a_sentence() {
        let all = [
            StateProblem::Unreadable("denied".to_owned()),
            StateProblem::UnexpectedFile,
            StateProblem::NotPlatformLocale,
            StateProblem::NoEnglish,
            StateProblem::EnglishSidecar,
            StateProblem::NotACatalog,
            StateProblem::NotCanonical,
            StateProblem::MissingKey("aborted".to_owned()),
            StateProblem::KeyOutsideCodes("k".to_owned()),
            StateProblem::BlankPhrase("k".to_owned()),
            StateProblem::NotPlainText {
                key: "k".to_owned(),
                found: '{',
            },
            StateProblem::NotNfc("k".to_owned()),
            StateProblem::MissingSources,
            StateProblem::SourcesWithoutCatalog,
            StateProblem::MissingSourceHash("k".to_owned()),
            StateProblem::SourceKeyOutsideCatalog("k".to_owned()),
            StateProblem::StaleSourceHash {
                key: "k".to_owned(),
                expected: "a".to_owned(),
                found: "b".to_owned(),
            },
            StateProblem::MissingLocale,
            StateProblem::PendingMalformed,
            StateProblem::PendingNotInBaseline("tlh".to_owned()),
            StateProblem::PendingDuplicate("de".to_owned()),
            StateProblem::PendingButPresent("de".to_owned()),
        ];
        let rendered: BTreeSet<String> = all.iter().map(ToString::to_string).collect();
        assert_eq!(rendered.len(), all.len());
        assert!(rendered.iter().all(|text| text.len() > 10));
    }

    #[test]
    fn issues_name_the_file_and_the_problem() {
        let found = issue("en.json", StateProblem::MissingKey("aborted".to_owned()));
        assert_eq!(
            found.to_string(),
            "en.json: no phrase for the state `aborted`"
        );
    }
}

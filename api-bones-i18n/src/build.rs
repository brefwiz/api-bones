// SPDX-License-Identifier: MIT
//! Build-script side of the error catalogs: embeds every
//! `<dir>/<locale>.json` so a locale added to the directory needs no code
//! change.
//!
//! The emitters of this module are re-exported from `crate::build`.

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

/// Scan `<CARGO_MANIFEST_DIR>/<dir>/*.json` the way [`crate::build::emit_error_catalogs`]
/// does and write the sorted `(locale, include_str!(absolute path))` table of the
/// state catalogs to `OUT_DIR/state_catalogs.rs`: `api_bones_i18n::states` reads
/// it. Files whose stem holds a `.` (the `<locale>.sources.json` sidecars and
/// the `pending.locales.json` allowlist) are not catalogs.
///
/// # Panics
///
/// When the directory cannot be read, `OUT_DIR` cannot be written or
/// `en.json` is missing: a build script has no other way to fail the build.
pub fn emit_state_catalogs(dir: &str) {
    emit(dir, "state catalogs", "state_catalogs.rs");
}

pub(crate) fn emit(dir: &str, what: &str, out_file: &str) {
    println!("cargo:rerun-if-changed={dir}");
    println!("cargo:rerun-if-env-changed=BREFWIZ_CODEGEN_INPUTS_SHA");
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    let root = Path::new(&manifest).join(dir);
    let locales = locales_with_english(&root, what);
    write_out(out_file, &table(&root, &locales));
}

/// Write `contents` to `OUT_DIR/<file>`.
pub(crate) fn write_out(file: &str, contents: &str) {
    let out = env::var("OUT_DIR").expect("OUT_DIR is set by cargo");
    fs::write(Path::new(&out).join(file), contents).expect("OUT_DIR is writable");
}

/// The locales of `root`, which must hold `en.json`.
pub(crate) fn locales_with_english(root: &Path, what: &str) -> Vec<String> {
    let locales = scan(root)
        .unwrap_or_else(|err| panic!("cannot read the {what} in {}: {err}", root.display()));
    assert!(
        locales.iter().any(|locale| locale == "en"),
        "the {what} in {} have no en.json",
        root.display()
    );
    locales
}

pub(crate) fn scan(root: &Path) -> std::io::Result<Vec<String>> {
    let mut locales = Vec::new();
    for entry in fs::read_dir(root)? {
        let Ok(name) = entry?.file_name().into_string() else {
            continue;
        };
        let stem = name
            .strip_suffix(".json")
            .filter(|stem| !stem.is_empty() && !stem.contains('.'));
        if let Some(locale) = stem {
            locales.push(locale.to_owned());
        }
    }
    locales.sort();
    Ok(locales)
}

/// Append the length-framed `field` to a table `crate::frames` decodes.
pub(crate) fn push_frame(table: &mut String, field: &str) {
    write!(table, "{}:{field}", field.len()).expect("writing to a String cannot fail");
}

/// The framed `(locale, json)` table of the catalogs of `locales`.
pub(crate) fn catalog_table(root: &Path, locales: &[String]) -> String {
    let mut table = format!("{};", locales.len());
    for locale in locales {
        let path = root.join(format!("{locale}.json"));
        let json = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
        push_frame(&mut table, locale);
        push_frame(&mut table, &json);
    }
    table
}

pub(crate) fn table(root: &Path, locales: &[String]) -> String {
    let mut table = String::from("&[\n");
    for locale in locales {
        let path = root.join(format!("{locale}.json"));
        writeln!(
            table,
            "    ({locale:?}, include_str!({:?})),",
            path.display().to_string()
        )
        .expect("writing to a String cannot fail");
    }
    table.push_str("]\n");
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str, files: &[&str]) -> std::path::PathBuf {
        let dir = env::temp_dir().join(format!("api-bones-i18n-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for file in files {
            fs::write(dir.join(file), "{}").unwrap();
        }
        dir
    }

    #[test]
    fn scan_lists_catalogs_sorted_and_skips_sidecars() {
        let dir = scratch(
            "scan",
            &["fr.json", "en.json", "fr.sources.json", "notes.txt"],
        );
        assert_eq!(scan(&dir).unwrap(), ["en", "fr"]);
    }

    #[test]
    fn scan_of_a_missing_directory_is_an_error() {
        assert!(scan(Path::new("/nonexistent/api-bones-i18n")).is_err());
    }

    #[test]
    fn a_catalog_directory_with_english_lists_its_locales() {
        let dir = scratch("with-en", &["en.json", "fr.json", "fr.sources.json"]);
        assert_eq!(locales_with_english(&dir, "state catalogs"), ["en", "fr"]);
    }

    #[test]
    #[should_panic(expected = "the state catalogs in")]
    fn a_catalog_directory_without_english_fails_the_build() {
        let dir = scratch("no-en", &["fr.json", "fr.sources.json"]);
        locales_with_english(&dir, "state catalogs");
    }

    #[test]
    #[should_panic(expected = "cannot read the state catalogs in")]
    fn a_missing_catalog_directory_fails_the_build() {
        locales_with_english(Path::new("/nonexistent/api-bones-i18n"), "state catalogs");
    }

    #[test]
    fn scan_skips_the_pending_allowlist() {
        let dir = scratch("pending", &["en.json", "pending.locales.json"]);
        assert_eq!(scan(&dir).unwrap(), ["en"]);
    }

    #[test]
    fn table_embeds_each_locale_by_absolute_path() {
        let rendered = table(Path::new("/c"), &["en".to_owned(), "fr".to_owned()]);
        assert_eq!(
            rendered,
            "&[\n    (\"en\", include_str!(\"/c/en.json\")),\n    (\"fr\", include_str!(\"/c/fr.json\")),\n]\n"
        );
    }
}

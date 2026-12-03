// SPDX-License-Identifier: MIT
//! Library-side emitters of the error catalog tables: the entry points an
//! emitter calls from its `build.rs`, then
//! `api_bones_i18n::error_catalogs!("<emitter>")` once in its library.

use std::env;
use std::fmt::Write as _;
use std::path::Path;

use super::shared::{emit, locales_with_english, write_out};

/// Scan `<CARGO_MANIFEST_DIR>/<dir>/*.json` and write the sorted table of
/// `(locale, include_str!(absolute path))` to `OUT_DIR/error_catalogs.rs`. Files whose stem
/// holds a `.` (the `<locale>.sources.json` sidecars) are not catalogs.
///
/// Prints `cargo:rerun-if-changed=<dir>` and the content-hash rerun key
/// `BREFWIZ_CODEGEN_INPUTS_SHA`.
///
/// # Panics
///
/// When the directory cannot be read, `OUT_DIR` cannot be written or
/// `en.json` is missing: a build script has no other way to fail the build.
pub fn emit_error_catalogs(dir: &str) {
    emit(dir, "error catalogs", "error_catalogs.rs");
}

/// Scan `<CARGO_MANIFEST_DIR>/<dir>/*.json` the way [`emit_error_catalogs`]
/// does and write the `(emitter, locale, include_str!(absolute path))` table of
/// one Layer 2 crate to `OUT_DIR/error_catalog_table.rs`, the expression the
/// crate's `ERROR_CATALOGS` constant includes and `l2!` registers.
///
/// When `CARGO_CFG_TARGET_ARCH` is `wasm32` the table holds the `en` row only:
/// the other locales reach wasm as the generated lazy chunks.
///
/// # Panics
///
/// When the directory cannot be read, `OUT_DIR` cannot be written or
/// `en.json` is missing: a build script has no other way to fail the build.
pub fn emit_error_catalog_table(dir: &str, emitter: &str) {
    println!("cargo:rerun-if-changed={dir}");
    println!("cargo:rerun-if-env-changed=BREFWIZ_CODEGEN_INPUTS_SHA");
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    let wasm = env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "wasm32");
    let root = Path::new(&manifest).join(dir);
    let locales = locales_with_english(&root, "error catalogs");
    write_out(
        "error_catalog_table.rs",
        &emitter_table(&root, emitter, &locales, wasm),
    );
}

/// The `(emitter, locale, include_str!)` rows of `locales`; `en` alone when
/// `english_only`.
fn emitter_table(root: &Path, emitter: &str, locales: &[String], english_only: bool) -> String {
    let mut table = String::from("&[\n");
    for locale in locales.iter().filter(|l| !english_only || *l == "en") {
        let path = root.join(format!("{locale}.json"));
        writeln!(
            table,
            "    ({emitter:?}, {locale:?}, include_str!({:?})),",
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

    #[test]
    fn emitter_table_lists_every_locale_under_the_emitter() {
        let locales = ["en".to_owned(), "fr".to_owned()];
        let rendered = emitter_table(Path::new("/c"), "svc", &locales, false);
        assert_eq!(
            rendered,
            "&[\n    (\"svc\", \"en\", include_str!(\"/c/en.json\")),\n    (\"svc\", \"fr\", include_str!(\"/c/fr.json\")),\n]\n"
        );
    }

    #[test]
    fn the_wasm32_table_holds_english_only() {
        let locales = ["en".to_owned(), "fr".to_owned(), "de".to_owned()];
        let rendered = emitter_table(Path::new("/c"), "svc", &locales, true);
        assert_eq!(
            rendered,
            "&[\n    (\"svc\", \"en\", include_str!(\"/c/en.json\")),\n]\n"
        );
    }
}

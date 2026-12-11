// SPDX-License-Identifier: MIT
//! Embeds this crate's own platform catalogs the way an emitter embeds its
//! own: through the same scanner.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use sha2::{Digest, Sha256};

#[path = "src/build.rs"]
mod scan;

#[path = "src/parse.rs"]
mod parse;

fn main() {
    println!("cargo:rerun-if-changed=src/parse.rs");
    check_patterns("catalogs/errors");
    check_patterns("catalogs/states");
    emit_platform_error_catalogs("catalogs/errors");
    scan::emit_state_catalogs("catalogs/states");
}

/// Fail the build when a string of any `<dir>/<locale>.json` is outside the
/// `MessageFormat` subset that both the Rust and the TypeScript renderer read.
fn check_patterns(dir: &str) {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    let root = Path::new(&manifest).join(dir);
    let mut failures = Vec::new();
    for locale in scan::locales_with_english(&root, "catalogs") {
        let path = root.join(format!("{locale}.json"));
        let json = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
        let entries: std::collections::BTreeMap<String, String> = serde_json::from_str(&json)
            .unwrap_or_else(|err| panic!("{} is not a catalog: {err}", path.display()));
        failures.extend(entries.iter().filter_map(|(key, pattern)| {
            let refused = parse::parse(pattern).err()?;
            Some(format!("{locale}: {key}: {refused}"))
        }));
    }
    assert!(
        failures.is_empty(),
        "the catalogs in {} hold patterns outside the subset:\n{}",
        root.display(),
        failures.join("\n")
    );
}

/// Write `OUT_DIR/error_catalogs.rs` and `OUT_DIR/error_catalogs.frames`, the
/// tables of the platform's own error catalogs, plus `OUT_DIR/error_catalog_digests.rs`, the `(locale, SHA-256 hex)`
/// of every non-`en` file.
///
/// When `CARGO_CFG_TARGET_ARCH` is `wasm32` the table holds the `en` row only
/// and the other locales enter through the digest-checked
/// `load_bones_catalog`, so a page that renders English carries no other
/// language.
fn emit_platform_error_catalogs(dir: &str) {
    println!("cargo:rerun-if-changed={dir}");
    println!("cargo:rerun-if-env-changed=BREFWIZ_CODEGEN_INPUTS_SHA");
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    let wasm = std::env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "wasm32");
    let root = Path::new(&manifest).join(dir);
    let locales = scan::locales_with_english(&root, "error catalogs");
    let embedded: Vec<String> = locales
        .iter()
        .filter(|locale| !wasm || *locale == "en")
        .cloned()
        .collect();
    scan::write_out("error_catalogs.rs", &scan::table(&root, &embedded));
    scan::write_out(
        "error_catalogs.frames",
        &scan::catalog_table(&root, &embedded),
    );
    scan::write_out("error_catalog_digests.rs", &digest_table(&root, &locales));
}

/// The `(locale, SHA-256 hex of the file)` rows of every non-`en` locale.
fn digest_table(root: &Path, locales: &[String]) -> String {
    let mut rows = String::from("&[\n");
    for locale in locales.iter().filter(|locale| *locale != "en") {
        let path = root.join(format!("{locale}.json"));
        let bytes =
            fs::read(&path).unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
        let hex = Sha256::digest(&bytes)
            .iter()
            .fold(String::new(), |mut hex, byte| {
                write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
                hex
            });
        writeln!(rows, "    ({locale:?}, {hex:?}),").expect("writing to a String cannot fail");
    }
    rows.push_str("]\n");
    rows
}

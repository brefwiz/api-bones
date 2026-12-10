// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `wrapper size`: what an SDK package ships, as the `api-bones.sdk-size/v1`
//! document: the raw, gzip and brotli bytes of the wasm module, of its
//! wasm-bindgen glue and of the generated TypeScript.
//!
//! A package commits that document as [`RECORD`]. `wrapper build-ts` holds the
//! brotli size of the module and of the glue to it, within 1% either way: a
//! larger one is growth, a smaller one leaves the record stale. The generated
//! TypeScript is reported and not gated.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, ensure};
use serde_json::{Value, json};

/// The schema id of the document.
pub const SCHEMA: &str = "api-bones.sdk-size/v1";

/// The file of a package that records its sizes.
pub const RECORD: &str = "sdk-size.json";

/// The artefacts the record holds a build to.
const GATED: [&str; 2] = ["wasm", "glue"];

/// The brotli quality the report measures at: the highest, as a static host
/// would serve it.
const BROTLI_QUALITY: i32 = 11;

/// One artefact as shipped: its raw size and its size under each encoding a
/// host serves it in.
fn sizes(bytes: &[u8]) -> anyhow::Result<Value> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gzip.write_all(bytes).context("gzip failed")?;
    let gzip = gzip.finish().context("gzip failed")?;
    let mut brotli = Vec::new();
    let params = brotli::enc::BrotliEncoderParams {
        quality: BROTLI_QUALITY,
        ..brotli::enc::BrotliEncoderParams::default()
    };
    brotli::BrotliCompress(&mut &bytes[..], &mut brotli, &params).context("brotli failed")?;
    Ok(json!({
        "raw": bytes.len(),
        "gzip": gzip.len(),
        "brotli": brotli.len(),
    }))
}

fn read(path: &Path) -> anyhow::Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))
}

/// Every `.ts` file under `dir`, in path order.
fn typescript_files(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(next) = pending.pop() {
        let entries =
            std::fs::read_dir(&next).with_context(|| format!("cannot read {}", next.display()))?;
        for entry in entries {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "ts") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The document for the module at `wasm`, its `glue` and the TypeScript under
/// `typescript`, written as two-space JSON with a final newline.
///
/// # Errors
///
/// A file cannot be read, a directory holds no TypeScript, or an encoder
/// fails.
pub fn document(
    wasm: &Path,
    glue: &Path,
    typescript: &Path,
    crate_name: &str,
) -> anyhow::Result<String> {
    document_of(&read(wasm)?, &read(glue)?, typescript, crate_name)
}

/// As [`document`], over the bytes of the module and of the glue.
///
/// # Errors
///
/// As [`document`].
pub fn document_of(
    wasm: &[u8],
    glue: &[u8],
    typescript: &Path,
    crate_name: &str,
) -> anyhow::Result<String> {
    let files = typescript_files(typescript)?;
    ensure!(
        !files.is_empty(),
        "{} holds no generated TypeScript",
        typescript.display()
    );
    let mut generated = Vec::new();
    for file in &files {
        generated.extend(read(file)?);
    }
    let mut text = serde_json::to_string_pretty(&json!({
        "schema": SCHEMA,
        "crate": crate_name,
        "wasm": sizes(wasm)?,
        "glue": sizes(glue)?,
        "typescript": sizes(&generated)?,
    }))?;
    text.push('\n');
    Ok(text)
}

/// Writes `document` as the record of the package at `package`.
///
/// # Errors
///
/// The file cannot be written.
pub fn record(package: &Path, document: &str) -> anyhow::Result<()> {
    let path = package.join(RECORD);
    std::fs::write(&path, document).with_context(|| format!("cannot write {}", path.display()))
}

/// Holds the document `built` from a package to the record of the package at
/// `package`. Every refusal ends in the file to commit.
///
/// # Errors
///
/// The record is missing or is no [`SCHEMA`] document, or a gated artefact is
/// more than 1% larger or smaller under brotli than it records.
pub fn check(package: &Path, built: &str) -> anyhow::Result<()> {
    let path = package.join(RECORD);
    let shown = path.display();
    let commit = format!("commit this as {shown}:\n{built}");
    let text = std::fs::read_to_string(&path)
        .map_err(|error| anyhow!("cannot read {shown}: {error}; {commit}"))?;
    let recorded: Value = serde_json::from_str(&text)
        .map_err(|error| anyhow!("{shown} is not JSON: {error}; {commit}"))?;
    ensure!(
        recorded["schema"] == SCHEMA,
        "{shown} is not an `{SCHEMA}` document; {commit}"
    );
    let built: Value = serde_json::from_str(built).context("the built document")?;
    let mut off = Vec::new();
    for artefact in GATED {
        let was = recorded[artefact]["brotli"]
            .as_u64()
            .ok_or_else(|| anyhow!("{shown} records no brotli size of the {artefact}; {commit}"))?;
        let now = built[artefact]["brotli"]
            .as_u64()
            .context("the built document states no brotli size")?;
        if now.saturating_mul(100) > was.saturating_mul(101) {
            off.push(format!(
                "the {artefact} grew from {was} to {now} brotli bytes, more than 1% over {shown}"
            ));
        } else if now.saturating_mul(100) < was.saturating_mul(99) {
            off.push(format!(
                "the {artefact} shrank from {was} to {now} brotli bytes, so {shown} is stale"
            ));
        }
    }
    ensure!(off.is_empty(), "{}; {commit}", off.join("; "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sdk-size-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/nested")).expect("a directory");
        dir
    }

    #[test]
    fn sizes_state_the_raw_gzip_and_brotli_bytes() {
        let value = sizes(&[7u8; 64]).expect("sizes");
        assert_eq!(value["raw"], 64);
        assert!(value["gzip"].as_u64().is_some_and(|n| n > 0 && n < 64));
        assert!(value["brotli"].as_u64().is_some_and(|n| n > 0 && n < 64));
    }

    #[test]
    fn the_document_states_the_schema_crate_and_every_artefact() {
        let dir = scratch("document");
        std::fs::write(dir.join("m.wasm"), [0u8; 7]).expect("a module");
        std::fs::write(dir.join("g.js"), "export {};\n").expect("a glue");
        std::fs::write(dir.join("src/a.ts"), "export const a = 1;\n").expect("a source");
        std::fs::write(dir.join("src/nested/b.ts"), "export const b = 2;\n").expect("a source");
        std::fs::write(dir.join("src/ignored.json"), "{}").expect("not typescript");
        let text = document(
            &dir.join("m.wasm"),
            &dir.join("g.js"),
            &dir.join("src"),
            "numbers",
        )
        .expect("a document");
        let value: Value = serde_json::from_str(&text).expect("json");
        assert!(text.ends_with("}\n"));
        assert_eq!(value["schema"], SCHEMA);
        assert_eq!(value["crate"], "numbers");
        assert_eq!(value["wasm"]["raw"], 7);
        assert_eq!(value["glue"]["raw"], 11);
        assert_eq!(value["typescript"]["raw"], 40);
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_missing_artefact_is_refused() {
        let dir = scratch("missing");
        std::fs::write(dir.join("src/a.ts"), "x").expect("a source");
        let missing = |wasm: &str, glue: &str, ts: &str| {
            document(&dir.join(wasm), &dir.join(glue), &dir.join(ts), "n")
        };
        std::fs::write(dir.join("g.js"), "x").expect("a glue");
        assert!(missing("absent.wasm", "g.js", "src").is_err());
        std::fs::write(dir.join("m.wasm"), "x").expect("a module");
        assert!(missing("m.wasm", "absent.js", "src").is_err());
        assert!(missing("m.wasm", "g.js", "absent").is_err());
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    /// A document whose gated artefacts take `wasm` and `glue` brotli bytes.
    fn stating(wasm: u64, glue: u64) -> String {
        json!({"schema": SCHEMA, "wasm": {"brotli": wasm}, "glue": {"brotli": glue}}).to_string()
    }

    #[test]
    fn a_build_within_one_percent_of_its_record_passes() {
        let dir = scratch("within");
        record(&dir, &stating(1000, 200)).expect("recorded");
        for (wasm, glue) in [(1000, 200), (1010, 202), (990, 198)] {
            check(&dir, &stating(wasm, glue)).expect("within");
        }
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn growth_and_a_stale_record_are_refused_with_the_file_to_commit() {
        let dir = scratch("off");
        record(&dir, &stating(1000, 200)).expect("recorded");
        for (wasm, glue, said) in [
            (1011, 200, "the wasm grew from 1000 to 1011"),
            (989, 200, "the wasm shrank from 1000 to 989"),
            (1000, 203, "the glue grew from 200 to 203"),
            (1000, 197, "the glue shrank from 200 to 197"),
        ] {
            let measured = stating(wasm, glue);
            let refused = check(&dir, &measured).expect_err("off").to_string();
            assert!(refused.contains(said), "{refused}");
            assert!(refused.ends_with(&measured), "{refused}");
        }
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_missing_or_unreadable_record_is_refused_with_the_file_to_commit() {
        let dir = scratch("unrecorded");
        let measured = stating(1000, 200);
        let refused = |said: &str| {
            let refused = check(&dir, &measured).expect_err(said).to_string();
            assert!(refused.contains(said), "{refused}");
            assert!(refused.contains(RECORD), "{refused}");
            assert!(refused.ends_with(&measured), "{refused}");
        };
        refused("cannot read");
        for (text, said) in [
            ("{", "is not JSON"),
            (
                "{\"schema\": \"other\"}",
                "is not an `api-bones.sdk-size/v1` document",
            ),
            (
                "{\"schema\": \"api-bones.sdk-size/v1\"}",
                "records no brotli size of the wasm",
            ),
        ] {
            record(&dir, text).expect("recorded");
            refused(said);
        }
        assert!(record(&dir.join("absent"), &measured).is_err());
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_directory_without_typescript_is_refused() {
        let dir = scratch("empty");
        std::fs::write(dir.join("m.wasm"), "x").expect("a module");
        std::fs::write(dir.join("g.js"), "x").expect("a glue");
        let error = document(
            &dir.join("m.wasm"),
            &dir.join("g.js"),
            &dir.join("src"),
            "n",
        )
        .expect_err("no typescript");
        assert!(
            error.to_string().contains("no generated TypeScript"),
            "{error}"
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }
}

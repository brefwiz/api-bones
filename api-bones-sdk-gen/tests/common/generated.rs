// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Running the `wrapper` command and reading what it generated. A test that
//! includes this file also declares `mod common`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::repo;

/// The generated file `path` under `out`.
pub fn read(out: &Path, path: &str) -> String {
    fs::read_to_string(out.join(path)).expect("a generated file")
}

/// Compares the generated `found` with the committed golden `fixture` (a path
/// under `tests/fixtures`, whose text is `golden`), or rewrites that file under
/// `SDK_GEN_UPDATE_FIXTURES`.
pub fn assert_golden(found: &str, fixture: &str, golden: &str) {
    if std::env::var_os("SDK_GEN_UPDATE_FIXTURES").is_some() {
        let manifest = std::env::var("CARGO_MANIFEST_DIR")
            .unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_owned());
        let target: PathBuf = Path::new(&manifest).join("tests/fixtures").join(fixture);
        fs::create_dir_all(target.parent().expect("a parent")).expect("a directory");
        fs::write(target, found).expect("written");
        return;
    }
    assert_eq!(
        found, golden,
        "{fixture} differs; record it with SDK_GEN_UPDATE_FIXTURES=1"
    );
}

/// `api-bones-sdk-gen wrapper <language> --crate <the test service crate>
/// --spec <spec> --descriptor <descriptor> --out <out>`.
pub fn wrapper(language: &str, spec: &Path, descriptor: &Path, out: &Path) -> Command {
    wrapper_of(&repo().join("tests/l2"), language, spec, descriptor, out)
}

/// As [`wrapper`], for the Layer 2 crate at `crate_dir`.
pub fn wrapper_of(
    crate_dir: &Path,
    language: &str,
    spec: &Path,
    descriptor: &Path,
    out: &Path,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-gen"));
    command
        .args(["wrapper", language, "--crate"])
        .arg(crate_dir)
        .arg("--spec")
        .arg(spec)
        .arg("--descriptor")
        .arg(descriptor)
        .arg("--out")
        .arg(out);
    command
}

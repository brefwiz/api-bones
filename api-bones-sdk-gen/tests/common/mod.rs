// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Helpers the generator's integration tests share: the repository root and
//! the descriptor set of the test service's contract.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub mod descriptors;

/// The repository root.
pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The generated file `path` under `out`.
pub fn read(out: &Path, path: &str) -> String {
    fs::read_to_string(out.join(path)).expect("a generated file")
}

/// `api-bones-sdk-gen wrapper <language> --crate <the test service crate>
/// --spec <spec> --descriptor <descriptor> --out <out>`.
pub fn wrapper(language: &str, spec: &Path, descriptor: &Path, out: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-gen"));
    command
        .args(["wrapper", language, "--crate"])
        .arg(repo().join("tests/l2"))
        .arg("--spec")
        .arg(spec)
        .arg("--descriptor")
        .arg(descriptor)
        .arg("--out")
        .arg(out);
    command
}

/// The descriptor set of the test service's contract protos, with the shipped
/// `bones` protos they import, written once to a file.
pub fn descriptor() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "api-bones-sdk-gen-wrapper-{}-protos",
            std::process::id()
        ));
        descriptors::compile(&repo().join("tests/l2/proto"), &root)
    })
}

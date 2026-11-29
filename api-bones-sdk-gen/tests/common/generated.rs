// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Running the `wrapper` command and reading what it generated. A test that
//! includes this file also declares `mod common`.

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::common::repo;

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

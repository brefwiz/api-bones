// SPDX-License-Identifier: MIT
//! Descriptor-set helpers shared by the generators' unit and integration tests
//! and the internal BDD lane: compilation over explicit paths, and the test
//! service's contract located from the repository root. Nothing here reads a
//! caller's manifest directory or binaries.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The repository root.
#[must_use]
pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The descriptor set of the test service's contract protos, with the shipped
/// `bones` protos they import, written once per process to a file.
///
/// # Panics
///
/// Panics when the contract protos or the shipped protos cannot be compiled or
/// written.
#[must_use]
pub fn descriptor() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "{}-{}-protos",
            env!("CARGO_PKG_NAME"),
            std::process::id()
        ));
        compile(&repo().join("tests/l2/proto"), &root)
    })
}

/// The descriptor set of the contract protos under `contract`, with the
/// shipped `bones` protos they import written under `root`; the file is
/// `root/l2.fds`.
///
/// # Panics
///
/// Panics when `root` cannot be written or the contract protos do not compile.
#[must_use]
pub fn compile(contract: &Path, root: &Path) -> PathBuf {
    compile_with(contract, root, Vec::new())
}

/// The descriptor set of the test service's contract with every shipped
/// `bones` proto, imported or not, which is what the contract package ships.
///
/// # Panics
///
/// Panics when the contract protos or the shipped protos cannot be compiled or
/// written.
#[must_use]
pub fn shipped_descriptor() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "{}-{}-shipped-protos",
            env!("CARGO_PKG_NAME"),
            std::process::id()
        ));
        let shipped = api_bones_protos::files()
            .map(|(relative, _)| relative.to_owned())
            .filter(|relative| relative.starts_with("bones/"))
            .collect();
        compile_with(&repo().join("tests/l2/proto"), &root, shipped)
    })
}

fn compile_with(contract: &Path, root: &Path, mut files: Vec<String>) -> PathBuf {
    let _ = fs::remove_dir_all(root);
    for (relative, bytes) in api_bones_protos::files() {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("a directory")).expect("created");
        fs::write(path, bytes).expect("a proto");
    }
    protos_under(contract, contract, &mut files);
    let mut compiler = protox::Compiler::new([contract, root]).expect("include paths");
    compiler.include_imports(true);
    compiler
        .open_files(&files)
        .expect("the contract protos compile");
    let file = root.join("l2.fds");
    fs::write(&file, compiler.encode_file_descriptor_set()).expect("a descriptor set");
    file
}

/// The encoded descriptor set of the one proto `source`, written as `name`
/// under `dir`, with the well-known imports protox ships.
///
/// # Panics
///
/// Panics when `dir` cannot be written or the proto does not compile.
#[must_use]
pub fn compile_source(dir: &Path, name: &str, source: &str) -> Vec<u8> {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().expect("a directory")).expect("a directory");
    fs::write(path, source).expect("a proto");
    let mut compiler = protox::Compiler::new([dir]).expect("include paths");
    compiler.include_imports(true);
    compiler.open_file(name).expect("a valid proto");
    compiler.encode_file_descriptor_set()
}

fn protos_under(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("a proto directory")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            protos_under(root, &path, out);
        } else if path.extension().is_some_and(|ext| ext == "proto") {
            let relative = path.strip_prefix(root).expect("under the root");
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("descriptor-support-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a directory");
        dir
    }

    const PROTO: &str = "syntax = \"proto3\";\npackage t.v1;\nmessage M {}\n";

    #[test]
    fn protos_under_lists_sorted_relative_protos_only() {
        let dir = scratch("list");
        fs::create_dir_all(dir.join("b/v1")).expect("a directory");
        fs::create_dir_all(dir.join("a")).expect("a directory");
        fs::write(dir.join("b/v1/x.proto"), PROTO).expect("a proto");
        fs::write(dir.join("a/y.proto"), PROTO).expect("a proto");
        fs::write(dir.join("a/notes.txt"), "no").expect("a file");
        let mut found = Vec::new();
        protos_under(&dir, &dir, &mut found);
        assert_eq!(found, ["a/y.proto", "b/v1/x.proto"]);
    }

    #[test]
    fn compile_source_encodes_the_message() {
        let dir = scratch("source");
        let bytes = compile_source(&dir, "t/v1/t.proto", PROTO);
        assert_ne!(bytes.len(), 0);
        assert!(String::from_utf8_lossy(&bytes).contains("t.v1"));
    }

    #[test]
    fn compile_writes_the_descriptor_set_beside_the_shipped_protos() {
        let contract = scratch("contract");
        fs::create_dir_all(contract.join("t/v1")).expect("a directory");
        fs::write(contract.join("t/v1/t.proto"), PROTO).expect("a proto");
        let root = scratch("root");
        let file = compile(&contract, &root);
        assert_eq!(file, root.join("l2.fds"));
        assert!(fs::metadata(&file).expect("written").len() > 0);
        assert!(api_bones_protos::files().all(|(relative, _)| root.join(relative).is_file()));
    }

    #[test]
    fn repo_is_the_workspace_root() {
        assert!(repo().join("tests/l2/proto").is_dir());
    }

    #[test]
    fn descriptor_is_the_contract_set_written_once() {
        let file = descriptor();
        assert_eq!(file, descriptor());
        assert_eq!(file.file_name().expect("a file name"), "l2.fds");
        assert_ne!(fs::metadata(file).expect("written").len(), 0);
    }
}

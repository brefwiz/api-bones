// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Descriptor-set helpers over explicit paths, shared by the generator's
//! integration tests and the internal BDD lane; nothing here reads the
//! including crate's manifest directory or binaries.

use std::fs;
use std::path::{Path, PathBuf};

/// The descriptor set of the contract protos under `contract`, with the
/// shipped `bones` protos they import written under `root`; the file is
/// `root/l2.fds`.
pub fn compile(contract: &Path, root: &Path) -> PathBuf {
    let _ = fs::remove_dir_all(root);
    for (relative, bytes) in api_bones_protos::files() {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("a directory")).expect("created");
        fs::write(path, bytes).expect("a proto");
    }
    let mut files = Vec::new();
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

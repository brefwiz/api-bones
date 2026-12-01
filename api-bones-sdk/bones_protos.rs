// SPDX-License-Identifier: MIT
//! Stages the shipped `bones` protos for a build script. This crate's build
//! script and the unpublished test kit's both include it by path.

use std::path::Path;

/// Writes `files`, the shipped protos, under `root`, at the import paths the
/// boundary proto uses.
pub fn write_bones_protos<'a>(root: &Path, files: impl Iterator<Item = (&'a str, &'a [u8])>) {
    for (relative, bytes) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("a proto path has a directory"))
            .expect("create the proto directory");
        std::fs::write(path, bytes).expect("write a proto");
    }
}

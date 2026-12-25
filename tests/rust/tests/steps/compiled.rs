// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! One scenario contract compiled against the shipped `bones/v1` files, in the
//! form the `api-bones-automation` entry points take.

use protox::Compiler;

use super::shipped_resolver::{CONTRACT, compiler};

/// Each source file the declaration digest covers, as name and bytes.
pub type Sources = [(String, Vec<u8>); 1];

/// The compiler holding `source`, its encoded descriptor set and the sources
/// the declaration digest covers.
pub fn compiled(source: &str) -> (Compiler, Vec<u8>, Sources) {
    let mut compiler = compiler(source.to_owned(), api_bones_protos::files());
    compiler.include_imports(true);
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let set = compiler.encode_file_descriptor_set();
    let sources = [(CONTRACT.to_owned(), source.as_bytes().to_vec())];
    (compiler, set, sources)
}

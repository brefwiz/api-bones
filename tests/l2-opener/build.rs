// SPDX-License-Identifier: MIT
//! Generates the args message of the opener from the test service's protos.

use std::path::PathBuf;

const OPENER: &str = "contract/sdk/v1/opener.proto";

fn main() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
    // Read at run time: a cached build script binary keeps the path of the
    // checkout that compiled it.
    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"),
    );
    let protos = manifest.join("../l2/proto");

    let mut compiler = protox::Compiler::new([&protos]).expect("proto include paths");
    compiler.include_imports(true);
    compiler
        .open_files([OPENER])
        .expect("compile the opener protos");
    let descriptor_set = out_dir.join("opener.fds");
    std::fs::write(&descriptor_set, compiler.encode_file_descriptor_set())
        .expect("write descriptor set");

    connectrpc_build::Config::new()
        .files(&[OPENER])
        .descriptor_set(&descriptor_set)
        .generate_json(false)
        .emit_register_fn(false)
        .emit_rerun_directives(false)
        .include_file("_connectrpc.rs")
        .compile()
        .expect("generate the opener messages");

    println!("cargo:rerun-if-changed=../l2/proto");
    println!("cargo:rerun-if-env-changed=BREFWIZ_CODEGEN_INPUTS_SHA");
}

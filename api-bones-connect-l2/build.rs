// SPDX-License-Identifier: MIT
//! Generates the messages the exports take and answer from the protos
//! `api-bones-protos` ships.

use std::path::PathBuf;

const BOUNDARY: &str = "bones/sdk/v1/boundary.proto";
const LIBRARY: &str = "bones/sdk/v1/library.proto";

fn main() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let protos = out_dir.join("bones-protos");
    for (relative, bytes) in api_bones_protos::files() {
        let path = protos.join(relative);
        std::fs::create_dir_all(path.parent().expect("a proto path has a directory"))
            .expect("create the proto directory");
        std::fs::write(path, bytes).expect("write a proto");
    }

    let mut compiler = protox::Compiler::new([&protos]).expect("proto include paths");
    compiler.include_imports(true);
    compiler
        .open_files([BOUNDARY, LIBRARY])
        .expect("compile the SDK protos");
    let descriptor_set = out_dir.join("library.fds");
    std::fs::write(&descriptor_set, compiler.encode_file_descriptor_set())
        .expect("write descriptor set");

    connectrpc_build::Config::new()
        .files(&[
            BOUNDARY,
            LIBRARY,
            "bones/v1/annotations.proto",
            "bones/v1/errors.proto",
            "bones/v1/fields.proto",
            "bones/v1/pagination.proto",
            "bones/v1/plan_requirement.proto",
        ])
        .descriptor_set(&descriptor_set)
        .generate_json(false)
        .emit_register_fn(false)
        .emit_rerun_directives(false)
        .include_file("_connectrpc.rs")
        .compile()
        .expect("generate the SDK messages");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=BREFWIZ_CODEGEN_INPUTS_SHA");
}

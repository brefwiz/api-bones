// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Generates the messages of the lane wire (`bones.sdk.testkit.v1`) and the
//! boundary messages a host answers with (`bones.sdk.v1`), from the lane proto
//! this crate owns and the protos `api-bones-protos` ships. The generated code
//! carries no JSON form: nothing crosses the lane as text.

#[cfg(feature = "runtime")]
use std::path::PathBuf;

#[cfg(feature = "runtime")]
#[path = "../api-bones-sdk/bones_protos.rs"]
mod bones_protos;
#[cfg(feature = "runtime")]
use bones_protos::write_bones_protos;

#[cfg(feature = "runtime")]
const LANE: &str = "bones/sdk/testkit/v1/lane.proto";
#[cfg(feature = "runtime")]
const BOUNDARY: &str = "bones/sdk/v1/boundary.proto";
#[cfg(feature = "runtime")]
const PAGINATION: &str = "bones/v1/pagination.proto";
#[cfg(feature = "runtime")]
const ERRORS: &str = "bones/v1/errors.proto";
#[cfg(feature = "runtime")]
const ANNOTATIONS: &str = "bones/v1/annotations.proto";

#[cfg(not(feature = "runtime"))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}

#[cfg(feature = "runtime")]
fn main() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let own =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets the manifest dir"))
            .join("proto");
    let bones = out_dir.join("bones-protos");
    write_bones_protos(&bones, api_bones_protos::files());

    let mut compiler = protox::Compiler::new([&own, &bones]).expect("proto include paths");
    compiler.include_imports(true);
    compiler
        .open_files([LANE, BOUNDARY])
        .expect("compile the lane and boundary protos");
    let descriptor_set = out_dir.join("lane.fds");
    std::fs::write(&descriptor_set, compiler.encode_file_descriptor_set())
        .expect("write descriptor set");

    connectrpc_build::Config::new()
        .files(&[LANE, BOUNDARY, PAGINATION, ERRORS, ANNOTATIONS])
        .descriptor_set(&descriptor_set)
        .generate_json(false)
        .emit_register_fn(false)
        .include_file("_connectrpc.rs")
        .compile()
        .expect("generate the lane messages");

    println!("cargo:rerun-if-changed=proto");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../api-bones-sdk/bones_protos.rs");
    println!("cargo:rerun-if-env-changed=BREFWIZ_CODEGEN_INPUTS_SHA");
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What the tests build contracts from: protos compiled in memory or the
//! contract protos of the test service. Test-only; `api-bones-sdk-call-gen`
//! includes this file by path for its own unit tests.

use crate::wrapper_common::Contract;
use api_bones_sdk_model::{Export, Input, Param, ProtoRef, Return, Shape, Wire};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The wire of the `t.v1` message `name`.
pub(crate) fn message_wire(name: &str) -> Wire {
    Wire::Message(ProtoRef {
        path: format!("t::{name}"),
        full_name: format!("t.v1.{name}"),
    })
}

/// A string parameter taken by value.
pub(crate) fn param_of(name: &str) -> Param {
    Param {
        name: name.to_owned(),
        ty: "String".to_owned(),
        by_ref: false,
        object: false,
        host: false,
    }
}

/// An async method of the `sdk-call` surface taking `params` as fields.
pub(crate) fn export_of(method: &str, params: &[&str], args: Wire, ret: Return) -> Export {
    Export {
        method: method.to_owned(),
        shape: Shape::Method,
        sync: false,
        local: false,
        surface: "sdk-call".to_owned(),
        input: Input::Fields(params.iter().map(|name| param_of(name)).collect()),
        args,
        ret,
        gate: None,
        js_name: None,
    }
}

pub(crate) fn scratch(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "wrapper-ts-kit-{}-{tag}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory");
    dir
}

/// The contract of one proto file, `t/v1/t.proto`, with the well-known
/// imports protox ships.
pub(crate) fn compile(proto: &str) -> Contract {
    let dir = scratch("compile");
    let set = api_bones_descriptor_support::compile_source(&dir, "t/v1/t.proto", proto);
    let contract = Contract::decode(&set).expect("a set");
    std::fs::remove_dir_all(&dir).expect("cleaned");
    contract
}

/// The encoded descriptor set of every contract proto of the test
/// service, with the shipped `bones` protos they import.
fn encoded(tag: &str) -> Vec<u8> {
    let dir = scratch(tag);
    let contract = api_bones_descriptor_support::repo().join("tests/l2/proto");
    let file = api_bones_descriptor_support::compile(&contract, &dir);
    let bytes = std::fs::read(file).expect("a descriptor set");
    std::fs::remove_dir_all(&dir).expect("cleaned");
    bytes
}

/// The contract of the test service.
pub(crate) fn contract() -> Contract {
    Contract::decode(&encoded("contract")).expect("a set")
}

/// The descriptor set of the test service, written to a file of its own.
pub(crate) fn descriptor_file(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("wrapper-ts-{}-{tag}.fds", std::process::id()));
    std::fs::write(&path, encoded(&format!("file-{tag}"))).expect("a descriptor set");
    path
}

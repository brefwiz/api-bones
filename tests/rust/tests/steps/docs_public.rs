// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/docs_public.feature`.
//!
//! The contract is compiled against the shipped `bones/v1` files and the
//! marker is read back with `api_bones_protos::docs_public`.

use api_bones_protos::docs_public::declares_docs_public;
use cucumber::{given, then, when};
use prost_reflect::MethodDescriptor;

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::DocsPublicWorld;

fn contract(rpcs: &str) -> String {
    format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         message Req {{}}\n\
         service S {{\n{rpcs}}}\n"
    )
}

fn rpc(name: &str, marker: &str) -> String {
    format!(
        "  rpc {name}(Req) returns (Req) {{\n    \
         option (bones.v1.authz) = {{ kind: AUTHZ_KIND_PUBLIC }};\n{marker}  }}\n"
    )
}

fn compiled_method(world: &DocsPublicWorld, name: &str) -> MethodDescriptor {
    let mut compiler = compiler(contract(&world.source), api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    compiler
        .descriptor_pool()
        .get_service_by_name("contract.v1.S")
        .expect("service")
        .methods()
        .find(|m| m.name() == name)
        .unwrap_or_else(|| panic!("{name} is not declared"))
}

#[given(expr = "a public RPC {string} declaring docs_public {string}")]
fn given_marked(world: &mut DocsPublicWorld, name: String, value: String) {
    let marker = format!("    option (bones.v1.docs_public) = {value};\n");
    world.source.push_str(&rpc(&name, &marker));
}

#[given(expr = "a public RPC {string} declaring no docs_public")]
fn given_unmarked(world: &mut DocsPublicWorld, name: String) {
    world.source.push_str(&rpc(&name, ""));
}

#[when(expr = "the RPC {string} is read back from the compiled contract")]
fn when_read(world: &mut DocsPublicWorld, name: String) {
    let method = compiled_method(world, &name);
    world.documented = Some(declares_docs_public(&method));
}

#[then("it is documented publicly")]
fn then_documented(world: &mut DocsPublicWorld) {
    assert_eq!(world.documented, Some(true));
}

#[then("it is not documented publicly")]
fn then_not_documented(world: &mut DocsPublicWorld) {
    assert_eq!(world.documented, Some(false));
}

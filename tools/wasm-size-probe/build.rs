// SPDX-License-Identifier: MIT
//! Generates the probe clients; the logic is `src/build_support.rs`.
#[path = "src/build_support.rs"]
mod build_support;

fn main() {
    let out = std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo");
    // Read at run time: a cached build script binary keeps the path of the
    // checkout that compiled it, and `env!` would bake that path in.
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    build_support::build(&manifest, out.as_ref());
}

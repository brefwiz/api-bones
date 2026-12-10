// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Reads what a generated wrapper declares out of the manifests that prove it:
//! the runtime floor from the floor contract lane (`runtime-floor.json`, a link
//! to `tests/typescript-floor/package.json`), so the floor is the release the
//! lane proves the wrapper against, and the `pg` range from the runtime package
//! (`runtime-peers.json`, a link to `api-bones-sdk-runtime-ts/package.json`),
//! so a wrapper accepts the releases its runtime does.

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    export(
        "runtime-floor.json",
        "/devDependencies/@brefwiz~1api-bones-sdk-runtime",
        "API_BONES_SDK_RUNTIME_FLOOR",
    )?;
    export(
        "runtime-peers.json",
        "/peerDependencies/pg",
        "API_BONES_SDK_PG_RANGE",
    )
}

/// Hands the string at `pointer` of `manifest` to the crate as `variable`.
fn export(manifest: &str, pointer: &str, variable: &str) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed={manifest}");
    let document: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(manifest)?)?;
    let value = document
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("{manifest} has no string at {pointer}"))?;
    println!("cargo:rustc-env={variable}={value}");
    Ok(())
}

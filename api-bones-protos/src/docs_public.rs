// SPDX-License-Identifier: MIT
//! The explicit opt-in that makes a public RPC eligible for public SDK docs.
//!
//! A contract author marks an `AUTHZ_KIND_PUBLIC` RPC with the method option
//! `bones.v1.docs_public`. Being public never implies it, so the answer is
//! `true` only when the method itself says `true`. [`declares_docs_public`]
//! reads the marker back from a compiled descriptor, so every docs build reads
//! it the same way.

use prost_reflect::MethodDescriptor;

const DOCS_PUBLIC: &str = "bones.v1.docs_public";

/// Whether `method` declares `bones.v1.docs_public = true`.
///
/// A method with no marker, an explicit `false`, or a pool that does not
/// import `bones/v1/annotations.proto` declares nothing, and answers `false`.
#[must_use]
pub fn declares_docs_public(method: &MethodDescriptor) -> bool {
    let Some(extension) = method.parent_pool().get_extension_by_name(DOCS_PUBLIC) else {
        return false;
    };
    method
        .options()
        .get_extension(&extension)
        .as_bool()
        .unwrap_or(false)
}

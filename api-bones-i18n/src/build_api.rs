// SPDX-License-Identifier: MIT
//! Build-script side of the catalogs: embeds every `<dir>/<locale>.json` so a
//! locale added to the directory needs no code change.
//!
//! An emitter calls [`emit_error_catalogs`] from its `build.rs`, then
//! `api_bones_i18n::error_catalogs!("<emitter>")` once in its library.

#[path = "build.rs"]
mod shared;
pub use shared::*;

#[path = "build_emitter.rs"]
mod emitter;
pub use emitter::*;

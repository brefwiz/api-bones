// SPDX-License-Identifier: MIT
//! The native host boundary of the api-bones SDK for Kotlin and Swift.
//!
//! This crate is the one place the uniffi scaffolding is generated: the
//! `api-bones-sdk` core never depends on uniffi and keeps its unconditional
//! `forbid(unsafe_code)`. It adapts the core's ports to a foreign host:
//!
//! - [`FfiHost`]: what a native app answers, the credential and the spans.
//! - [`FfiCallCtx`]: the trace fields and list prefetch one call carries.
//! - [`ffi_baggage_keys`]: the baggage keys a printed trace may name.
//! - [`FfiHandle`]: a stream or batch the host reads with `next`.
//! - [`FfiListCall`]: a list the host reads page by page, with its first page,
//!   prefetch and span.
//! - [`FfiError`]: the `bones.sdk.v1.CallError` bytes of a failed call.
//! - [`call_env`], [`transport`]: what a generated client's constructor wires.
//! - [`format::format_error_bytes`]: an error's message in the viewer's language.
//!
//! The crate holds no `unsafe` of its own: only the uniffi macros expand it.

#![deny(unsafe_code)]

#[cfg(target_arch = "wasm32")]
compile_error!("api-bones-sdk-ffi is native-only: the browser binding is api-bones-sdk's wasm");

mod ctx;
mod error;
pub mod format;
mod handle;
mod host;
mod list;
mod transport;

pub use ctx::{FfiCallCtx, ffi_baggage_keys};
pub use error::FfiError;
pub use format::api_bones_sdk_build_info;
pub use handle::FfiHandle;
pub use host::{FfiHost, call_env};
pub use list::FfiListCall;
pub use transport::{check_base_url, require_base_url, transport};

/// The process-wide revision cache, for the test lane of the api-bones SDK.
/// Not a stable surface: it exists only with the feature `testkit`, which a
/// release build never enables.
#[cfg(feature = "testkit")]
#[doc(hidden)]
pub mod __testkit {
    pub use crate::host::{clear, revisions};
}

uniffi::setup_scaffolding!("api_bones_sdk_ffi");

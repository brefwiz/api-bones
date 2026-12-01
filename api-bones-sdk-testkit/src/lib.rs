// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The step table, compiler, program, goldens and census of the sdk-call
//! surface, and, behind the `runtime` feature, the test lane of the api-bones
//! SDK.
//!
//! [`program`], [`compile`], [`table`], [`outcome`], [`expect`], [`golden`] and
//! [`census`] are pure: no SDK, no transport. With `runtime` the Rust steps of
//! the shared contract call the Layer 2 clients through
//! `api_bones_sdk::lane::Lane`, and this crate is the lane that carries
//! those calls to a foreign dispatcher (Kotlin, Swift, ...): `wire` is the
//! protocol, `pump` the command/report pump, `lane` the `Lane` over it, `host`
//! the host the foreign wrapper calls back, `harness` the object the foreign
//! side pumps and `interp` the interpreter of a program against a backend.

pub mod canary;
pub mod census;
pub mod compile;
pub mod expect;
pub mod golden;
pub mod outcome;
pub mod program;
pub mod table;

#[cfg(feature = "runtime")]
pub mod harness;
#[cfg(feature = "runtime")]
pub mod host;
#[cfg(feature = "runtime")]
pub mod interp;
#[cfg(feature = "runtime")]
pub mod lane;
#[cfg(feature = "runtime")]
pub mod pump;
#[cfg(feature = "runtime")]
pub mod step;
#[cfg(feature = "runtime")]
pub mod wire;

#[cfg(feature = "runtime")]
pub use harness::{HarnessError, LaneHarness, RunConfig, RunFuture, Runner, register_runner};
#[cfg(feature = "runtime")]
pub use pump::{Contract, Core, Shape};
#[cfg(feature = "runtime")]
pub use wire::{Malformed, pb};

#[cfg(feature = "runtime")]
uniffi::setup_scaffolding!("api_bones_sdk_testkit");

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The step table, compiler, program, goldens and census of the sdk-call
//! surface, and, behind the `lane` feature, the test lane of the api-bones
//! SDK.
//!
//! [`program`], [`compile`], [`table`], [`outcome`], [`expect`], [`golden`],
//! [`catalog`] and [`census`] are pure: no SDK, no transport. With `lane` the Rust steps of
//! the shared contract call the Layer 2 clients through
//! `api_bones_sdk::lane::Lane`, and this crate is the lane that carries
//! those calls to a foreign dispatcher (Kotlin, Swift, ...): `wire` is the
//! protocol, `pump` the command/report pump, `lane` the `Lane` over it, `host`
//! the host the foreign wrapper calls back, `harness` the object the foreign
//! side pumps, `child` the same lane over a socket to a child process. The
//! interpreter of a program against a backend is `api-bones-sdk-interp`.

pub mod canary;
pub mod catalog;
pub mod census;
pub mod compile;
pub mod expect;
pub mod golden;
pub mod outcome;
pub mod program;
pub mod table;

#[cfg(all(feature = "lane", unix))]
pub mod child;
#[cfg(feature = "lane")]
pub mod harness;
#[cfg(feature = "lane")]
pub mod host;
#[cfg(feature = "lane")]
pub mod lane;
#[cfg(feature = "lane")]
pub mod pump;
#[cfg(feature = "lane")]
pub mod step;
#[cfg(feature = "lane")]
pub mod wire;

#[cfg(feature = "lane")]
pub use harness::{HarnessError, LaneHarness, RunConfig, RunFuture, Runner, register_runner};
#[cfg(feature = "lane")]
pub use pump::{Contract, Core, Shape};
#[cfg(feature = "lane")]
pub use wire::{Malformed, pb};

#[cfg(feature = "lane")]
uniffi::setup_scaffolding!("api_bones_sdk_testkit");

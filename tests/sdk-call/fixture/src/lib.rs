// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The one server every `sdk-call` lane talks to.
//!
//! It serves the numbers, widgets and events Connect services of the test
//! contract, scripted and observed through three control calls over HTTP
//! (see [`front`]); nothing of it is per language. The direct and ffi lanes of
//! the Rust oracle and every native suite use the same binary.
//!
//! Each scenario gets fresh state under a path namespace of its own, so the
//! process-wide revision cache never crosses from one scenario to the next.
//!
//! The credential a host presents follows one grammar the fixture checks:
//! `Bearer bones:<subject>:<org>[:<tag>]`, see [`ops::parse_credential`].

pub mod front;
pub mod mutual;
pub mod ops;
pub mod paging;
pub mod public_lane;
pub mod redirect;
pub mod scenario;
pub mod services;
mod unprocessed;

// What both the fixture and the Rust step lane serve the widgets contract with
// lives beside the lane's steps.
#[path = "../../../rust/tests/steps/support.rs"]
pub mod support;

pub use front::Bound;

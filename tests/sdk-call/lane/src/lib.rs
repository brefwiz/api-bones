// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The sdk-call steps behind a lane harness.
//!
//! This library is what a foreign dispatcher loads: the Rust steps of the
//! shared contract (the library of `api-bones-sdk-call-contract-rust`, which
//! the direct lane's test runs as well), the test service's Layer 2 and the
//! lane harness in one cdylib, so the uniffi namespaces of all three resolve to
//! one library. The foreign side calls [`register_lane_runner`], then builds a
//! `LaneHarness`, which starts the run, and pumps its commands.
//! [`ffi_dispatch`] is the reference dispatcher that does the same in Rust.

use std::sync::Arc;

pub mod ffi_dispatch;
pub mod runner;

// The scaffolding of each namespace the foreign side loads is generated in the
// crate that owns it; a symbol of each crate is named here so its object code
// is linked into the cdylib and the scaffolding is exported from it.
pub use api_bones_sdk_ffi::FfiListCall;
pub use api_bones_sdk_testkit::LaneHarness;
pub use api_bones_test_service_l2::{EventsClientFfi, NumbersClientFfi, WidgetsClientFfi};

uniffi::setup_scaffolding!("api_bones_sdk_lane");

/// Registers the runner of the sdk-call steps. A foreign dispatcher calls it
/// before it builds a `LaneHarness`; `false` when one was registered before.
#[uniffi::export]
#[must_use]
pub fn register_lane_runner() -> bool {
    runner::register()
}

/// Runs the steps configured by the bytes of a `LaneConfig` through the Rust
/// reference dispatcher and returns the exit code of the run: 0 when every
/// scenario passed and the census is green.
pub async fn run_ffi(config: Vec<u8>) -> i32 {
    // A runner registered earlier in this process is this same one.
    let _ = register_lane_runner();
    let harness = match LaneHarness::new(config) {
        Ok(harness) => harness,
        Err(error) => {
            eprintln!("the ffi lane could not start: {error}");
            return 2;
        }
    };
    let core = harness.core();
    ffi_dispatch::pump(Arc::clone(&core), ffi_dispatch::Dispatcher::over(&core)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_configuration_that_does_not_decode_ends_the_lane_red() {
        assert_eq!(run_ffi(vec![0xff, 0xff]).await, 2);
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the sdk-call scenarios through the Rust reference dispatcher: the
//! `ffi` lane. `SDK_LANE_FEATURES` names the Gherkin file (the contract's
//! `sdk_call.feature` when unset) and `SDK_LANE_TAGS` selects scenarios.

use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let features = std::env::var("SDK_LANE_FEATURES").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../features/sdk_call.feature").to_owned()
    });
    let tags = std::env::var("SDK_LANE_TAGS").unwrap_or_default();
    let config = api_bones_sdk_testkit::wire::encode_config(&features, &tags);
    let code = api_bones_sdk_lane::run_ffi(config).await;
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

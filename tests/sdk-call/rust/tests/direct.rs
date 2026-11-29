// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the `sdk-call` contract through the direct lane: the generated Layer 2
//! clients of the test service against a loopback connectrpc server. The steps
//! are in this package's library, which the lane library shares.

#[tokio::main]
async fn main() {
    api_bones_sdk_call_contract_rust::run_direct().await;
}

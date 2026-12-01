// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The contract through the ffi lane: the `api-bones-sdk-ffi` types, held to
//! the goldens the direct lane recorded.

#[tokio::main]
async fn main() {
    api_bones_sdk_call_contract_rust::run_ffi().await;
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The world of the source-refusal contract.

use std::sync::{Arc, Mutex};

/// The env of a caller whose source refuses reads, the server it calls, and
/// what the call came to.
#[derive(Default, cucumber::World)]
pub struct SourceRefusalWorld {
    /// The caller's env, not yet bound to the server.
    pub env: Option<api_bones_sdk::call::CallEnv>,
    pub base_url: String,
    pub sends: Arc<std::sync::atomic::AtomicUsize>,
    pub renewals: Arc<std::sync::atomic::AtomicUsize>,
    pub refused_reads: Arc<std::sync::atomic::AtomicUsize>,
    /// Set once a source that waits to be switched on refuses.
    pub armed: Arc<std::sync::atomic::AtomicBool>,
    /// The client configuration of the env bound to the server.
    pub config: Option<connectrpc::client::ClientConfig>,
    /// The list cache of the caller.
    pub cache: Option<api_bones_page::RevisionCache>,
    /// The `if-none-match` of each list of parts the server received.
    pub revisions_asked: Arc<Mutex<Vec<String>>>,
    pub told: Arc<std::sync::atomic::AtomicUsize>,
    /// The code the server answers its next request with.
    pub next: Arc<Mutex<Option<connectrpc::ErrorCode>>>,
    pub outcome: Option<Result<(), api_bones_sdk::Error>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(SourceRefusalWorld, refusals);

impl std::fmt::Debug for SourceRefusalWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceRefusalWorld").finish_non_exhaustive()
    }
}

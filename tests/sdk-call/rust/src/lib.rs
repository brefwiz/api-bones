// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust lane of the `sdk-call` contract.
//!
//! The contract's features are compiled by the testkit's step table into one
//! program per feature, and the testkit's interpreter runs every scenario of
//! it whole. Two backends run the same programs
//! against the one fixture server of `../fixture`: [`run_direct`] drives the
//! idiomatic Layer 2 clients and records the goldens when
//! `SDK_CALL_GOLDEN=record`; [`run_ffi`] drives the `api-bones-sdk-ffi` types
//! and verifies what the direct lane recorded. [`canary_goes_red`] runs one
//! canary through either. [`shared_cache`] and [`exclusive_cache`] keep a test
//! that walks ffi lists and an ffi lane that empties the process's revision
//! cache from overlapping.

mod corpus;
mod evidence;
mod lane;
mod suite;
#[cfg(unix)]
mod typescript;

/// An empty directory of this test process, named `name`.
#[cfg(test)]
fn scratch(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!("sdk-call-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

pub use corpus::{Corpus, LITERAL_STEP_FEATURES, features_in_scope, surfaces_in_scope};
pub use evidence::manifest;
pub use lane::{Kind, Verdict};
pub use suite::{
    SharedCache, canary_goes_red, contract_features, exclusive_cache, run, shared_cache,
};

/// Runs the contract through the direct lane and exits the process with the
/// verdict.
///
/// With `SDK_LANE=typescript` the same scenarios run through the TypeScript
/// lane: a Node child of this process runs the generated dispatch and the exit
/// code is the one the run ends with.
pub async fn run_direct() {
    #[cfg(unix)]
    if typescript::selected(std::env::var("SDK_LANE").ok().as_deref()) {
        std::process::exit(typescript::run().await);
    }
    suite::exit_with(Kind::Direct)
}

/// Runs the contract through the ffi lane and exits the process with the
/// verdict.
pub async fn run_ffi() {
    suite::exit_with(Kind::Ffi)
}

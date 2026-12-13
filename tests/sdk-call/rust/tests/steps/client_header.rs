// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The SDK a call says it is, as the server sees it.

use cucumber::then;

use super::SdkCallWorld;

/// What a generated native SDK says it is: the version of `api-bones-sdk`, as
/// its own and as its core's.
pub(super) fn identity_of_this_sdk() -> String {
    let version = include_str!("../../../../../api-bones-sdk/Cargo.toml")
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("api-bones-sdk states its version");
    format!("rust/{version};core={version};runtime=native")
}

fn last_named(world: &SdkCallWorld) -> String {
    world
        .seen()
        .pop()
        .expect("the server saw a request")
        .client_sdk
        .expect("the request named its SDK")
}

#[then("the last request the server saw named the SDK of this language")]
fn named_this_language(world: &mut SdkCallWorld) {
    assert_eq!(last_named(world), identity_of_this_sdk());
}

#[then(expr = "the last request the server saw named its SDK {string}")]
fn named(world: &mut SdkCallWorld, value: String) {
    assert_eq!(last_named(world), value);
}

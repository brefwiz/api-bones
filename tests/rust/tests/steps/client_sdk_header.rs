// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/client_sdk_header.feature`.

use api_bones::sdk_client::{
    ClientIdentity, InvalidSdkVersion, MAX_BUCKETS_PER_LANGUAGE, SDK_CLIENT_MAX_BYTES, SdkLanguage,
    SdkRuntime, format_header,
};
use cucumber::{given, then, when};

use crate::world::ClientSdkHeaderWorld;

fn language(name: &str) -> SdkLanguage {
    SdkLanguage::parse(name).unwrap_or_else(|| panic!("unlisted language {name}"))
}

fn runtime(name: &str) -> SdkRuntime {
    SdkRuntime::parse(name).unwrap_or_else(|| panic!("unlisted runtime {name}"))
}

fn read(world: &mut ClientSdkHeaderWorld) {
    let identity = ClientIdentity::parse(world.header.as_deref().map(str::as_bytes));
    world.read = Some(world.cap.admit(identity));
}

#[given(expr = "an SDK in {string} at version {string} on core {string} running in {string}")]
fn given_sdk(
    world: &mut ClientSdkHeaderWorld,
    name: String,
    version: String,
    core_version: String,
    host: String,
) {
    world.sdk = Some([name, version, core_version, host]);
}

#[given(
    expr = "a request from an SDK in {string} at version {string} on core {string} running in {string}"
)]
fn given_formatted_request(
    world: &mut ClientSdkHeaderWorld,
    name: String,
    version: String,
    core_version: String,
    host: String,
) {
    world.sdk = Some([name, version, core_version, host]);
    world.header = Some(format_given_sdk(world).expect("the SDK formats its header"));
}

#[given("a request with no identity header")]
fn given_no_header(world: &mut ClientSdkHeaderWorld) {
    world.header = None;
}

#[given(expr = "a request whose identity header is {string}")]
fn given_header(world: &mut ClientSdkHeaderWorld, value: String) {
    world.header = Some(value);
}

#[given("a request whose identity header is longer than a server reads")]
fn given_oversized_header(world: &mut ClientSdkHeaderWorld) {
    world.header = Some("a".repeat(SDK_CLIENT_MAX_BYTES + 1));
}

#[given(expr = "a server that has seen as many {string} versions as it keeps")]
fn given_full_cap(world: &mut ClientSdkHeaderWorld, name: String) {
    for minor in 0..MAX_BUCKETS_PER_LANGUAGE {
        world.header = Some(format!("{name}/1.{minor}.0;core=1.0.0;runtime=native"));
        read(world);
    }
}

fn format_given_sdk(world: &ClientSdkHeaderWorld) -> Result<String, InvalidSdkVersion> {
    let [name, version, core_version, host] = world.sdk.as_ref().expect("an SDK was given");
    format_header(language(name), version, core_version, runtime(host))
}

#[when("the SDK formats its header")]
fn when_formatted(world: &mut ClientSdkHeaderWorld) {
    world.formatted = Some(format_given_sdk(world));
}

#[when("a server reads the request")]
fn when_read(world: &mut ClientSdkHeaderWorld) {
    read(world);
}

#[then(expr = "the request is counted as {string} version {string} runtime {string}")]
fn then_counted(world: &mut ClientSdkHeaderWorld, name: String, version: String, host: String) {
    let identity = world.read.expect("the server read the request");
    assert_eq!(identity.language_label(), name);
    assert_eq!(identity.version_label(), version);
    assert_eq!(identity.runtime_label(), host);
}

#[then("the SDK is refused a header")]
fn then_refused(world: &mut ClientSdkHeaderWorld) {
    assert!(
        matches!(world.formatted, Some(Err(_))),
        "{:?}",
        world.formatted
    );
}

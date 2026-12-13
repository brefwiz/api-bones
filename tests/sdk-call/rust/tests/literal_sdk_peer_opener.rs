// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_peer_opener.feature` through the literal Rust steps:
//! the opener fixture's credential object, and the test service SDK opened on
//! it, against the fixture served on loopback.

use api_bones_sdk::Error;
use api_bones_sdk_interp::Fixture;
use api_bones_sdk_interp::served::{Scenario, Server};
use api_bones_test_service_l2::ApiBonesSdk;
use api_bones_test_service_opener::OpenedCredential;
use api_bones_test_service_opener::fixtures::open_session_as;
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, given, then, when};
use serde_json::{Value, json};

#[derive(Default, World)]
struct OpenerWorld {
    scenario: Option<Scenario>,
    /// The peer SDK a Given opened.
    sdk: Option<ApiBonesSdk>,
    /// The credential a Given made, not yet opened on.
    credential: Option<OpenedCredential>,
    /// What the peer SDK's `WhoAmI` answered.
    answer: Option<Result<String, Error>>,
    refusal: Option<Error>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(OpenerWorld, refusals);

impl std::fmt::Debug for OpenerWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenerWorld")
            .field("answer", &self.answer)
            .field("refusal", &self.refusal)
            .finish_non_exhaustive()
    }
}

#[given(expr = "a peer SDK caller {string} in {string}")]
async fn opened_as(world: &mut OpenerWorld, subject: String, org: String) {
    let server = Server::start().await.expect("the fixture serves");
    let opened = server
        .begin("peer-opener", "00")
        .await
        .expect("the fixture opens a scenario");
    world.scenario = Some(opened.scenario);
    let credential = open_session_as(opened.base_url, subject, org)
        .await
        .expect("a credential");
    world.sdk = Some(credential.client().expect("the peer SDK opens"));
}

#[when("the caller asks the peer SDK who the caller is")]
async fn asks(world: &mut OpenerWorld) {
    let sdk = world.sdk.as_ref().expect("a Given opened the peer SDK");
    world.answer = Some(sdk.session_client.who_am_i().await);
}

#[given(expr = "a peer credential of {string} in {string} at {string}")]
async fn credential_at(world: &mut OpenerWorld, subject: String, org: String, base_url: String) {
    world.credential = Some(
        open_session_as(base_url, subject, org)
            .await
            .expect("a credential"),
    );
}

#[when("the caller opens the peer SDK on that credential")]
fn opens_on(world: &mut OpenerWorld) {
    let credential = world
        .credential
        .as_ref()
        .expect("a Given made the credential");
    world.refusal = credential.client().err();
}

#[then(expr = "the server read the bearer of {string} in {string} on {string}")]
async fn read_bearer(world: &mut OpenerWorld, subject: String, org: String, method: String) {
    // A bearer caller carries no session cookie, so the server answers none.
    match world.answer.as_ref().expect("the peer SDK was asked") {
        Ok(session) => assert_eq!(session, "", "the peer SDK carried a session"),
        Err(refusal) => panic!("the peer SDK was refused: {refusal:?}"),
    }
    let seen = world
        .scenario
        .as_ref()
        .expect("a server")
        .op(&json!({"op": "seen"}))
        .await
        .expect("the fixture reads back")
        .expect("what the server saw");
    let seen: Vec<Value> = serde_json::from_value(seen).expect("an array of requests");
    let last = seen.last().expect("a request");
    let called = last["method"].as_str().expect("a method");
    assert!(called.ends_with(&format!("/{method}")), "called {called}");
    // The header is compared without being rendered into the failure.
    assert!(
        last["authorization"] == format!("Bearer bones:{subject}:{org}:0"),
        "the request carried the bearer of {subject}"
    );
}

/// What a generated native SDK says it is: the version of `api-bones-sdk`, as
/// its own and as its core's.
fn identity_of_this_sdk() -> String {
    let version = include_str!("../../../../api-bones-sdk/Cargo.toml")
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("api-bones-sdk states its version");
    format!("rust/{version};core={version};runtime=native")
}

#[then("the peer SDK named itself to the server as the SDK of this language")]
async fn named_this_language(world: &mut OpenerWorld) {
    assert!(
        matches!(world.answer, Some(Ok(_))),
        "the peer SDK was not answered"
    );
    let seen = world
        .scenario
        .as_ref()
        .expect("a server")
        .op(&json!({"op": "seen"}))
        .await
        .expect("the fixture reads back")
        .expect("what the server saw");
    let named = seen
        .as_array()
        .and_then(|requests| requests.last())
        .and_then(|last| last["client_sdk"].as_str())
        .expect("the request named its SDK");
    assert_eq!(named, identity_of_this_sdk());
}

#[then(expr = "the opener is refused with the platform code {string}")]
fn refused(world: &mut OpenerWorld, platform: String) {
    let error = world.refusal.as_ref().expect("the opener was refused");
    assert_eq!(error.platform, platform, "{error:?}");
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_peer_opener.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<OpenerWorld>(features)
    .await;
}

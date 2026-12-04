// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_object_credential.feature` through the literal Rust
//! steps: the credential object the test service's session client hands out is
//! the credential of another session, against the fixture served on loopback.

use api_bones::connect::ConnectCode;
use api_bones_sdk::Error;
use api_bones_sdk::call::CallEnv;
use api_bones_sdk_interp::Fixture;
use api_bones_sdk_interp::served::{Scenario, Server};
use api_bones_test_service_l2::{HeldCredential, SessionClient};
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, given, then, when};
use serde_json::{Value, json};

/// The server of one scenario.
struct Served {
    scenario: Scenario,
    base_url: String,
}

#[derive(Default, World)]
struct CredentialWorld {
    served: Option<Served>,
    held: Option<HeldCredential>,
    answer: Option<Result<String, Error>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(CredentialWorld, refusals);

impl std::fmt::Debug for CredentialWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialWorld")
            .field("answer", &self.answer)
            .finish_non_exhaustive()
    }
}

impl CredentialWorld {
    /// This scenario's server, served on first use.
    async fn served(&mut self) -> &Served {
        if self.served.is_none() {
            let server = Server::start().await.expect("the fixture serves");
            let opened = server
                .begin("object-credential", "00")
                .await
                .expect("the fixture opens a scenario");
            self.served = Some(Served {
                scenario: opened.scenario,
                base_url: opened.base_url,
            });
        }
        self.served.as_ref().expect("the server was just started")
    }

    /// Sends `op` to this scenario's server.
    async fn op(&mut self, op: &Value) -> Option<Value> {
        self.served()
            .await
            .scenario
            .op(op)
            .await
            .expect("the fixture takes the op")
    }

    fn held(&self) -> &HeldCredential {
        self.held
            .as_ref()
            .expect("the caller holds the credential object")
    }
}

#[given(expr = "the caller holds the credential object of {string} in {string}")]
async fn holds_the_credential_object(world: &mut CredentialWorld, subject: String, org: String) {
    let base_url = world.served().await.base_url.clone();
    let maker = SessionClient::new(&base_url, CallEnv::anonymous()).expect("the client opens");
    world.held = Some(maker.hold_credential(subject, org));
}

#[given("the server refuses the next session request of the credential object as unauthenticated")]
async fn refuses_the_next_request(world: &mut CredentialWorld) {
    world
        .op(&json!({"op": "refuse", "kind": "unauthenticated", "first": 1, "service": "session"}))
        .await;
}

#[given(
    "the server refuses the next session request of the credential object and its renewed replay as unauthenticated"
)]
async fn refuses_the_request_and_its_replay(world: &mut CredentialWorld) {
    world
        .op(&json!({"op": "refuse", "kind": "unauthenticated", "first": 2, "service": "session"}))
        .await;
}

#[then(expr = "the credential object speaks for {string}")]
fn speaks_for(world: &mut CredentialWorld, subject: String) {
    assert_eq!(world.held().subject(), subject);
}

#[when("a session over the credential object asks who the caller is through the SDK")]
async fn asks_over_the_credential_object(world: &mut CredentialWorld) {
    let base_url = world.served().await.base_url.clone();
    let held = world
        .held
        .take()
        .expect("the caller holds the credential object");
    let session = SessionClient::new(&base_url, CallEnv::new(held)).expect("the client opens");
    world.answer = Some(session.who_am_i().await);
}

#[then("the session over the credential object is answered")]
fn is_answered(world: &mut CredentialWorld) {
    let answer = world.answer.as_ref().expect("the session asked");
    assert!(answer.is_ok(), "{answer:?}");
}

#[then("the session over the credential object is refused as unauthenticated")]
fn is_refused_as_unauthenticated(world: &mut CredentialWorld) {
    let answer = world.answer.as_ref().expect("the session asked");
    let error = answer.as_ref().expect_err("a refusal");
    assert_eq!(
        error.connect_code,
        ConnectCode::Unauthenticated,
        "{error:?}"
    );
    assert_eq!(error.platform, "UNAUTHORIZED", "{error:?}");
}

#[then(
    expr = "the server saw the requests of the credential object carry {string} of {string} at the renewals {string}"
)]
async fn saw_the_credential(
    world: &mut CredentialWorld,
    subject: String,
    org: String,
    renewals: String,
) {
    let seen = world
        .op(&json!({"op": "seen"}))
        .await
        .expect("what the server saw");
    let carried: Vec<&str> = seen
        .as_array()
        .expect("an array of requests")
        .iter()
        .map(|request| request["authorization"].as_str().expect("a header value"))
        .collect();
    let expected: Vec<String> = renewals
        .split(',')
        .map(|renewal| format!("Bearer bones:{subject}:{org}:{renewal}"))
        .collect();
    assert_eq!(carried, expected);
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_object_credential.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<CredentialWorld>(features)
    .await;
}

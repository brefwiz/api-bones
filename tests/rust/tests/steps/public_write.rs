// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `tests/features/connect_public_write.feature`, answered by
//! a connectrpc client calling through `PublicWriteTransport`.

use std::sync::{Arc, Mutex};

use api_bones::connect::public_write::{
    BUCKET_SECONDS, Submission, index_public_write_policy, solve,
};
use api_bones::connect::{PublicWriteTransport, UnsupportedPolicySchema};
use api_bones_contract_rust::JoinRequest;
use connectrpc::ConnectError;
use connectrpc::client::{
    BoxFuture, ClientBody, ClientConfig, ClientTransport, HttpClient, full_body,
};
use cucumber::{given, then, when};
use http::{Method, Request, Response};
use http_body_util::BodyExt as _;

use crate::world::{LaneRequest, PublicWriteWorld as World};

const ORGANIZATION: &str = "acme";
const JOIN: &str = "/pkg.v1.PublicService/Join";

const TRUSTED: &str = r#"{
    "kind": "SIGNAL",
    "orgField": {"name": "organization", "jsonName": "organization", "number": 1},
    "idempotencyKeyField": {"name": "idempotency_key", "jsonName": "idempotencyKey", "number": 2},
    "difficultyBits": 4
}"#;

const TOKEN_READ: &str = r#"{
    "kind": "TOKEN_READ",
    "orgField": {"name": "organization", "jsonName": "organization", "number": 1}
}"#;

fn ok() -> (u16, &'static str, String) {
    (200, "application/proto", String::new())
}

fn refusal(code: &str) -> (u16, &'static str, String) {
    let body = serde_json::json!({"code": code, "message": "refused"}).to_string();
    (403, "application/json", body)
}

/// `PublicWriteProofRequired { difficulty_bits, server_time_unix: 600 }` as a Connect error body.
fn demand(difficulty_bits: u32) -> (u16, &'static str, String) {
    let value = match difficulty_bits {
        4 => "CAQQ2AQ",
        12 => "CAwQ2AQ",
        25 => "CBkQ2AQ",
        other => panic!("no encoded demand for {other} bits"),
    };
    let body = serde_json::json!({
        "code": "failed_precondition",
        "message": "proof required",
        "details": [{"type": "envelope.v1.PublicWriteProofRequired", "value": value}],
    });
    (400, "application/json", body.to_string())
}

#[derive(Clone)]
struct Lane {
    seen: Arc<Mutex<Vec<LaneRequest>>>,
    answers: Vec<(u16, &'static str, String)>,
    unreachable: bool,
}

impl ClientTransport for Lane {
    type ResponseBody = ClientBody;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        let lane = self.clone();
        Box::pin(async move {
            if lane.unreachable {
                return Err(refused_connection(request).await);
            }
            let (parts, body) = request.into_parts();
            let body = body.collect().await?.to_bytes();
            let answer = {
                let mut seen = lane.seen.lock().expect("lane log");
                seen.push(LaneRequest {
                    method: parts.method,
                    url: parts.uri.to_string(),
                    headers: parts.headers,
                    body,
                });
                lane.answers[seen.len().min(lane.answers.len()) - 1].clone()
            };
            let (status, content_type, body) = answer;
            Ok(Response::builder()
                .status(status)
                .header("content-type", content_type)
                .body(full_body(body.into()))
                .expect("scripted answer"))
        })
    }
}

/// The failure a real client reports for the request when nothing listens.
async fn refused_connection(request: Request<ClientBody>) -> ConnectError {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let (mut parts, body) = request.into_parts();
    parts.uri = format!("http://127.0.0.1:{port}{}", parts.uri.path())
        .parse()
        .expect("loopback uri");
    match HttpClient::plaintext()
        .send(Request::from_parts(parts, body))
        .await
    {
        Ok(_) => panic!("a closed port answered"),
        Err(error) => error,
    }
}

fn lane(world: &mut World, base: String, declared: &str) {
    world.base = base;
    declared.clone_into(&mut world.declared);
    ORGANIZATION.clone_into(&mut world.organization);
    world.answers = vec![ok()];
}

#[given(expr = "a public write transport for {string} whose caller also sets a session credential")]
fn with_session(world: &mut World, base: String) {
    lane(world, base, TRUSTED);
    world.caller_headers = [
        ("authorization", "Bearer session-bearer"),
        ("cookie", "session=s"),
        ("proxy-authorization", "Basic p"),
        ("x-csrf-token", "csrf"),
        ("brefwiz-relayed-credential", "relayed"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .into();
}

// A generated client over the transport is the Rust platform client: no registration stands
// between them, so every scenario already calls through one.
#[given(expr = "it is used through a platform client")]
fn through_a_platform_client(_world: &mut World) {}

#[given(expr = "the caller also sets the header {string} to {string}")]
fn with_header(world: &mut World, name: String, value: String) {
    world.caller_headers.push((name, value));
}

#[given(
    expr = "a public write transport for {string} whose caller chose the idempotency key {string}"
)]
fn choosing_a_key(world: &mut World, base: String, key: String) {
    lane(world, base, TRUSTED);
    world.chosen_key = key;
}

#[given(expr = "a public write transport for {string} whose caller names no organization")]
fn naming_no_organization(world: &mut World, base: String) {
    lane(world, base, TRUSTED);
    world.organization.clear();
}

#[given(
    expr = "a public write transport for {string} whose policy declares {string} as an ordinary write"
)]
fn ordinary_write(world: &mut World, base: String, method: String) {
    assert_eq!(method, "Join", "the contract calls one method");
    lane(world, base, "");
}

#[given(expr = "a public write transport for {string} whose policy declares schema version {int}")]
fn unknown_schema(world: &mut World, base: String, version: u64) {
    lane(world, base, TRUSTED);
    world.schema = Some(version);
}

#[given(expr = "a public write transport for {string} whose lane demands a proof the first time")]
fn demanding(world: &mut World, base: String) {
    lane(world, base, TRUSTED);
    world.answers = vec![demand(4), ok()];
}

// A third attempt would succeed, so a second retry cannot pass unnoticed.
#[given(
    expr = "a public write transport for {string} whose lane demands a proof the first two times"
)]
fn demanding_twice(world: &mut World, base: String) {
    lane(world, base, TRUSTED);
    world.answers = vec![demand(4), demand(4), ok()];
}

#[given(
    expr = "a public write transport for {string} whose lane demands a proof of {int} bits at unix time {int}"
)]
fn demanding_work(world: &mut World, base: String, bits: u32, at: u64) {
    assert_eq!(at, 600, "the scripted demands name unix time 600");
    lane(world, base, TRUSTED);
    world.answers = vec![demand(bits), ok()];
}

#[given(expr = "a public write transport for {string} whose public write is a token read")]
fn token_read(world: &mut World, base: String) {
    lane(world, base, TOKEN_READ);
}

#[given(
    expr = "a public write transport for {string} whose token read is demanded a proof the first time"
)]
fn demanding_token_read(world: &mut World, base: String) {
    lane(world, base, TOKEN_READ);
    world.answers = vec![demand(4), ok()];
}

#[given(expr = "a public write transport for {string} whose public write declares {int} bits")]
fn declaring_bits(world: &mut World, base: String, bits: u32) {
    let mut declared: serde_json::Value = serde_json::from_str(TRUSTED).expect("JSON");
    declared["difficultyBits"] = bits.into();
    lane(world, base, &declared.to_string());
}

#[given(
    expr = "a public write transport for {string} whose {string} public write declares no idempotency key"
)]
fn declaring_no_key(world: &mut World, base: String, kind: String) {
    let mut declared: serde_json::Value = serde_json::from_str(TRUSTED).expect("JSON");
    declared["kind"] = kind.into();
    declared
        .as_object_mut()
        .expect("an object")
        .remove("idempotencyKeyField");
    lane(world, base, &declared.to_string());
}

#[given(
    expr = "a public write transport for {string} whose policy also declares the token read {string}"
)]
fn beside_token_read(world: &mut World, base: String, method: String) {
    lane(world, base, TRUSTED);
    world.beside = vec![format!(
        r#"{{"rpc": "/pkg.v1.PublicService/{method}", "procedure": "unary", "publicWrite": {TOKEN_READ}}}"#
    )];
}

#[given(expr = "a public write transport for {string} whose lane refuses with {string}")]
fn refusing(world: &mut World, base: String, code: String) {
    lane(world, base, TRUSTED);
    world.answers = vec![refusal(&code)];
}

#[given(expr = "a public write transport for {string} whose public write names no organization")]
fn untrusted(world: &mut World, base: String) {
    let mut declared: serde_json::Value = serde_json::from_str(TRUSTED).expect("JSON");
    declared
        .as_object_mut()
        .expect("an object")
        .remove("orgField");
    lane(world, base, &declared.to_string());
}

#[given(expr = "a public write transport for {string} whose lane is unreachable")]
fn unreachable(world: &mut World, base: String) {
    lane(world, base, TRUSTED);
    world.unreachable = true;
}

/// What a generated client over the transport under test is built from.
struct Setup {
    lane: Lane,
    policy: String,
    origin: String,
    config: ClientConfig,
}

fn setup(world: &World) -> Setup {
    let public = match world.declared.as_str() {
        "" => String::new(),
        declared => format!(r#", "publicWrite": {declared}"#),
    };
    let mut methods = vec![format!(
        r#"{{"rpc": "{JOIN}", "procedure": "unary"{public}}}"#
    )];
    methods.extend(world.beside.iter().cloned());
    let schema = world.schema.unwrap_or(3);
    let policy = format!(
        r#"{{"schemaVersion": {schema}, "methods": [{}]}}"#,
        methods.join(",")
    );
    let base: http::Uri = world.base.parse().expect("base uri");
    let origin = format!(
        "https://{}",
        base.authority().expect("the base names a host")
    );
    Setup {
        lane: Lane {
            seen: world.sent.clone(),
            answers: world.answers.clone(),
            unreachable: world.unreachable,
        },
        policy,
        origin,
        config: world
            .caller_headers
            .iter()
            .fold(ClientConfig::new(base), |config, (name, value)| {
                config.with_default_header(name.as_str(), value.as_str())
            }),
    }
}

#[when(expr = "it calls {string}")]
async fn calls(world: &mut World, method: String) {
    assert_eq!(method, "Join", "the contract calls one method");
    let setup = setup(world);
    let policies = index_public_write_policy(&setup.policy).expect("policy schema");
    let client = ::api_bones_contract_rust::PublicServiceClient::new(
        PublicWriteTransport::new(setup.lane, policies, &setup.origin).expect("https origin"),
        setup.config,
    );
    let request = JoinRequest {
        organization: world.organization.clone(),
        idempotency_key: world.chosen_key.clone(),
        ..Default::default()
    };
    world.outcome = Some(
        ::api_bones_contract_rust::PublicServiceClient::join(&client, request)
            .await
            .map(drop),
    );
}

#[when("it builds the public write transport")]
fn builds(world: &mut World) {
    let setup = setup(world);
    world.schema_refusal = index_public_write_policy(&setup.policy).err();
}

#[then("the transport is refused for an unsupported schema")]
fn transport_refused(world: &mut World) {
    let found = "999".to_owned();
    assert_eq!(
        world.schema_refusal,
        Some(UnsupportedPolicySchema { found })
    );
}

#[then(expr = "the write request carries the header {string} set to {string}")]
fn carries_header(world: &mut World, name: String, value: String) {
    assert_eq!(first(world).headers[&name], value.as_str());
}

#[then(expr = "the write request carries no {string} header")]
fn without_one(world: &mut World, name: String) {
    assert!(!first(world).headers.contains_key(&name), "{name} was sent");
}

fn first(world: &World) -> LaneRequest {
    world.sent.lock().expect("lane log")[0].clone()
}

/// Field 2 of a request, where the policy declares the idempotency key.
fn key_in(body: &[u8]) -> Option<String> {
    let mut rest = body;
    while let [tag, length, tail @ ..] = rest {
        let (value, next) = tail.split_at(usize::from(*length));
        if *tag == 0x12 {
            return Some(String::from_utf8(value.to_vec()).expect("the key is UTF-8"));
        }
        rest = next;
    }
    None
}

fn key_of(body: &[u8]) -> String {
    key_in(body).expect("an idempotency key in the message")
}

#[then(expr = "the write request is a POST to {string}")]
fn posted(world: &mut World, url: String) {
    let sent = first(world);
    assert_eq!((sent.method, sent.url), (Method::POST, url));
}

#[then("the write request sends no credentials")]
fn no_credentials(world: &mut World) {
    let sent = first(world);
    for name in ["cookie", "proxy-authorization"] {
        assert!(!sent.headers.contains_key(name), "{name} was sent");
    }
}

#[then("the write request carries a proof of work")]
fn carries_proof(world: &mut World) {
    let sent = first(world);
    let proof = sent.headers["public-write-proof"]
        .to_str()
        .expect("an ASCII proof");
    let bucket: u64 = proof
        .split('.')
        .nth(1)
        .and_then(|bucket| bucket.parse().ok())
        .unwrap_or_else(|| panic!("{proof} names no bucket"));
    let key = key_of(&sent.body);
    let submission = Submission {
        rpc: JOIN,
        organization: ORGANIZATION,
        idempotency_key: &key,
    };
    // 4 bits is what `TRUSTED` declares.
    let expected = solve(submission, 4, bucket * BUCKET_SECONDS).expect("declared work");
    assert_eq!(proof, expected);
}

#[then("the write request carries no proof of work")]
fn carries_no_proof(world: &mut World) {
    assert!(!first(world).headers.contains_key("public-write-proof"));
}

#[then("the write request carries no idempotency key")]
fn carries_no_key(world: &mut World) {
    assert_eq!(key_in(&first(world).body), None);
}

#[then(expr = "the write request carries the idempotency key {string}")]
fn carries_key(world: &mut World, key: String) {
    assert_eq!(key_in(&first(world).body), Some(key));
}

#[then(expr = "the retried request carries the core's proof of {int} bits at unix time {int}")]
fn retried_with(world: &mut World, bits: u32, at: u64) {
    let retried = world.sent.lock().expect("lane log")[1].clone();
    let key = key_in(&retried.body).unwrap_or_default();
    let submission = Submission {
        rpc: JOIN,
        organization: ORGANIZATION,
        idempotency_key: &key,
    };
    let expected = solve(submission, bits, at).expect("work a lane may ask");
    assert_eq!(retried.headers["public-write-proof"], expected.as_str());
}

#[then(expr = "the lane saw the request {int} times with no idempotency key")]
fn no_key(world: &mut World, times: usize) {
    let sent = world.sent.lock().expect("lane log");
    assert_eq!(sent.len(), times);
    for request in sent.iter() {
        assert_eq!(key_in(&request.body), None);
    }
}

#[then(expr = "the write request carries no {string}, {string} or {string} header")]
fn without(world: &mut World, first_name: String, second: String, third: String) {
    let sent = first(world);
    for name in [first_name, second, third] {
        assert!(!sent.headers.contains_key(&name), "{name} was sent");
    }
}

#[then(expr = "the lane saw the request {int} times with one idempotency key")]
fn one_key(world: &mut World, times: usize) {
    let sent = world.sent.lock().expect("lane log");
    assert_eq!(sent.len(), times);
    let keys: std::collections::HashSet<String> =
        sent.iter().map(|request| key_of(&request.body)).collect();
    assert_eq!(keys.len(), 1);
    let key = keys.into_iter().next().expect("one key");
    assert!(
        key.len() == 22
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "{key}"
    );
}

#[then("the lane saw no request")]
fn nothing_sent(world: &mut World) {
    assert!(world.sent.lock().expect("lane log").is_empty());
}

#[then("the write call succeeded")]
fn succeeded(world: &mut World) {
    let Some(outcome) = &world.outcome else {
        panic!("no call was made");
    };
    assert!(outcome.is_ok(), "the call failed: {outcome:?}");
}

#[then(expr = "the write call failed with {string}")]
fn failed(world: &mut World, code: String) {
    let Some(Err(error)) = &world.outcome else {
        panic!("the call did not fail");
    };
    assert_eq!(error.code.as_str(), code);
}

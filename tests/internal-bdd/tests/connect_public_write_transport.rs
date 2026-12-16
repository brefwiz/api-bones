// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `features/connect_public_write_transport.feature`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use api_bones::connect::PublicWriteTransport;
use api_bones::connect::public_write::{Submission, index_public_write_policy, solve};
use brefwiz_cucumber_steps::TwoPass;
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport, full_body};
use cucumber::{World, given, then, when};
use http::{HeaderMap, Method, Request, Response};

#[derive(Clone)]
struct Sent {
    method: Method,
    path: String,
    headers: HeaderMap,
    body: Bytes,
}

type Scripted = (u16, Option<String>, String);

#[derive(Clone, Default)]
struct Lane {
    seen: Arc<Mutex<Vec<Sent>>>,
    answers: Arc<Mutex<VecDeque<Scripted>>>,
}

async fn collect<B: http_body::Body<Data = Bytes>>(body: B) -> Bytes
where
    B::Error: std::fmt::Debug,
{
    http_body_util::BodyExt::collect(body)
        .await
        .unwrap()
        .to_bytes()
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
            let (parts, body) = request.into_parts();
            let body = collect(body).await;
            lane.seen.lock().unwrap().push(Sent {
                method: parts.method,
                path: parts.uri.path().to_owned(),
                headers: parts.headers,
                body,
            });
            let (status, retry_after, answer) = lane
                .answers
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or((200, None, "{}".to_owned()));
            let mut response = Response::builder().status(status);
            if let Some(seconds) = retry_after {
                response = response.header("retry-after", seconds);
            }
            Ok(response.body(full_body(answer.into())).unwrap())
        })
    }
}

#[derive(Default, World)]
struct WriteWorld {
    lane: Lane,
    entries: Vec<String>,
    mount: String,
    answer: Option<Result<(u16, HeaderMap, Bytes), ConnectError>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(WriteWorld, refusals);

impl std::fmt::Debug for WriteWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteWorld").finish()
    }
}

impl WriteWorld {
    async fn call(
        &mut self,
        method: &str,
        content_type: &str,
        body: Vec<u8>,
        headers: &[(&str, &str)],
    ) {
        self.call_as(Method::POST, method, content_type, body, headers)
            .await;
    }

    async fn call_as(
        &mut self,
        verb: Method,
        method: &str,
        content_type: &str,
        body: Vec<u8>,
        headers: &[(&str, &str)],
    ) {
        let json = format!(
            r#"{{"schemaVersion": 3, "methods": [{}]}}"#,
            self.entries.join(",")
        );
        let transport = PublicWriteTransport::new(
            self.lane.clone(),
            index_public_write_policy(&json).unwrap(),
            "https://book.example",
        )
        .unwrap();
        let mut builder = Request::builder()
            .method(verb)
            .uri(format!("https://svc{}/pkg.v1.Svc/{method}", self.mount))
            .header("content-type", content_type);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(full_body(body.into())).unwrap();
        self.answer = Some(match transport.send(request).await {
            Ok(response) => {
                let (head, body) = response.into_parts();
                let body = http_body_util::BodyExt::collect(body).await;
                Ok((head.status.as_u16(), head.headers, body.unwrap().to_bytes()))
            }
            Err(error) => Err(error),
        });
    }

    fn sent(&self, number: usize) -> Sent {
        self.lane.seen.lock().unwrap()[number - 1].clone()
    }

    fn answered(&self) -> &(u16, HeaderMap, Bytes) {
        self.answer.as_ref().unwrap().as_ref().unwrap()
    }
}

/// `organization` is field 1 and `key` field 2 of the message under test.
fn message(encoding: &str, organization: &str, key: Option<&str>) -> (&'static str, Vec<u8>) {
    if encoding == "JSON" {
        let mut value = serde_json::json!({"orgId": organization});
        if let Some(key) = key {
            value["key"] = key.into();
        }
        return ("application/json", value.to_string().into_bytes());
    }
    let mut out = Vec::new();
    for (tag, text) in [(0x0a, Some(organization)), (0x12, key)] {
        if let Some(text) = text {
            out.push(tag);
            out.push(u8::try_from(text.len()).unwrap());
            out.extend_from_slice(text.as_bytes());
        }
    }
    ("application/proto", out)
}

fn key_of(sent: &Sent) -> String {
    if sent.headers["content-type"] == "application/json" {
        let value: serde_json::Value = serde_json::from_slice(&sent.body).unwrap();
        return value["key"].as_str().unwrap().to_owned();
    }
    let mut rest = &sent.body[..];
    while let [tag, length, tail @ ..] = rest {
        let (value, next) = tail.split_at(usize::from(*length));
        if *tag == 0x12 {
            return String::from_utf8(value.to_vec()).unwrap();
        }
        rest = next;
    }
    panic!("no idempotency key in the message")
}

fn proof_of(sent: &Sent) -> String {
    sent.headers["public-write-proof"]
        .to_str()
        .unwrap()
        .to_owned()
}

#[given(expr = "a policy declaring {string} as a {string} public write needing {int} bits")]
fn declare(world: &mut WriteWorld, method: String, kind: String, bits: u32) {
    let key = if kind == "TOKEN_READ" {
        ""
    } else {
        r#""idempotencyKeyField": {"name": "key", "jsonName": "key", "number": 2},"#
    };
    world.entries.push(format!(
        r#"{{"rpc": "/pkg.v1.Svc/{method}", "procedure": "unary", "publicWrite": {{"kind": "{kind}", {key}
        "orgField": {{"name": "org_id", "jsonName": "orgId", "number": 1}}, "difficultyBits": {bits}}}}}"#
    ));
}

#[given(expr = "the client is mounted at {string}")]
fn mounted(world: &mut WriteWorld, mount: String) {
    world.mount = mount;
}

#[given(expr = "the lane asks for a proof of {int} bits at time 600")]
fn demands(world: &mut WriteWorld, bits: u8) {
    // PublicWriteProofRequired { difficulty_bits, server_time_unix: 600 }, unpadded base64.
    let value = match bits {
        8 => "CAgQ2AQ",
        10 => "CAoQ2AQ",
        25 => "CBkQ2AQ",
        _ => panic!("no encoded demand for {bits} bits"),
    };
    let body = serde_json::json!({
        "code": "failed_precondition",
        "details": [{"type": "envelope.v1.PublicWriteProofRequired", "value": value}],
    });
    world
        .lane
        .answers
        .lock()
        .unwrap()
        .push_back((400, None, body.to_string()));
}

#[given(expr = "the lane refuses with status {int} and code {string}")]
fn refuses(world: &mut WriteWorld, status: u16, code: String) {
    let body = serde_json::json!({ "code": code }).to_string();
    world
        .lane
        .answers
        .lock()
        .unwrap()
        .push_back((status, None, body));
}

#[given(expr = "the lane refuses with status {int}, code {string} and retry-after {int}")]
fn refuses_for(world: &mut WriteWorld, status: u16, code: String, seconds: u32) {
    let body = serde_json::json!({ "code": code }).to_string();
    let answer = (status, Some(seconds.to_string()), body);
    world.lane.answers.lock().unwrap().push_back(answer);
}

#[when(regex = r#"^the client calls "(\w+)" for organization "(\w*)" as (protobuf|JSON)$"#)]
async fn calls(world: &mut WriteWorld, method: String, organization: String, encoding: String) {
    let (content_type, body) = message(&encoding, &organization, None);
    world.call(&method, content_type, body, &[]).await;
}

#[when(
    regex = r#"^the client calls "(\w+)" for organization "(\w*)" as (protobuf|JSON) with key "([^"]+)"$"#
)]
async fn calls_keyed(
    world: &mut WriteWorld,
    method: String,
    organization: String,
    encoding: String,
    key: String,
) {
    let (content_type, body) = message(&encoding, &organization, Some(&key));
    world.call(&method, content_type, body, &[]).await;
}

#[when(expr = "the client calls {string} with a bearer, a cookie and a proxy credential")]
async fn calls_credentialed(world: &mut WriteWorld, method: String) {
    let (content_type, body) = message("JSON", "acme", None);
    let headers = [
        ("authorization", "Bearer t"),
        ("cookie", "session=s"),
        ("proxy-authorization", "Basic p"),
    ];
    world.call(&method, content_type, body, &headers).await;
}

#[when(expr = "the client calls {string} as a {string} of {string}")]
async fn calls_as(world: &mut WriteWorld, method: String, verb: String, content_type: String) {
    let (_, body) = message("JSON", "acme", None);
    let verb = Method::from_bytes(verb.as_bytes()).unwrap();
    world.call_as(verb, &method, &content_type, body, &[]).await;
}

#[when(expr = "the client calls {string} with a body compressed as {string}")]
async fn calls_compressed(world: &mut WriteWorld, method: String, coding: String) {
    let (content_type, body) = message("JSON", "acme", None);
    let headers = [("content-encoding", coding.as_str())];
    world.call(&method, content_type, body, &headers).await;
}

#[given(expr = "the lane refuses with status {int} and a body of {int} bytes")]
fn refuses_at_length(world: &mut WriteWorld, status: u16, length: usize) {
    let answer = (status, None, " ".repeat(length));
    world.lane.answers.lock().unwrap().push_back(answer);
}

#[then(regex = r"^(\d+) requests? reached the lane$")]
fn reached(world: &mut WriteWorld, count: usize) {
    assert_eq!(world.lane.seen.lock().unwrap().len(), count);
}

#[then(expr = "request {int} is a POST to {string}")]
fn posted(world: &mut WriteWorld, number: usize, path: String) {
    let sent = world.sent(number);
    assert_eq!((sent.method, sent.path), (Method::POST, path));
}

#[then(expr = "request {int} carries a new idempotency key")]
fn new_key(world: &mut WriteWorld, number: usize) {
    let key = key_of(&world.sent(number));
    assert_eq!(key.len(), 22, "{key}");
    assert!(
        key.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
}

#[then(expr = "request {int} carries the idempotency key {string}")]
fn given_key(world: &mut WriteWorld, number: usize, key: String) {
    assert_eq!(key_of(&world.sent(number)), key);
}

#[then(expr = "request {int} carries the idempotency key of request {int}")]
fn same_key(world: &mut WriteWorld, number: usize, other: usize) {
    assert_eq!(key_of(&world.sent(number)), key_of(&world.sent(other)));
}

#[then(expr = "request {int} carries a proof of {int} bits for that key and organization {string}")]
fn proven(world: &mut WriteWorld, number: usize, bits: u32, organization: String) {
    let sent = world.sent(number);
    let proof = proof_of(&sent);
    let bucket: u64 = proof.split('.').nth(1).unwrap().parse().unwrap();
    let key = key_of(&sent);
    let submission = Submission {
        rpc: "/pkg.v1.Svc/Book",
        organization: &organization,
        idempotency_key: &key,
    };
    assert_eq!(solve(submission, bits, bucket * 300), Some(proof));
}

#[then(expr = "request {int} carries a proof of {int} bits in bucket {int}")]
fn proven_at(world: &mut WriteWorld, number: usize, bits: u32, bucket: u64) {
    let sent = world.sent(number);
    let key = key_of(&sent);
    let submission = Submission {
        rpc: "/pkg.v1.Svc/Book",
        organization: "acme",
        idempotency_key: &key,
    };
    assert_eq!(solve(submission, bits, bucket * 300), Some(proof_of(&sent)));
}

#[then(expr = "request {int} has no {string} header")]
fn without(world: &mut WriteWorld, number: usize, name: String) {
    assert!(!world.sent(number).headers.contains_key(&name));
}

#[then(expr = "request {int} has the {string} header {string}")]
fn with(world: &mut WriteWorld, number: usize, name: String, value: String) {
    assert_eq!(world.sent(number).headers[&name], value.as_str());
}

#[then(expr = "a transport for the origin {string} cannot be built")]
fn refused_origin(world: &mut WriteWorld, origin: String) {
    assert!(PublicWriteTransport::new(world.lane.clone(), Default::default(), &origin).is_err());
}

#[then(expr = "the call is answered with status {int}")]
fn answered_with(world: &mut WriteWorld, status: u16) {
    assert_eq!(world.answered().0, status);
}

#[then(expr = "the answer carries the detail {string}")]
fn detail(world: &mut WriteWorld, kind: String) {
    let value: serde_json::Value = serde_json::from_slice(&world.answered().2).unwrap();
    assert_eq!(value["details"][0]["type"], kind);
}

#[then(expr = "the answer has the {string} header {string}")]
fn answer_header(world: &mut WriteWorld, name: String, value: String) {
    assert_eq!(world.answered().1[&name], value.as_str());
}

#[then(expr = "the call is refused as {string}")]
fn refused(world: &mut WriteWorld, code: String) {
    let error = world.answer.as_ref().unwrap().as_ref().unwrap_err();
    assert_eq!(error.code.as_str(), code);
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/features/connect_public_write_transport.feature"
    )
    .to_owned();
    let two_pass = TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    };
    two_pass.run::<WriteWorld>(features).await;
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `features/connect_public_write_transport.feature`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use api_bones::connect::PublicWriteTransport;
use api_bones::connect::public_write::index_public_write_policy;
use brefwiz_cucumber_steps::TwoPass;
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport, full_body};
use cucumber::{World, given, then, when};
use http::{HeaderMap, Method, Request, Response};

#[derive(Clone)]
struct Sent {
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
    /// The request body the last keyed call wrote.
    written: Vec<u8>,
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

fn message(organization: &str) -> Vec<u8> {
    serde_json::json!({"orgId": organization})
        .to_string()
        .into_bytes()
}

fn key_of(sent: &Sent) -> String {
    let value: serde_json::Value = serde_json::from_slice(&sent.body).unwrap();
    value["key"].as_str().unwrap().to_owned()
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

#[given(expr = "the lane refuses with status {int}, code {string} and retry-after {int}")]
fn refuses_for(world: &mut WriteWorld, status: u16, code: String, seconds: u32) {
    let body = serde_json::json!({ "code": code }).to_string();
    let answer = (status, Some(seconds.to_string()), body);
    world.lane.answers.lock().unwrap().push_back(answer);
}

#[when(regex = r#"^the client calls "(\w+)" for organization "(\w*)" as JSON$"#)]
async fn calls(world: &mut WriteWorld, method: String, organization: String) {
    let body = message(&organization);
    world.call(&method, "application/json", body, &[]).await;
}

#[when(
    regex = r#"^the client calls "(\w+)" for organization "(\w+)" as JSON with the idempotency key "([\w-]+)"$"#
)]
async fn calls_keyed(world: &mut WriteWorld, method: String, organization: String, key: String) {
    // Spaced and ordered as no re-serialisation would write it.
    let body = format!(r#"{{ "orgId": "{organization}",  "key": "{key}" }}"#).into_bytes();
    world.written.clone_from(&body);
    world.call(&method, "application/json", body, &[]).await;
}

#[given(expr = "the lane refuses with status {int}, code {string} and no proof demand")]
fn refuses_without_demand(world: &mut WriteWorld, status: u16, code: String) {
    let body = serde_json::json!({ "code": code }).to_string();
    let answer = (status, None, body);
    world.lane.answers.lock().unwrap().push_back(answer);
}

#[then(expr = "request {int} has the body the caller wrote")]
fn body_as_written(world: &mut WriteWorld, number: usize) {
    assert_eq!(world.sent(number).body, world.written);
}

#[then(expr = "the answer has status {int} and code {string}")]
fn answer_refusal(world: &mut WriteWorld, status: u16, code: String) {
    let (found, _, body) = world.answered();
    let body: serde_json::Value = serde_json::from_slice(body).unwrap();
    assert_eq!(
        (*found, body["code"].as_str()),
        (status, Some(code.as_str()))
    );
}

#[when(expr = "the client calls {string} as a {string} of {string}")]
async fn calls_as(world: &mut WriteWorld, method: String, verb: String, content_type: String) {
    let body = message("acme");
    let verb = Method::from_bytes(verb.as_bytes()).unwrap();
    world.call_as(verb, &method, &content_type, body, &[]).await;
}

#[when(expr = "the client calls {string} with a body compressed as {string}")]
async fn calls_compressed(world: &mut WriteWorld, method: String, coding: String) {
    let headers = [("content-encoding", coding.as_str())];
    let body = message("acme");
    world
        .call(&method, "application/json", body, &headers)
        .await;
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

#[then(expr = "request {int} carries a new idempotency key")]
fn new_key(world: &mut WriteWorld, number: usize) {
    let key = key_of(&world.sent(number));
    assert_eq!(key.len(), 22, "{key}");
    assert!(
        key.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
}

#[then(expr = "request {int} has the {string} header {string}")]
fn with(world: &mut WriteWorld, number: usize, name: String, value: String) {
    assert_eq!(world.sent(number).headers[&name], value.as_str());
}

#[then(expr = "a transport for the origin {string} cannot be built")]
fn refused_origin(world: &mut WriteWorld, origin: String) {
    assert!(PublicWriteTransport::new(world.lane.clone(), Default::default(), &origin).is_err());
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

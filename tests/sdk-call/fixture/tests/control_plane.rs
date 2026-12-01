// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The control plane over HTTP: health, open a scenario, script and run ops,
//! close it, and the red a gate still holding a request gives on close.

use api_bones_sdk_call_fixture::Bound;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

type Http = Client<hyper_util::client::legacy::connect::HttpConnector, Full<Bytes>>;

async fn serve() -> (Http, String) {
    let bound = Bound::bind("127.0.0.1:0", "127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", bound.addr().unwrap());
    tokio::spawn(bound.serve());
    (Client::builder(TokioExecutor::new()).build_http(), base)
}

async fn send(http: &Http, method: Method, url: &str, body: Option<Value>) -> (u16, Value) {
    let request = Request::builder()
        .method(method)
        .uri(url)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(
            body.map(|b| b.to_string()).unwrap_or_default(),
        )))
        .unwrap();
    let response = http.request(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn begin(http: &Http, base: &str) -> String {
    let (status, opened) = send(
        http,
        Method::POST,
        &format!("{base}/scenario"),
        Some(json!({"slug": "control-plane", "program_sha256": "00"})),
    )
    .await;
    assert_eq!(status, 200);
    opened["token"].as_str().unwrap().to_owned()
}

/// Lists the numbers of the scenario `token` in a task of its own.
fn spawn_numbers_list(http: &Http, base: &str, token: &str) -> JoinHandle<(u16, Value)> {
    let http = http.clone();
    let url = format!("{base}/{token}/contract.v1.NumbersService/List");
    tokio::spawn(async move { send(&http, Method::POST, &url, Some(json!({}))).await })
}

#[tokio::test]
async fn health_answers_ok() {
    let (http, base) = serve().await;
    let (status, body) = send(&http, Method::GET, &format!("{base}/health"), None).await;
    assert_eq!(status, 200);
    assert_eq!(body, json!({"ok": true}));
}

#[tokio::test]
async fn scenario_runs_an_op_and_ends_green() {
    let (http, base) = serve().await;
    let (_, opened) = send(
        &http,
        Method::POST,
        &format!("{base}/scenario"),
        Some(json!({"slug": "control-plane", "program_sha256": "00"})),
    )
    .await;
    let token = opened["token"].as_str().unwrap();
    assert!(
        opened["base_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/{token}"))
    );
    assert!(opened["alt_base_url"].as_str().unwrap().contains(token));

    let (status, ran) = send(
        &http,
        Method::POST,
        &format!("{base}/op"),
        Some(json!({"token": token, "op": {"op": "widget", "id": "w1", "name": "Sprocket"}})),
    )
    .await;
    assert_eq!((status, ran), (200, json!({"ok": true})));

    let (status, ended) = send(
        &http,
        Method::POST,
        &format!("{base}/scenario/end"),
        Some(json!({"token": token})),
    )
    .await;
    assert_eq!((status, ended), (200, json!({"ok": true})));

    let (_, again) = send(
        &http,
        Method::POST,
        &format!("{base}/scenario/end"),
        Some(json!({"token": token})),
    )
    .await;
    assert_eq!(again["ok"], false);
}

#[tokio::test]
async fn op_on_an_unknown_token_is_red() {
    let (http, base) = serve().await;
    let (_, ran) = send(
        &http,
        Method::POST,
        &format!("{base}/op"),
        Some(json!({"token": "nope", "op": {"op": "mark"}})),
    )
    .await;
    assert_eq!(ran["ok"], false);
}

#[tokio::test]
async fn end_with_a_gate_still_held_is_red() {
    let (http, base) = serve().await;
    let token = begin(&http, &base).await;
    let (_, held) = send(
        &http,
        Method::POST,
        &format!("{base}/op"),
        Some(json!({"token": token, "op": {"op": "hold", "nth": 1}})),
    )
    .await;
    assert_eq!(held, json!({"ok": true}));

    let call = spawn_numbers_list(&http, &base, &token);
    let (_, awaited) = send(
        &http,
        Method::POST,
        &format!("{base}/op"),
        Some(json!({"token": token, "op": {"op": "await_held"}})),
    )
    .await;
    assert_eq!(awaited["ok"], true);

    let (status, ended) = send(
        &http,
        Method::POST,
        &format!("{base}/scenario/end"),
        Some(json!({"token": token})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(ended["ok"], false);
    assert!(ended["text"].as_str().unwrap().contains("still holds"));
    call.abort();
}

#[tokio::test]
async fn a_held_request_the_script_refuses_is_held_before_it_hears_the_refusal() {
    let (http, base) = serve().await;
    let token = begin(&http, &base).await;
    let op = |op: Value| {
        let (http, url) = (http.clone(), format!("{base}/op"));
        let body = json!({"token": token, "op": op});
        async move { send(&http, Method::POST, &url, Some(body)).await.1 }
    };
    assert_eq!(
        op(json!({"op": "hold", "nth": 1})).await,
        json!({"ok": true})
    );
    let refuse = json!({"op": "refuse", "service": "numbers", "first": 1, "kind": "unavailable"});
    assert_eq!(op(refuse).await, json!({"ok": true}));

    let call = spawn_numbers_list(&http, &base, &token);
    assert_eq!(op(json!({"op": "await_held"})).await["ok"], true);
    assert!(!call.is_finished());
    assert_eq!(op(json!({"op": "release"})).await, json!({"ok": true}));
    let (status, refused) = call.await.unwrap();
    assert_eq!(status, 503);
    assert_eq!(refused["code"], "unavailable");
}

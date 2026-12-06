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

/// Two fixtures run as two peers of the fleet: each counts the requests it
/// served itself, asked of its own control plane.
#[tokio::test]
async fn two_fixtures_count_the_requests_each_served() {
    let (http, right) = serve().await;
    let (_, wrong) = serve().await;
    let token = begin(&http, &right).await;
    let wrong_token = begin(&http, &wrong).await;
    let (_, scripted) = send(
        &http,
        Method::POST,
        &format!("{right}/op"),
        Some(json!({"token": token, "op": {"op": "widget", "id": "w1", "name": "Anvil", "kind": "tool"}})),
    )
    .await;
    assert_eq!(scripted, json!({"ok": true}));
    let (status, _) = send(
        &http,
        Method::POST,
        &format!("{right}/{token}/contract.v1.WidgetsService/GetWidget"),
        Some(json!({"id": "w1"})),
    )
    .await;
    assert_eq!(status, 200);

    for (base, token, served) in [(&right, &token, 1), (&wrong, &wrong_token, 0)] {
        let (_, counted) = send(
            &http,
            Method::POST,
            &format!("{base}/op"),
            Some(json!({"token": token, "op": {"op": "count", "eq": served, "method": "WidgetsService/GetWidget"}})),
        )
        .await;
        assert_eq!(counted, json!({"ok": true}), "{base} served {served}");
    }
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

async fn send_with(http: &Http, url: &str, cookie: Option<&str>) -> (u16, http::HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(url)
        .header("content-type", "application/json");
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    let request = builder.body(Full::new(Bytes::from("{}"))).unwrap();
    let response = http.request(request).await.unwrap();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn tokenless_open_session_sets_the_cookie_and_the_csrf_header() {
    let (http, base) = serve().await;
    let _token = begin(&http, &base).await;
    let (status, headers, body) = send_with(
        &http,
        &format!("{base}/contract.v1.SessionService/OpenSession"),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["session"], "s1");
    let cookie = headers.get("set-cookie").unwrap().to_str().unwrap();
    assert!(cookie.starts_with("bw_session=s1;"), "{cookie}");
    assert_eq!(headers.get("x-csrf-token").unwrap(), "csrf-s1");
}

#[tokio::test]
async fn tokenless_who_am_i_returns_the_session_of_the_cookie() {
    let (http, base) = serve().await;
    let _token = begin(&http, &base).await;
    let (status, headers, body) = send_with(
        &http,
        &format!("{base}/contract.v1.SessionService/WhoAmI"),
        Some("other=1; bw_session=s1"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["session"], "s1");
    assert_eq!(headers.get("x-csrf-token").unwrap(), "csrf-s1");
}

#[tokio::test]
async fn public_who_am_i_without_a_cookie_is_empty() {
    let (http, base) = serve().await;
    let _token = begin(&http, &base).await;
    let (status, headers, body) = send_with(
        &http,
        &format!("{base}/public/contract.v1.SessionService/WhoAmI"),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert!(body["session"].as_str().is_none_or(str::is_empty), "{body}");
    assert!(headers.get("x-csrf-token").is_none());
}

#[tokio::test]
async fn a_revoked_session_is_unauthenticated() {
    let (http, base) = serve().await;
    let token = begin(&http, &base).await;
    let (_, _, opened) = send_with(
        &http,
        &format!("{base}/contract.v1.SessionService/OpenSession"),
        None,
    )
    .await;
    let session = opened["session"].as_str().unwrap();
    let (status, ran) = send(
        &http,
        Method::POST,
        &format!("{base}/op"),
        Some(json!({"token": token, "op": {"op": "revoke_session", "session": session}})),
    )
    .await;
    assert_eq!((status, ran), (200, json!({"ok": true})));
    let (status, _, _) = send_with(
        &http,
        &format!("{base}/contract.v1.SessionService/WhoAmI"),
        Some(&format!("bw_session={session}")),
    )
    .await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn tokenless_call_with_no_open_scenario_is_not_found() {
    let (http, base) = serve().await;
    let (status, _, body) = send_with(
        &http,
        &format!("{base}/contract.v1.SessionService/WhoAmI"),
        None,
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(body["ok"], false);
}

async fn run_op(http: &Http, base: &str, token: &str, op: Value) -> Value {
    let url = format!("{base}/op");
    send(
        http,
        Method::POST,
        &url,
        Some(json!({"token": token, "op": op})),
    )
    .await
    .1
}

#[tokio::test]
async fn a_widget_answer_carries_the_scripted_baggage() {
    let (http, base) = serve().await;
    let token = begin(&http, &base).await;
    for op in [
        json!({"op": "widget", "id": "w1", "name": "Anvil"}),
        json!({"op": "answer_baggage", "baggage": "userId=alice"}),
    ] {
        assert_eq!(run_op(&http, &base, &token, op).await, json!({"ok": true}));
    }
    let url = format!("{base}/{token}/contract.v1.WidgetsService/GetWidget");
    let request = Request::post(url)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(json!({"id": "w1"}).to_string())))
        .unwrap();
    let response = http.request(request).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["baggage"], "userId=alice");
}

#[tokio::test]
async fn a_redirected_call_names_the_second_server_which_counts_connections() {
    let (http, base) = serve().await;
    let token = begin(&http, &base).await;
    let unstarted = run_op(&http, &base, &token, json!({"op": "second_count", "eq": 0})).await;
    assert_eq!(unstarted["ok"], false);
    let redirect = json!({"op": "redirect_to_second"});
    assert_eq!(
        run_op(&http, &base, &token, redirect).await,
        json!({"ok": true})
    );

    let path = "/contract.v1.WidgetsService/GetWidget";
    let request = Request::post(format!("{base}/{token}{path}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let response = http.request(request).await.unwrap();
    assert_eq!(response.status(), 307);
    let location = response.headers()["location"].to_str().unwrap();
    let second = location.strip_suffix(path).unwrap();
    let none = json!({"op": "second_count", "eq": 0});
    assert_eq!(
        run_op(&http, &base, &token, none.clone()).await,
        json!({"ok": true})
    );

    let _connection =
        std::net::TcpStream::connect(second.strip_prefix("http://").unwrap()).unwrap();
    assert_eq!(run_op(&http, &base, &token, none).await["ok"], false);
}

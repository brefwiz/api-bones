// SPDX-License-Identifier: MIT
//! The browser build, without `node-exchange`: what it refuses, and a raw call
//! over a host's own `fetch` against the real test server.

use api_bones_sdk::call::CallEnv;
use api_bones_sdk::call::raw::{BatchShape, MergeShape, RawClient, RawOptions, RawProtocol};
use api_bones_transport::HostFetch;
use bytes::Bytes;
use js_sys::{Function, Object, Reflect};
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;

#[path = "../../../api-bones-transport/tests/support/test_server.rs"]
mod test_server;

#[wasm_bindgen_test]
fn a_host_stating_an_identity_or_a_jar_is_refused() {
    for member in ["clientIdentity", "cookieJar"] {
        let host = Object::new();
        Reflect::set(&host, &JsValue::from_str(member), &Object::new()).expect("set");
        let error = CallEnv::from_host(host.into())
            .at("https://api.example.com")
            .map(drop)
            .expect_err(member);
        assert!(
            error.span_error().starts_with("failed_precondition"),
            "{member}: {error:?}"
        );
    }
}

/// Gets of one tick with a `fetch` each are sent alone, each by its own.
#[wasm_bindgen_test]
async fn gets_with_a_hosts_fetch_are_never_merged() {
    let client = RawClient::new(&CallEnv::anonymous(), &test_server::server()).expect("a client");
    // `CallEnvelope { service: "bones.test.v1.Fetch", method: "Delay",
    // idempotency: NO_SIDE_EFFECTS }`.
    let envelope = b"\x0a\x13bones.test.v1.Fetch\x12\x05Delay\x18\x01";
    let shape = MergeShape {
        request_id: 3,
        batch: BatchShape {
            request_elements: 1,
            response_results: 1,
            result_key: Some(1),
            result_item: 2,
            result_error: 3,
        },
        carried: Vec::new(),
    };
    let get = |id: &'static [u8], fetch: &Function| {
        let options = RawOptions {
            fetch: Some(HostFetch::new(fetch.clone())),
            ..RawOptions::default()
        };
        client.merged(
            envelope,
            envelope,
            Bytes::from_static(id),
            shape.clone(),
            options,
        )
    };
    let first = counting_fetch("globalThis.fetch(url, init)");
    let second = counting_fetch("globalThis.fetch(url, init)");
    // Field 3, the id the server does not read.
    let (a, b) =
        futures_util::future::join(get(b"\x1a\x01a", &first), get(b"\x1a\x01b", &second)).await;
    a.expect("answered");
    b.expect("answered");
    assert_eq!(calls_of(&first), Some(1.0));
    assert_eq!(calls_of(&second), Some(1.0));
}

/// gRPC-web over the Rust fetch path, sent by the host's own `fetch`.
#[wasm_bindgen_test]
async fn a_grpc_web_call_is_sent_with_the_hosts_fetch() {
    let counted = Function::new_no_args(
        "const own = (url, init) => { own.calls += 1; return globalThis.fetch(url, init); }; \
         own.calls = 0; return own;",
    )
    .call0(&JsValue::NULL)
    .expect("a fetch")
    .unchecked_into::<Function>();
    let client = RawClient::new(&CallEnv::anonymous(), &test_server::server()).expect("a client");
    // `CallEnvelope { service: "bones.test.v1.Fetch", method: "Delay" }`.
    let envelope = b"\x0a\x13bones.test.v1.Fetch\x12\x05Delay";
    let options = RawOptions {
        protocol: RawProtocol::GrpcWeb,
        fetch: Some(HostFetch::new(counted.clone())),
        ..RawOptions::default()
    };
    let answer = client
        .unary(envelope, Bytes::from_static(b"\x08\x01"), options)
        .await
        .expect("the server answers");
    assert!(answer.body.is_empty(), "no timeout was stated");
    let calls = Reflect::get(&counted, &JsValue::from_str("calls")).expect("calls");
    assert_eq!(calls.as_f64(), Some(1.0));
}

/// A host `fetch` that counts its calls and answers with `answer`, a JS
/// expression over `url` and `init`.
fn counting_fetch(answer: &str) -> Function {
    Function::new_no_args(&format!(
        "const own = (url, init) => {{ own.calls += 1; return {answer}; }}; \
         own.calls = 0; return own;"
    ))
    .call0(&JsValue::NULL)
    .expect("a fetch")
    .unchecked_into::<Function>()
}

fn calls_of(fetch: &Function) -> Option<f64> {
    Reflect::get(fetch, &JsValue::from_str("calls"))
        .expect("calls")
        .as_f64()
}

/// A hop's own answer states the headers that name the hop, and no other.
#[wasm_bindgen_test]
async fn a_non_connect_504_states_only_the_allowed_hop_headers() {
    let gateway = counting_fetch(
        "Promise.resolve(new Response('upstream timed out', { status: 504, headers: { \
         'content-type': 'text/plain', server: 'envoy', via: '1.1 edge', \
         'x-request-id': 'r-1', 'x-envoy-upstream-service-time': '3', \
         'x-internal-host': 'db-0', 'www-authenticate': 'Bearer' } }))",
    );
    let client = RawClient::new(&CallEnv::anonymous(), &test_server::server()).expect("a client");
    let options = RawOptions {
        fetch: Some(HostFetch::new(gateway)),
        ..RawOptions::default()
    };
    let error = client
        .unary(
            b"\x0a\x13bones.test.v1.Fetch\x12\x05Delay",
            Bytes::from_static(b"\x08\x01"),
            options,
        )
        .await
        .map(drop)
        .expect_err("the hop answers 504");
    let mut stated: Vec<(&str, &str)> = error
        .wire()
        .expect("the hop's facts")
        .hop_headers
        .iter()
        .map(|header| (header.name.as_str(), header.value.as_str()))
        .collect();
    stated.sort_unstable();
    assert_eq!(
        stated,
        [
            ("content-type", "text/plain"),
            ("server", "envoy"),
            ("via", "1.1 edge"),
            ("x-envoy-upstream-service-time", "3"),
            ("x-request-id", "r-1"),
        ]
    );
}

/// A registered JavaScript function is told of the retried attempt, and what it
/// throws stays out of the call.
#[wasm_bindgen_test]
async fn a_javascript_retry_observer_is_told_of_the_retried_attempt() {
    let observer = Function::new_no_args(
        "const own = (event) => { own.told.push(event); throw new Error('observer'); }; \
         own.told = []; return own;",
    )
    .call0(&JsValue::NULL)
    .expect("an observer")
    .unchecked_into::<Function>();
    let throttled_once = counting_fetch(
        "own.calls > 1 ? globalThis.fetch(url, init) : Promise.resolve(new Response( \
         '{\"code\":\"resource_exhausted\",\"message\":\"slow\"}', { status: 429, headers: { \
         'content-type': 'application/json', 'retry-after': '0' } }))",
    );
    let env = CallEnv::anonymous().with_js_retry_observer(observer.clone());
    let client = RawClient::new(&env, &test_server::server()).expect("a client");
    let options = RawOptions {
        fetch: Some(HostFetch::new(throttled_once.clone())),
        ..RawOptions::default()
    };
    client
        .unary(
            b"\x0a\x13bones.test.v1.Fetch\x12\x05Delay",
            Bytes::from_static(b"\x08\x01"),
            options,
        )
        .await
        .expect("the retry is answered");
    assert_eq!(calls_of(&throttled_once), Some(2.0));

    let told =
        js_sys::Array::from(&Reflect::get(&observer, &JsValue::from_str("told")).expect("told"));
    assert_eq!(told.length(), 1);
    let event = told.get(0);
    let member = |name: &str| Reflect::get(&event, &JsValue::from_str(name)).expect("a member");
    assert_eq!(
        member("method").as_string().as_deref(),
        Some("/bones.test.v1.Fetch/Delay")
    );
    assert_eq!(member("attempt").as_f64(), Some(1.0));
    assert_eq!(
        member("code").as_string().as_deref(),
        Some("resource_exhausted")
    );
    assert_eq!(member("message").as_string().as_deref(), Some("slow"));
    assert!(member("delayMs").as_f64().is_some_and(|delay| delay >= 0.0));
}

/// A browser build verifies no peer, so a credential that names its peers is
/// refused and nothing is sent.
#[wasm_bindgen_test]
async fn a_credential_naming_peers_is_refused_and_never_fetched() {
    // `CredentialPeers { declared: true, spiffe_ids: ["spiffe://a/b"] }`.
    let host = Function::new_no_args(
        "return { credential: () => new Uint8Array(), \
         credentialPeers: () => new Uint8Array([8, 1, 18, 12, \
         ...new TextEncoder().encode('spiffe://a/b')]) };",
    )
    .call0(&JsValue::NULL)
    .expect("a host");
    let fetch = counting_fetch("globalThis.fetch(url, init)");
    let options = RawOptions {
        fetch: Some(HostFetch::new(fetch.clone())),
        ..RawOptions::default()
    };
    let refused = match RawClient::new(&CallEnv::from_host(host), &test_server::server()) {
        Ok(client) => client
            .unary(
                b"\x0a\x13bones.test.v1.Fetch\x12\x05Delay",
                Bytes::from_static(b"\x08\x01"),
                options,
            )
            .await
            .map(drop),
        Err(error) => Err(error),
    };
    assert_eq!(refused.expect_err("refused").code, "PEER_SET_UNANCHORED");
    assert_eq!(calls_of(&fetch), Some(0.0));
}

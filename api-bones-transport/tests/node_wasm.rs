// SPDX-License-Identifier: MIT
//! The Node half of `HttpTransport::fetch()` on `wasm32`, run in Node by
//! `wasm-bindgen-test-runner` with the `node-exchange` feature.
//!
//! Every request goes through the host exchange slot
//! (`globalThis[Symbol.for("brefwiz.api-bones.node-exchange")]`). The tests
//! install a host in that slot that answers from a script and records what the
//! core asked of it: where it connects, with which TLS material, under which
//! owner and generation. The sockets themselves are the runtime's and are
//! exercised against real `node:http2` peers by the runtime's own suite and by
//! the sdk-call contract; here the subject is what the core decides.
//!
//! Native targets compile this file to nothing.

#![cfg(all(target_arch = "wasm32", feature = "node-exchange"))]

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones_rt::{NoRandomSource, fill_random, sleep};
use api_bones_transport::anchor::ServerAnchor;
use api_bones_transport::identity::{
    INSECURE_ANCHORED_PEER, INSECURE_IN_FLEET, PEER_ANCHOR_REFUSED, PEER_DESTINATION_REFUSED,
    PEER_IDENTITY_REFUSED, Refusal, UNUSABLE_ANCHOR, UNUSABLE_PEER_IDENTITY,
    WORKLOAD_IDENTITY_UNAVAILABLE,
};
use api_bones_transport::{
    ClientIdentity, ClientPresentation, CookieJar, HttpTransport, PeerPolicy,
};
use buffa_types::google::protobuf::StringValue;
use connectrpc::client::{CallOptions, ClientConfig, ClientTransport, call_unary, full_body};
use connectrpc::{ConnectError, ErrorCode, HasMessageView, Spec, StreamType};
use http::Uri;
use js_sys::{Function, Object, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;
use x509_parser::prelude::{FromDer as _, GeneralName, X509Certificate};

#[path = "support/tls_fixtures.rs"]
mod tls_fixtures;
use tls_fixtures::{CA_A, CA_B, LEAF_OF_A, client_pair, client_pair_of};
#[path = "support/path_fixtures.rs"]
mod path_fixtures;
use path_fixtures::{
    DECOY, LEAF_B, LEAF_INSIDE, LEAF_OK, LEAF_OUTSIDE, LEAF_P384, MID, ROOT, ROOT_P384,
};

const PROCEDURE: &str = "/bones.test.v1.Fetch/Read";

type Text = <StringValue as HasMessageView>::View<'static>;

/// The host the tests install: a recorder in the exchange slot that answers
/// every call with `responder`. The returned handle keeps the log (`seen`), the
/// knobs the responder reads (`state`) and `restore`, which puts the slot and
/// `SPIFFE_ENDPOINT_SOCKET` back.
const HOST: &str = r#"
const slot = Symbol.for("brefwiz.api-bones.node-exchange");
const previous = globalThis[slot];
const env = process.env;
const previousSocket = env.SPIFFE_ENDPOINT_SOCKET;
const seen = [];
const open = new Set();
const state = { stream: null, mode: "stream", outcome: "reset", chunks: "rotating" };

const varint = (n) => {
  const out = [];
  while (n >= 0x80) {
    out.push((n & 0x7f) | 0x80);
    n >>= 7;
  }
  out.push(n);
  return out;
};
const field = (number, bytes) => [(number << 3) | 2, ...varint(bytes.length), ...bytes];
const text = (value) => [...new TextEncoder().encode(value)];
const der = [0x30, 0x02, 1, 2];
const decode = (b64) => Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
const frame = (id) => {
  const bundle = state.bundle ? [...decode(state.bundle)] : der;
  const svid = [...field(1, text(id)), ...field(2, der), ...field(3, text("key")), ...field(4, bundle)];
  const message = field(1, svid);
  return new Uint8Array([0, 0, 0, (message.length >> 8) & 255, message.length & 255, ...message]);
};
const join = (a, b) => {
  const out = new Uint8Array(a.length + b.length);
  out.set(a, 0);
  out.set(b, a.length);
  return out;
};
const scripts = {
  compressed: () => [new Uint8Array([1, 0, 0, 0, 0])],
  oversize: () => [new Uint8Array([0, 0xff, 0xff, 0xff, 0xff])],
  unusable: () => [frame("spiffe://td/bff")],
  // The first SVID arrives split inside its payload, the second whole behind
  // the rest of the first: only the newest is the identity.
  rotating: () => {
    const first = frame("spiffe://old/svc/bff");
    return [first.slice(0, 8), join(first.slice(8), frame("spiffe://new/svc/bff"))];
  },
};
state.push = (id) => state.stream.enqueue(frame(id));
state.end = () => state.stream.close();

globalThis[slot] = (request) => {
  seen.push(request);
  if (!("unix" in request.connect)) open.add(request.owner);
  if ("unix" in request.connect) {
    if (state.mode === "refuse") return Promise.reject(new Error("the socket is gone"));
    if (state.mode === "503") return Promise.resolve({ status: 503, headers: [], body: null });
    const chunks = scripts[state.chunks]();
    return Promise.resolve({
      status: 200,
      headers: [["content-type", "application/grpc"]],
      body: new ReadableStream({
        start(controller) {
          state.stream = controller;
          for (const chunk of chunks) controller.enqueue(chunk);
        },
      }),
    });
  }
  switch (state.outcome) {
    case "peer-check": {
      state.refusal = request.peerAdmissible([new Uint8Array([1, 2, 3])]);
      return Promise.reject(new Error(String(state.refusal)));
    }
    case "empty-chain": {
      state.refusal = request.peerAdmissible([]);
      return Promise.reject(new Error(String(state.refusal)));
    }
    case "not-bytes": {
      state.refusal = request.peerAdmissible(["not DER"]);
      return Promise.reject(new Error(String(state.refusal)));
    }
    case "destination": {
      state.admitted = request.destinationAdmissible("10.1.2.3");
      state.refused = request.destinationAdmissible("127.0.0.1");
      return Promise.reject(new Error(String(state.refused)));
    }
    case "csrf":
      return Promise.resolve({
        status: 403,
        headers: [["set-cookie", "sid=abc"], ["set-cookie", "tab=1"], ["x-csrf-token", "t" + seen.length]],
        body: null,
      });
    case "unran-then-csrf":
      state.outcome = "csrf";
      return Promise.reject(Object.assign(new Error("refused stream"), { neverRan: true }));
    case "never-ran":
      return Promise.reject(Object.assign(new Error("refused stream"), { neverRan: true }));
    case "destination-code":
      return Promise.reject(Object.assign(new Error("refused"), { code: "PEER_DESTINATION_REFUSED" }));
    case "chain": {
      state.verdict = request.peerAdmissible(state.leaf.split(",").map(decode));
      return Promise.reject(Object.assign(new Error("closed"), { code: "ECONNRESET" }));
    }
    case "verify":
      return Promise.reject(Object.assign(new Error("chain"), { code: "UNABLE_TO_VERIFY_LEAF_SIGNATURE" }));
    case "abort":
      return Promise.reject(new DOMException("gone", "AbortError"));
    case "timeout":
      return Promise.reject(new DOMException("slow", "TimeoutError"));
    case "no-status":
      return Promise.resolve({ status: 0, headers: [], body: null });
    default:
      return Promise.reject(Object.assign(new Error("reset by peer"), { code: "ECONNRESET" }));
  }
};

globalThis[slot].release = (owner) => open.delete(owner);

return {
  state,
  open: () => open.size,
  take() {
    const taken = seen.splice(0).map((request) => ({
      connect: request.connect,
      owner: request.owner,
      generation: request.generation,
      method: request.method,
      path: request.path,
      bodyLength: request.body.length,
      check: request.peerAdmissible === null ? null : typeof request.peerAdmissible,
      destination:
        request.destinationAdmissible === null ? null : typeof request.destinationAdmissible,
      headers: request.headers,
    }));
    return JSON.stringify(taken);
  },
  restore() {
    if (previous === undefined) delete globalThis[slot];
    else globalThis[slot] = previous;
    if (previousSocket === undefined) delete env.SPIFFE_ENDPOINT_SOCKET;
    else env.SPIFFE_ENDPOINT_SOCKET = previousSocket;
  },
};
"#;

/// A call to a host that has no exchange: counts the calls `fetch` gets.
const FETCH_SPY: &str = r#"
const slot = Symbol.for("brefwiz.api-bones.node-exchange");
const previous = globalThis[slot];
delete globalThis[slot];
const original = globalThis.fetch;
let calls = 0;
globalThis.fetch = function () {
  calls += 1;
  return Promise.reject(new Error("fetch must not be called"));
};
return {
  calls: () => calls,
  restore() {
    globalThis.fetch = original;
    if (previous !== undefined) globalThis[slot] = previous;
  },
};
"#;

/// The installed host; dropping it puts the slot back.
struct Host {
    handle: JsValue,
}

impl Host {
    fn install() -> Self {
        let handle = Function::new_no_args(HOST)
            .call0(&JsValue::NULL)
            .expect("the host installs");
        Self { handle }
    }

    fn state(&self) -> JsValue {
        get(&self.handle, "state")
    }

    fn set(&self, key: &str, value: &str) {
        Reflect::set(
            &self.state(),
            &JsValue::from_str(key),
            &JsValue::from_str(value),
        )
        .expect("the host state is writable");
    }

    fn method(&self, target: &JsValue, name: &str) {
        let function: Function = get(target, name).unchecked_into();
        function.call0(target).expect("the host method runs");
    }

    /// The requests the core made since the last call.
    fn take(&self) -> Vec<JsValue> {
        let take: Function = get(&self.handle, "take").unchecked_into();
        let json = take
            .call0(&self.handle)
            .expect("the host lists its requests")
            .as_string()
            .expect("as JSON text");
        js_sys::Array::from(&js_sys::JSON::parse(&json).expect("JSON")).to_vec()
    }

    /// The owners that made a call and were not released.
    fn open_owners(&self) -> f64 {
        let open: Function = get(&self.handle, "open").unchecked_into();
        open.call0(&self.handle)
            .expect("the host counts its owners")
            .as_f64()
            .expect("a count")
    }

    fn end_stream(&self) {
        self.method(&self.state(), "end");
    }

    fn push(&self, id: &str) {
        let push: Function = get(&self.state(), "push").unchecked_into();
        push.call1(&self.state(), &JsValue::from_str(id))
            .expect("the SVID is delivered");
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let restore: Function = get(&self.handle, "restore").unchecked_into();
        restore
            .call0(&self.handle)
            .expect("the host restores the slot");
    }
}

/// Asserts the fetch spy saw no call, then puts the real fetch back.
fn assert_fetch_untouched_and_restore(spy: &JsValue) {
    let calls: Function = get(spy, "calls").unchecked_into();
    assert_eq!(calls.call0(spy).expect("calls").as_f64(), Some(0.0));
    let restore: Function = get(spy, "restore").unchecked_into();
    restore.call0(spy).expect("the spy restores fetch");
}

/// `value` followed down a dotted path.
fn get(value: &JsValue, path: &str) -> JsValue {
    path.split('.').fold(value.clone(), |at, key| {
        Reflect::get(&at, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
    })
}

fn set_socket(endpoint: Option<&str>) {
    let global: JsValue = js_sys::global().into();
    let env = get(&global, "process.env");
    match endpoint {
        Some(endpoint) => {
            Reflect::set(
                &env,
                &JsValue::from_str("SPIFFE_ENDPOINT_SOCKET"),
                &JsValue::from_str(endpoint),
            )
            .expect("the environment is writable");
        }
        None => {
            Reflect::delete_property(
                &env.unchecked_into::<Object>(),
                &JsValue::from_str("SPIFFE_ENDPOINT_SOCKET"),
            )
            .expect("the environment is writable");
        }
    }
}

/// One unary call to `base`.
async fn call(base: &str) -> Result<String, ConnectError> {
    call_over(&HttpTransport::fetch(), base, CallOptions::default()).await
}

/// One unary call to `base` over `transport`.
async fn call_over(
    transport: &HttpTransport,
    base: &str,
    options: CallOptions,
) -> Result<String, ConnectError> {
    let config = ClientConfig::new(base.parse::<Uri>().expect("the base URL is a URI"));
    let spec = Spec::client(PROCEDURE, StreamType::Unary);
    let request = StringValue {
        value: "hello".to_owned(),
        ..Default::default()
    };
    let response =
        call_unary::<_, StringValue, Text>(transport, &config, spec, request, options).await?;
    Ok(response.into_owned().value)
}

/// The platform code a refusal carries, and the emitter that stamped it.
fn stamped(error: &ConnectError) -> Option<(String, String)> {
    api_bones::connect::error_info(error).map(|info| (info.code, info.emitter))
}

#[track_caller]
fn assert_refused(error: &ConnectError, code: &str, class: ErrorCode) {
    assert_eq!(error.code, class, "{error}");
    assert_eq!(
        stamped(error),
        Some((code.to_owned(), "bones".to_owned())),
        "{error}"
    );
}

// ---------------------------------------------------------------------------
// Target::of and the public profile
// ---------------------------------------------------------------------------

#[wasm_bindgen_test]
async fn a_public_url_is_reached_with_its_scheme_default_port_and_literal_host() {
    let host = Host::install();
    host.set("outcome", "reset");
    for base in [
        "http://example.com",
        "https://example.com",
        "http://example.com:8080",
        "https://[::1]:8443",
        "https://127.0.0.1",
    ] {
        call(base).await.expect_err("the host resets the call");
    }
    let seen = host.take();
    assert_eq!(seen.len(), 5);
    let shape = |index: usize| {
        let request = &seen[index];
        (
            get(request, "connect.tcp.host").as_string(),
            get(request, "connect.tcp.port").as_f64(),
            get(request, "connect.tcp.servername").as_string(),
            js_sys::JSON::stringify(&get(request, "connect.tcp.tls"))
                .ok()
                .map(String::from),
            get(request, "generation").as_f64(),
            get(request, "check").is_null(),
            get(request, "path").as_string(),
        )
    };
    let public = |host: &str, port: f64, tls: &str| {
        (
            Some(host.to_owned()),
            Some(port),
            Some(host.to_owned()),
            Some(tls.to_owned()),
            Some(0.0),
            true,
            Some(PROCEDURE.to_owned()),
        )
    };
    let default_roots = r#"{"ca":null,"cert":null,"key":null}"#;
    assert_eq!(shape(0), public("example.com", 80.0, "null"));
    assert_eq!(shape(1), public("example.com", 443.0, default_roots));
    assert_eq!(shape(2), public("example.com", 8080.0, "null"));
    assert_eq!(shape(3), public("::1", 8443.0, default_roots));
    assert_eq!(shape(4), public("127.0.0.1", 443.0, default_roots));
}

#[wasm_bindgen_test]
async fn a_base_url_that_is_not_http_or_https_is_refused_before_the_host_is_called() {
    let host = Host::install();
    for base in ["ftp://example.com", "ws://example.com"] {
        let error = call(base).await.expect_err("refused");
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{base}: {error}");
    }
    let sent = host.take();
    assert!(sent.is_empty(), "{sent:?}");
}

#[wasm_bindgen_test]
async fn a_port_is_no_part_of_the_fleet_label_of_a_url() {
    let host = Host::install();
    let error = call("http://quorumauth-origin:8080")
        .await
        .expect_err("plain http to a workload");
    assert_refused(&error, INSECURE_IN_FLEET, ErrorCode::FailedPrecondition);
    assert!(
        error
            .to_string()
            .contains("quorumauth-origin is a workload of the fleet"),
        "{error}"
    );
    let sent = host.take();
    assert!(sent.is_empty(), "{sent:?}");
}

#[wasm_bindgen_test]
async fn a_host_without_the_slot_fails_the_call_and_never_falls_back_to_fetch() {
    let spy = Function::new_no_args(FETCH_SPY)
        .call0(&JsValue::NULL)
        .expect("the spy installs");
    for base in [
        "https://example.com",
        "https://billing.prod.svc",
        "http://billing",
    ] {
        let error = call(base).await.expect_err("no exchange");
        assert_eq!(error.code, ErrorCode::FailedPrecondition, "{base}: {error}");
        assert!(error.to_string().contains("exchange"), "{base}: {error}");
    }
    assert_fetch_untouched_and_restore(&spy);
}

#[wasm_bindgen_test]
async fn a_rejection_of_the_host_maps_to_its_connect_class() {
    let host = Host::install();
    for (outcome, class) in [
        ("abort", ErrorCode::Canceled),
        ("timeout", ErrorCode::Canceled),
        ("reset", ErrorCode::Unavailable),
    ] {
        host.set("outcome", outcome);
        let error = call("https://example.com").await.expect_err("rejected");
        assert_eq!(error.code, class, "{outcome}: {error}");
        // A public call is never a refused peer, whatever the host's code says.
        assert_eq!(stamped(&error), None, "{outcome}");
    }
    // A request the host says never ran is sent once more, and only once; any
    // other rejection is not sent again.
    for (outcome, sends) in [("never-ran", 2), ("reset", 1)] {
        host.set("outcome", outcome);
        host.take();
        let error = call("https://example.com").await.expect_err("rejected");
        assert_eq!(error.code, ErrorCode::Unavailable, "{outcome}: {error}");
        assert_eq!(host.take().len(), sends, "{outcome}");
    }
    // A chain verification failure on a public call is the host's own error.
    host.set("outcome", "verify");
    let error = call("https://example.com").await.expect_err("rejected");
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(stamped(&error), None);
    // A response with no valid status is internal.
    host.set("outcome", "no-status");
    host.take();
    let error = call("https://example.com")
        .await
        .expect_err("no status is internal");
    assert_eq!(error.code, ErrorCode::Internal, "{error}");
}

// ---------------------------------------------------------------------------
// The Workload API stream and the in-fleet profile
// ---------------------------------------------------------------------------

#[wasm_bindgen_test]
async fn an_in_fleet_call_is_made_with_the_workload_identity_or_refused() {
    let host = Host::install();
    host.set("outcome", "peer-check");

    // An in-fleet call over http is refused before anything is sent.
    let error = call("http://billing.prod.svc").await.expect_err("plain");
    assert_refused(&error, INSECURE_IN_FLEET, ErrorCode::FailedPrecondition);
    let sent = host.take();
    assert!(sent.is_empty(), "{sent:?}");

    // No socket, or one that is not a unix socket.
    set_socket(None);
    let error = call("https://billing.prod.svc")
        .await
        .expect_err("no socket");
    assert_refused(
        &error,
        WORKLOAD_IDENTITY_UNAVAILABLE,
        ErrorCode::Unavailable,
    );
    let sent = host.take();
    assert!(sent.is_empty(), "{sent:?}");
    set_socket(Some("tcp://127.0.0.1:8081"));
    let error = call("https://billing.prod.svc").await.expect_err("tcp");
    assert_refused(
        &error,
        WORKLOAD_IDENTITY_UNAVAILABLE,
        ErrorCode::Unavailable,
    );
    let sent = host.take();
    assert!(sent.is_empty(), "{sent:?}");

    // The Workload API stream fails: the socket cannot be reached, answers
    // with a status other than 200, sends a compressed frame, or announces a
    // frame larger than the reader accepts.
    set_socket(Some("unix:///run/spire/agent.sock"));
    host.set("mode", "refuse");
    let error = call("https://billing.prod.svc").await.expect_err("refuse");
    assert_refused(
        &error,
        WORKLOAD_IDENTITY_UNAVAILABLE,
        ErrorCode::Unavailable,
    );
    assert!(error.to_string().contains("the socket is gone"), "{error}");
    host.set("mode", "503");
    let error = call("https://billing.prod.svc").await.expect_err("503");
    assert_refused(
        &error,
        WORKLOAD_IDENTITY_UNAVAILABLE,
        ErrorCode::Unavailable,
    );
    assert!(error.to_string().contains("503"), "{error}");
    host.set("mode", "stream");
    for (script, needle) in [("compressed", "compressed"), ("oversize", "exceeds")] {
        host.set("chunks", script);
        let error = call("https://billing.prod.svc").await.expect_err(script);
        assert_refused(
            &error,
            WORKLOAD_IDENTITY_UNAVAILABLE,
            ErrorCode::Unavailable,
        );
        assert!(error.to_string().contains(needle), "{script}: {error}");
    }
    let streams = host.take();
    assert_eq!(streams.len(), 4, "each failure reopened the stream");
    let stream = &streams[0];
    assert_eq!(
        get(stream, "connect.unix").as_string().as_deref(),
        Some("/run/spire/agent.sock")
    );
    assert_eq!(get(stream, "generation").as_f64(), Some(0.0));
    assert_eq!(get(stream, "method").as_string().as_deref(), Some("POST"));
    assert_eq!(
        get(stream, "path").as_string().as_deref(),
        Some("/SpiffeWorkloadAPI/FetchX509SVID")
    );
    assert_eq!(get(stream, "bodyLength").as_f64(), Some(5.0));
    assert!(get(stream, "check").is_null());

    // An SVID that names no /svc/<workload> gives no peer.
    host.set("chunks", "unusable");
    let error = call("https://billing.prod.svc")
        .await
        .expect_err("unusable");
    assert_refused(
        &error,
        UNUSABLE_PEER_IDENTITY,
        ErrorCode::FailedPrecondition,
    );
    host.end_stream();
    sleep(Duration::from_millis(50)).await;
    host.take();

    // Two SVIDs arrive in one read, the first split across reads: the newest
    // is the identity, and the peer follows its prefix.
    host.set("chunks", "rotating");
    let error = call("https://billing.prod.svc").await.expect_err("peer");
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    assert!(
        error.to_string().contains("spiffe://new/svc/billing"),
        "{error}"
    );
    let first = host.take();
    let fleet = first.last().expect("the in-fleet request");
    let first_generation = get(fleet, "generation").as_f64().expect("generation");
    assert!(first_generation >= 1.0);
    assert_eq!(
        get(fleet, "connect.tcp.host").as_string().as_deref(),
        Some("billing.prod.svc")
    );
    assert_eq!(get(fleet, "connect.tcp.port").as_f64(), Some(443.0));
    assert_eq!(get(fleet, "check").as_string().as_deref(), Some("function"));
    for (member, begin) in [
        ("ca", "-----BEGIN CERTIFICATE-----"),
        ("cert", "-----BEGIN CERTIFICATE-----"),
        ("key", "-----BEGIN PRIVATE KEY-----"),
    ] {
        let pem = get(fleet, &format!("connect.tcp.tls.{member}"))
            .as_string()
            .expect("PEM");
        assert!(pem.starts_with(begin), "{member}");
    }
    let owner = get(fleet, "owner").as_string().expect("owner");
    assert_eq!(owner.len(), 32);
    assert!(
        owner.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{owner}"
    );
    let refusal = get(&host.state(), "refusal").as_string().expect("refusal");
    assert!(refusal.contains(PEER_IDENTITY_REFUSED), "{refusal}");
    assert!(
        refusal.contains("spiffe://new/svc/billing"),
        "the check expects the peer of the newest SVID: {refusal}"
    );

    // How a rejected in-fleet exchange maps: the peer check's refusal, a chain
    // verification failure, a chain the check cannot read and a host failure
    // that is neither.
    for outcome in ["peer-check", "empty-chain", "not-bytes", "verify"] {
        host.set("outcome", outcome);
        let error = call("https://billing.prod.svc").await.expect_err(outcome);
        assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    }
    host.set("outcome", "reset");
    let error = call("https://billing.prod.svc").await.expect_err("reset");
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(stamped(&error), None, "{error}");
    assert!(error.to_string().contains("reset by peer"), "{error}");
    host.set("outcome", "abort");
    let error = call("https://billing.prod.svc").await.expect_err("abort");
    assert_eq!(error.code, ErrorCode::Canceled);
    assert_eq!(stamped(&error), None);

    // The same identity serves every call, under one owner and one generation.
    let later = host.take();
    assert_eq!(later.len(), 6);
    for request in &later {
        assert_eq!(
            get(request, "owner").as_string().as_deref(),
            Some(owner.as_str())
        );
        assert_eq!(get(request, "generation").as_f64(), Some(first_generation));
    }

    // A new SVID is a new generation, and its trust domain is the peer's.
    host.push("spiffe://third/svc/bff");
    sleep(Duration::from_millis(50)).await;
    host.set("outcome", "peer-check");
    let error = call("https://billing.prod.svc").await.expect_err("peer");
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    assert!(
        error.to_string().contains("spiffe://third/svc/billing"),
        "{error}"
    );
    let rotated = host.take();
    assert_eq!(
        get(&rotated[0], "generation").as_f64(),
        Some(first_generation + 1.0)
    );
    assert_eq!(
        get(&rotated[0], "owner").as_string().as_deref(),
        Some(owner.as_str())
    );
    host.end_stream();
    sleep(Duration::from_millis(50)).await;
}

// ---------------------------------------------------------------------------
// A host with no secure random source
// ---------------------------------------------------------------------------

/// Takes `crypto` off the global object for as long as it lives and puts back
/// the property it found.
struct WithoutCrypto {
    global: JsValue,
    found: JsValue,
}

impl WithoutCrypto {
    fn take() -> Self {
        let global = js_sys::global();
        let found = Object::get_own_property_descriptor(&global, &JsValue::from_str("crypto"));
        let hidden = Object::new();
        Reflect::set(&hidden, &"value".into(), &JsValue::UNDEFINED).unwrap();
        Reflect::set(&hidden, &"configurable".into(), &JsValue::TRUE).unwrap();
        Object::define_property(&global, &JsValue::from_str("crypto"), &hidden);
        Self {
            global: global.into(),
            found: found.into(),
        }
    }
}

impl Drop for WithoutCrypto {
    fn drop(&mut self) {
        let global: &Object = self.global.unchecked_ref();
        if self.found.is_undefined() {
            Reflect::delete_property(global, &JsValue::from_str("crypto")).unwrap();
        } else {
            Object::define_property(
                global,
                &JsValue::from_str("crypto"),
                self.found.unchecked_ref(),
            );
        }
    }
}

#[wasm_bindgen_test]
fn a_host_that_loses_crypto_after_load_has_no_random_source() {
    let mut bytes = [0_u8; 16];
    assert_eq!(fill_random(&mut bytes), Ok(()));
    {
        let _lost = WithoutCrypto::take();
        assert_eq!(fill_random(&mut bytes), Err(NoRandomSource));
    }
    assert_eq!(
        fill_random(&mut bytes),
        Ok(()),
        "the source is read on every draw, not cached"
    );
}
// The anchored-peer profile
// ---------------------------------------------------------------------------

/// A leaf, as base64 DER, whose one URI subjectAltName is
/// `spiffe://prod/ns/a/svc/b` and whose basicConstraints say `CA:FALSE`.
const LEAF_OF_B_ID: &str = "MIIBeTCCAR+gAwIBAgIUQy2xAarYtmamPp6dn9P+etC/QjgwCgYIKoZIzj0EAwIw\
IDEeMBwGA1UEAwwVd2FzbS10ZXN0LXNwaWZmZS1sZWFmMCAXDTI2MTIwMzE2MzEz\
M1oYDzIxMjYxMTA5MTYzMTMzWjAgMR4wHAYDVQQDDBV3YXNtLXRlc3Qtc3BpZmZl\
LWxlYWYwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAS/eCLsbgE4mMMXH1V1vngh\
9EXDSFP512X3qOGrkbB3S8LN/Yt0QBHJC/3xQzgbJcOyxdX1gzE4IAblflkciIaB\
ozUwMzAMBgNVHRMBAf8EAjAAMCMGA1UdEQQcMBqGGHNwaWZmZTovL3Byb2QvbnMv\
YS9zdmMvYjAKBggqhkjOPQQDAgNIADBFAiEAq+/Q0Gj7Dy+nKthsRtFZEyBtVVUJ\
DKGqG9oB/CCT04gCICva7Cnwi05O4NJw/0XtBUVC+Vf9913pnjm+TnyGQodz";

fn anchored(pems: &[&str]) -> HttpTransport {
    let anchor = ServerAnchor::from_pem(pems.concat().as_bytes()).expect("a usable anchor");
    HttpTransport::anchored(&anchor)
}

fn text_of(value: &JsValue, path: &str) -> Option<String> {
    get(value, path).as_string()
}

#[wasm_bindgen_test]
async fn an_anchored_call_that_is_not_https_without_userinfo_is_refused_before_the_host_is_called()
{
    let host = Host::install();
    let transport = anchored(&[CA_A]);
    for base in ["http://peer.test", "https://user:secret@peer.test"] {
        let error = call_over(&transport, base, CallOptions::default())
            .await
            .expect_err("refused");
        assert_refused(
            &error,
            INSECURE_ANCHORED_PEER,
            ErrorCode::FailedPrecondition,
        );
    }
    assert!(host.take().is_empty());
}

#[wasm_bindgen_test]
async fn an_anchored_call_on_a_host_without_the_exchange_is_refused_and_never_falls_back_to_fetch()
{
    let spy = Function::new_no_args(FETCH_SPY)
        .call0(&JsValue::NULL)
        .expect("the spy installs");
    let error = call_over(
        &anchored(&[CA_A]),
        "https://peer.test",
        CallOptions::default(),
    )
    .await
    .expect_err("no exchange");
    assert_refused(&error, UNUSABLE_ANCHOR, ErrorCode::FailedPrecondition);
    assert_fetch_untouched_and_restore(&spy);
}

#[wasm_bindgen_test]
async fn an_anchored_call_hands_the_host_the_anchor_alone_and_a_changed_anchor_is_a_new_generation()
{
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://rotate.peer.test:4431";
    let with_credentials = CallOptions::default()
        .with_header("authorization", "opaque-test-value")
        .with_header("cookie", "opaque-test-value")
        .with_header("brefwiz-relayed-credential", "opaque-test-value")
        .with_header("x-trace", "kept");
    for pems in [&[CA_A][..], &[CA_A], &[CA_A, CA_B], &[CA_A]] {
        call_over(&anchored(pems), base, with_credentials.clone())
            .await
            .expect_err("the host resets the call");
    }
    let seen = host.take();
    assert_eq!(seen.len(), 4);
    let generation = |index: usize| {
        get(&seen[index], "generation")
            .as_f64()
            .expect("generation")
    };
    let first = generation(0);
    assert!(first >= 1.0, "an anchored peer is never generation 0");
    // The same anchor keeps its generation; a different one takes the next, and
    // returning to the first anchor is a change again.
    assert_eq!(generation(1), first);
    assert_eq!(generation(2), first + 1.0);
    assert_eq!(generation(3), first + 2.0);
    for (index, certificates) in [(0, 1), (2, 2)] {
        let ca = text_of(&seen[index], "connect.tcp.tls.ca").expect("the anchor");
        assert_eq!(ca.matches("BEGIN CERTIFICATE").count(), certificates);
        assert!(get(&seen[index], "connect.tcp.tls.cert").is_null());
        assert!(get(&seen[index], "connect.tcp.tls.key").is_null());
    }
    let request = &seen[0];
    assert_eq!(text_of(request, "check").as_deref(), Some("function"));
    assert_eq!(text_of(request, "destination").as_deref(), Some("function"));
    assert_eq!(
        text_of(request, "connect.tcp.servername").as_deref(),
        Some("rotate.peer.test")
    );
    let names: Vec<String> = js_sys::Array::from(&get(request, "headers"))
        .iter()
        .filter_map(|pair| js_sys::Array::from(&pair).get(0).as_string())
        .collect();
    for identifying in ["authorization", "cookie", "brefwiz-relayed-credential"] {
        assert!(
            !names.iter().any(|name| name == identifying),
            "{identifying} reached the host: {names:?}"
        );
    }
    assert!(names.iter().any(|name| name == "x-trace"), "{names:?}");
}

#[wasm_bindgen_test]
async fn an_anchored_calls_destination_check_refuses_loopback_and_admits_a_pod_address() {
    let host = Host::install();
    let transport = anchored(&[CA_A]);
    host.set("outcome", "destination");
    let error = call_over(&transport, "https://dest.peer.test", CallOptions::default())
        .await
        .expect_err("refused");
    assert_refused(
        &error,
        PEER_DESTINATION_REFUSED,
        ErrorCode::FailedPrecondition,
    );
    assert!(get(&host.state(), "admitted").is_undefined());
    assert!(get(&host.state(), "refused").is_string());
    // A host that raises the code itself is mapped the same way.
    host.set("outcome", "destination-code");
    let error = call_over(&transport, "https://dest.peer.test", CallOptions::default())
        .await
        .expect_err("refused");
    assert_refused(
        &error,
        PEER_DESTINATION_REFUSED,
        ErrorCode::FailedPrecondition,
    );
}

#[wasm_bindgen_test]
async fn an_anchored_calls_chain_check_names_the_url_host_and_a_failed_verification_is_a_refused_peer()
 {
    let host = Host::install();
    host.set("leaf", LEAF_OF_A);
    host.set("outcome", "chain");
    let transport = anchored(&[CA_A]);
    // The leaf names ok.peer.test: admitted there, refused under any other host.
    call_over(&transport, "https://ok.peer.test", CallOptions::default())
        .await
        .expect_err("the host resets the call");
    assert!(get(&host.state(), "verdict").is_undefined());
    let error = call_over(
        &transport,
        "https://other.peer.test",
        CallOptions::default(),
    )
    .await
    .expect_err("the host resets the call");
    assert!(get(&host.state(), "verdict").is_string());
    assert_refused(&error, PEER_ANCHOR_REFUSED, ErrorCode::Unavailable);
    for outcome in ["peer-check", "empty-chain", "not-bytes", "verify"] {
        host.set("outcome", outcome);
        let error = call_over(&transport, "https://ok.peer.test", CallOptions::default())
            .await
            .expect_err("refused");
        assert_refused(&error, PEER_ANCHOR_REFUSED, ErrorCode::Unavailable);
    }
    // Anything else the host raises is its own error, not a refused peer.
    host.set("outcome", "reset");
    let error = call_over(&transport, "https://ok.peer.test", CallOptions::default())
        .await
        .expect_err("reset");
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(stamped(&error), None);
}

#[wasm_bindgen_test]
async fn a_presented_identity_admits_any_one_expected_peer_id_and_refuses_a_leaf_with_none_of_them()
{
    let host = Host::install();
    host.set("leaf", LEAF_OF_B_ID);
    host.set("outcome", "chain");
    let presented = presentation();
    let expecting = |ids: &[&str]| {
        let identity = presented
            .identity()
            .clone()
            .expecting_peers(ids)
            .expect("SPIFFE IDs");
        HttpTransport::presenting(presented.anchor(), &identity)
    };
    let base = "https://peers.peer.test:4433";
    // The leaf presents the second expected ID: admitted, so what the host
    // raises afterwards is its own error.
    let transport = expecting(&["spiffe://prod/ns/a/svc/a", "spiffe://prod/ns/a/svc/b"]);
    let error = call_over(&transport, base, CallOptions::default())
        .await
        .expect_err("the host resets the call");
    assert!(get(&host.state(), "verdict").is_undefined());
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(stamped(&error), None);
    let transport = expecting(&["spiffe://prod/ns/a/svc/a", "spiffe://prod/ns/a/svc/c"]);
    let error = call_over(&transport, base, CallOptions::default())
        .await
        .expect_err("refused");
    let verdict = get(&host.state(), "verdict")
        .as_string()
        .expect("the check refused");
    assert!(verdict.contains(PEER_IDENTITY_REFUSED), "{verdict}");
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
}

// ---------------------------------------------------------------------------
// A peer policy
// ---------------------------------------------------------------------------

/// The SPIFFE ID `LEAF_B` presents.
const ID_OF_B: &str = "spiffe://prod/ns/a/svc/b";

/// A policy with fixed answers that records what it was asked.
struct Fixed {
    accepted: Result<Vec<&'static str>, Refusal>,
    chain: Result<(), Refusal>,
    /// The caller's own SPIFFE ID of each `accepted` question.
    owns: Mutex<Vec<Option<String>>>,
    /// Each chain asked about.
    chains: Mutex<Vec<Vec<Vec<u8>>>>,
}

impl Fixed {
    fn new(accepted: Result<Vec<&'static str>, Refusal>, chain: Result<(), Refusal>) -> Arc<Self> {
        Arc::new(Self {
            accepted,
            chain,
            owns: Mutex::default(),
            chains: Mutex::default(),
        })
    }

    fn accepting(id: &'static str) -> Arc<Self> {
        Self::new(Ok(vec![id]), Ok(()))
    }

    fn owns(&self) -> Vec<Option<String>> {
        self.owns.lock().expect("unpoisoned").clone()
    }

    fn chains(&self) -> Vec<usize> {
        let chains = self.chains.lock().expect("unpoisoned");
        chains.iter().map(Vec::len).collect()
    }
}

impl PeerPolicy for Fixed {
    fn accepted(&self, own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        self.owns
            .lock()
            .expect("unpoisoned")
            .push(own.map(str::to_owned));
        self.accepted
            .clone()
            .map(|ids| ids.into_iter().map(str::to_owned).collect())
    }

    fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal> {
        self.chains.lock().expect("unpoisoned").push(chain.to_vec());
        self.chain
    }
}

/// The PEM of [`ROOT`].
fn root_pem() -> String {
    format!("-----BEGIN CERTIFICATE-----\n{ROOT}\n-----END CERTIFICATE-----\n")
}

fn root_anchor() -> ServerAnchor {
    ServerAnchor::from_pem(root_pem().as_bytes()).expect("a usable anchor")
}

fn shared(policy: &Arc<Fixed>) -> Arc<dyn PeerPolicy> {
    policy.clone()
}

fn policed(policy: &Arc<Fixed>) -> HttpTransport {
    HttpTransport::anchored_with(&root_anchor(), shared(policy))
}

/// One call to `base` over `transport` that the host or a check fails.
async fn failed_over(transport: &HttpTransport, base: &str) -> ConnectError {
    call_over(transport, base, CallOptions::default())
        .await
        .expect_err("the call fails")
}

/// The peer check admitted: what the host raised afterwards is its own error.
#[track_caller]
fn assert_admitted(host: &Host, error: &ConnectError) {
    assert!(get(&host.state(), "verdict").is_undefined(), "{error}");
    assert_eq!(error.code, ErrorCode::Unavailable, "{error}");
    assert_eq!(stamped(error), None, "{error}");
}

#[wasm_bindgen_test]
async fn a_policy_admits_an_accepted_spiffe_id_in_place_of_the_host_name() {
    let host = Host::install();
    host.set("leaf", LEAF_B);
    host.set("outcome", "chain");
    let policy = Fixed::accepting(ID_OF_B);
    let error = failed_over(&policed(&policy), "https://policy.peer.test").await;
    assert_admitted(&host, &error);
    assert_eq!(policy.owns(), [None]);
    assert_eq!(policy.chains(), [2]);
}

#[wasm_bindgen_test]
async fn a_policy_refuses_another_spiffe_id_and_an_empty_set_refuses_a_named_host() {
    let host = Host::install();
    host.set("outcome", "chain");
    for (leaf, base, accepted) in [
        (
            LEAF_B,
            "https://policy.peer.test",
            vec!["spiffe://prod/ns/a/svc/other"],
        ),
        (LEAF_B, "https://policy.peer.test", vec![]),
        // The leaf names this host: an empty set refuses it all the same.
        (LEAF_OK, "https://ok.peer.test", vec![]),
    ] {
        host.set("leaf", leaf);
        let policy = Fixed::new(Ok(accepted), Ok(()));
        let error = failed_over(&policed(&policy), base).await;
        assert!(get(&host.state(), "verdict").is_string());
        assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
        assert!(policy.chains().is_empty());
    }
}

#[wasm_bindgen_test]
async fn the_refusal_of_a_policy_is_the_refusal_of_the_call() {
    let host = Host::install();
    host.set("leaf", LEAF_B);
    host.set("outcome", "chain");
    for policy in [
        Fixed::new(Err(Refusal::UnusablePeerIdentity), Ok(())),
        Fixed::new(Ok(vec![ID_OF_B]), Err(Refusal::UnusablePeerIdentity)),
    ] {
        let error = failed_over(&policed(&policy), "https://policy.peer.test").await;
        assert!(get(&host.state(), "verdict").is_string());
        assert_refused(
            &error,
            UNUSABLE_PEER_IDENTITY,
            ErrorCode::FailedPrecondition,
        );
    }
}

#[wasm_bindgen_test]
async fn a_policy_cannot_admit_what_the_transport_refuses() {
    let host = Host::install();
    let policy = Fixed::accepting(ID_OF_B);
    let transport = policed(&policy);
    let base = "https://policy.peer.test";
    host.set("outcome", "verify");
    let error = failed_over(&transport, base).await;
    assert_refused(&error, PEER_ANCHOR_REFUSED, ErrorCode::Unavailable);
    host.set("outcome", "destination");
    let error = failed_over(&transport, base).await;
    assert_refused(
        &error,
        PEER_DESTINATION_REFUSED,
        ErrorCode::FailedPrecondition,
    );
    for outcome in ["empty-chain", "not-bytes"] {
        host.set("outcome", outcome);
        let error = failed_over(&transport, base).await;
        assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    }
    let error = failed_over(&transport, "http://policy.peer.test").await;
    assert_refused(
        &error,
        INSECURE_ANCHORED_PEER,
        ErrorCode::FailedPrecondition,
    );
    assert!(policy.chains().is_empty());
}

#[wasm_bindgen_test]
async fn a_policy_is_required_beside_the_expected_ids_and_told_the_callers_own_id() {
    let host = Host::install();
    host.set("leaf", LEAF_B);
    host.set("outcome", "chain");
    let [chain, key] = client_pair_of(LEAF_B);
    let identity = ClientIdentity::from_pem(chain.as_bytes(), key.as_bytes()).expect("usable");
    let expecting = identity
        .clone()
        .expecting_peers(&["spiffe://prod/ns/a/svc/other"])
        .expect("a SPIFFE ID");
    let policy = Fixed::accepting(ID_OF_B);
    let presenting = |identity: &ClientIdentity| {
        HttpTransport::presenting_with(&root_anchor(), identity, shared(&policy))
    };
    let base = "https://policy.peer.test";
    let error = failed_over(&presenting(&expecting), base).await;
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    assert!(policy.owns().is_empty());
    let error = failed_over(&presenting(&identity), base).await;
    assert_admitted(&host, &error);
    assert_eq!(policy.owns(), [Some(ID_OF_B.to_owned())]);
}

#[wasm_bindgen_test]
async fn rebuilding_a_policed_transport_leaves_no_owner_behind() {
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://release.peer.test";
    let policy = Fixed::accepting(ID_OF_B);
    let kept = policed(&policy);
    failed_over(&kept.clone(), base).await;
    for _ in 0..8 {
        let transport = policed(&policy);
        let clone = transport.clone();
        failed_over(&transport, base).await;
        drop(transport);
        // A clone still holds the owner.
        assert_eq!(host.open_owners(), 2.0);
        drop(clone);
        assert_eq!(host.open_owners(), 1.0);
    }
    drop(kept);
    assert_eq!(host.open_owners(), 0.0);
}

#[wasm_bindgen_test]
async fn the_calls_of_a_policed_transport_share_a_session_with_no_other_transport() {
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://pool.peer.test";
    let policy = Fixed::accepting(ID_OF_B);
    let (one, other) = (policed(&policy), policed(&policy));
    for transport in [
        &anchored(&[&root_pem()]),
        &one,
        &one.clone(),
        &other,
        &anchored(&[&root_pem()]),
    ] {
        failed_over(transport, base).await;
    }
    let seen = host.take();
    let owners: Vec<String> = seen
        .iter()
        .map(|request| text_of(request, "owner").expect("an owner"))
        .collect();
    assert_eq!(owners.len(), 5);
    assert_eq!(owners[0], owners[4]);
    assert_eq!(owners[1], owners[2]);
    assert_ne!(owners[1], owners[3]);
    for owner in &owners[1..4] {
        assert!(owner.starts_with(&format!("{}/p", owners[0])), "{owners:?}");
    }
}

#[wasm_bindgen_test]
async fn a_request_presentation_never_takes_the_policy_off_a_transport() {
    let host = Host::install();
    host.set("leaf", LEAF_B);
    host.set("outcome", "chain");
    let base = "https://policy.peer.test";
    let root = root_pem();
    let (own, another) = (presentation_to(&root), presentation_to(&root));
    let policy = Fixed::new(Ok(vec![]), Ok(()));
    let anchor_only = HttpTransport::anchored_with(own.anchor(), shared(&policy));
    let presenting = HttpTransport::presenting_with(own.anchor(), own.identity(), shared(&policy));
    let mismatched = [(&anchor_only, &own), (&presenting, &another)];
    refuses_before_sending(&host, base, &mismatched).await;
    let error = refusal_over(&presenting, base, &own).await;
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    assert_eq!(policy.owns(), [None]);
}

/// Opens the Workload API stream of the next in-fleet call on `host`, which
/// answers each call by showing the peer check `LEAF_B`.
fn workload_showing_b(host: &Host) {
    set_socket(Some("unix:///run/spire/agent.sock"));
    host.set("leaf", LEAF_B);
    host.set("bundle", ROOT);
    host.set("outcome", "chain");
}

/// Ends the stream, so the next test starts with no identity.
async fn end_workload(host: &Host) {
    host.end_stream();
    sleep(Duration::from_millis(50)).await;
}

const FLEET: &str = "https://billing.prod.svc";

#[wasm_bindgen_test]
async fn an_ambient_policy_stands_in_place_of_the_url_label_and_is_asked_with_each_identity() {
    let host = Host::install();
    workload_showing_b(&host);
    let policy = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::ambient_with(shared(&policy));
    // The leaf names `svc/b`, not the workload the URL label names.
    let error = failed_over(&transport, FLEET).await;
    assert_admitted(&host, &error);
    host.push("spiffe://third/svc/bff");
    sleep(Duration::from_millis(50)).await;
    let error = failed_over(&transport, FLEET).await;
    assert_admitted(&host, &error);
    assert_eq!(
        policy.owns(),
        [
            Some("spiffe://new/svc/bff".to_owned()),
            Some("spiffe://third/svc/bff".to_owned()),
        ]
    );
    let calls: Vec<JsValue> = host
        .take()
        .into_iter()
        .filter(|request| text_of(request, "check").is_some())
        .collect();
    assert_eq!(calls.len(), 2);
    let generation = |request: &JsValue| get(request, "generation").as_f64().expect("generation");
    assert_eq!(generation(&calls[1]), generation(&calls[0]) + 1.0);
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn an_ambient_policy_only_adds_refusals() {
    let host = Host::install();
    workload_showing_b(&host);
    let refused = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::ambient_with(shared(&refused));

    // Nothing the policy is not asked about is dialed.
    let error = failed_over(&transport, "https://api.example.com").await;
    assert_refused(
        &error,
        PEER_DESTINATION_REFUSED,
        ErrorCode::FailedPrecondition,
    );
    let error = failed_over(&transport, "http://billing.prod.svc").await;
    assert_refused(&error, INSECURE_IN_FLEET, ErrorCode::FailedPrecondition);
    let presenting = http::Request::post(format!("{FLEET}{PROCEDURE}"))
        .extension(presentation())
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    let error = transport.send(presenting).await.err().expect("refused");
    assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
    assert!(host.take().is_empty());

    // A chain the host does not verify or the core cannot read.
    for outcome in ["verify", "empty-chain", "not-bytes"] {
        host.set("outcome", outcome);
        let error = failed_over(&transport, FLEET).await;
        assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    }
    assert!(refused.chains().is_empty());

    // Another ID, and an empty set.
    host.set("outcome", "chain");
    for accepted in [vec!["spiffe://prod/ns/a/svc/other"], vec![]] {
        let policy = Fixed::new(Ok(accepted), Ok(()));
        let transport = HttpTransport::ambient_with(shared(&policy));
        let error = failed_over(&transport, FLEET).await;
        assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
        assert!(policy.chains().is_empty());
    }
    for policy in [
        Fixed::new(Err(Refusal::UnusablePeerIdentity), Ok(())),
        Fixed::new(Ok(vec![ID_OF_B]), Err(Refusal::UnusablePeerIdentity)),
    ] {
        let transport = HttpTransport::ambient_with(shared(&policy));
        let error = failed_over(&transport, FLEET).await;
        assert_refused(
            &error,
            UNUSABLE_PEER_IDENTITY,
            ErrorCode::FailedPrecondition,
        );
    }
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn rebuilding_an_ambient_transport_leaves_no_owner_behind() {
    let host = Host::install();
    workload_showing_b(&host);
    host.set("outcome", "reset");
    let policy = Fixed::accepting(ID_OF_B);
    for _ in 0..8 {
        let transport = HttpTransport::ambient_with(shared(&policy));
        failed_over(&transport, FLEET).await;
        assert_eq!(host.open_owners(), 1.0);
        drop(transport);
        assert_eq!(host.open_owners(), 0.0);
    }
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn the_calls_of_an_ambient_policy_share_a_session_with_no_other_transport() {
    let host = Host::install();
    workload_showing_b(&host);
    host.set("outcome", "reset");
    let policy = Fixed::accepting(ID_OF_B);
    let one = HttpTransport::ambient_with(shared(&policy));
    let other = HttpTransport::ambient_with(shared(&policy));
    for transport in [&HttpTransport::fetch(), &one, &one.clone(), &other] {
        failed_over(transport, FLEET).await;
    }
    let owners: Vec<String> = host
        .take()
        .iter()
        .filter(|request| text_of(request, "check").is_some())
        .map(|request| text_of(request, "owner").expect("an owner"))
        .collect();
    assert_eq!(owners.len(), 4);
    assert_eq!(owners[1], owners[2]);
    assert_ne!(owners[1], owners[3]);
    for owner in &owners[1..] {
        assert!(owner.starts_with(&format!("{}/p", owners[0])), "{owners:?}");
    }
    end_workload(&host).await;
}

// ---------------------------------------------------------------------------
// The path a policy is shown
// ---------------------------------------------------------------------------

fn der(b64: &str) -> Vec<u8> {
    let atob: Function = get(&js_sys::global().into(), "atob").unchecked_into();
    let binary = atob
        .call1(&JsValue::NULL, &JsValue::from_str(b64))
        .expect("base64")
        .as_string()
        .expect("a binary string");
    binary
        .chars()
        .map(|c| u8::try_from(u32::from(c)).expect("a byte"))
        .collect()
}

/// A rule of scope: every certificate above the leaf that names a SPIFFE ID
/// must cover the leaf's. It records each chain it is asked about.
#[derive(Default)]
struct Scoped {
    chains: Mutex<Vec<Vec<Vec<u8>>>>,
}

fn uris(der: &[u8]) -> Vec<String> {
    let (_, cert) = X509Certificate::from_der(der).expect("certificate");
    let names = cert.subject_alternative_name().expect("one extension");
    names
        .into_iter()
        .flat_map(|names| &names.value.general_names)
        .filter_map(|name| match name {
            GeneralName::URI(uri) => Some((*uri).to_owned()),
            _ => None,
        })
        .collect()
}

impl PeerPolicy for Scoped {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(["spiffe://td/o/A/w", "spiffe://td/o/B/w"]
            .map(str::to_owned)
            .into())
    }

    fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal> {
        self.chains.lock().expect("unpoisoned").push(chain.to_vec());
        let leaf = uris(&chain[0]);
        let covered = chain[1..]
            .iter()
            .flat_map(|der| uris(der))
            .all(|scope| leaf.iter().all(|id| id.starts_with(&format!("{scope}/"))));
        if covered {
            Ok(())
        } else {
            Err(Refusal::PeerIdentityRefused)
        }
    }
}

/// Shows the peer check of a transport under a scope rule each presented chain
/// of the contract, and holds the rule to the proven path alone.
async fn shows_only_the_proven_path(
    host: &Host,
    base: &str,
    transport: impl Fn(Arc<dyn PeerPolicy>) -> HttpTransport,
) {
    let proven = |leaf: &str| vec![der(leaf), der(MID), der(ROOT)];
    for (presented, asked, admitted) in [
        (
            vec![LEAF_OUTSIDE, DECOY, MID, ROOT],
            Some(LEAF_OUTSIDE),
            false,
        ),
        (vec![LEAF_INSIDE, DECOY, MID, ROOT], Some(LEAF_INSIDE), true),
        (vec![LEAF_OUTSIDE, DECOY], None, false),
    ] {
        host.set("leaf", &presented.join(","));
        let policy = Arc::new(Scoped::default());
        let error = failed_over(&transport(policy.clone()), base).await;
        if admitted {
            assert_admitted(host, &error);
        } else {
            let verdict = get(&host.state(), "verdict")
                .as_string()
                .expect("the check refused");
            assert!(verdict.contains(PEER_IDENTITY_REFUSED), "{verdict}");
            assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
        }
        let expected: Vec<_> = asked.map(proven).into_iter().collect();
        assert_eq!(*policy.chains.lock().expect("unpoisoned"), expected);
    }
}

#[wasm_bindgen_test]
async fn an_anchored_policy_is_shown_only_the_proven_path() {
    let host = Host::install();
    host.set("outcome", "chain");
    let anchor = root_anchor();
    shows_only_the_proven_path(&host, "https://policy.peer.test", |policy| {
        HttpTransport::anchored_with(&anchor, policy)
    })
    .await;
}

#[wasm_bindgen_test]
async fn an_ambient_policy_is_shown_only_the_proven_path() {
    let host = Host::install();
    workload_showing_b(&host);
    shows_only_the_proven_path(&host, FLEET, HttpTransport::ambient_with).await;
    end_workload(&host).await;
}

/// Fails one call over `transport` whose peer shows `LEAF_P384`, and holds the
/// refusal to name the algorithms a proof takes, with the policy's chain rule
/// never asked.
async fn refuses_p384_by_name(
    host: &Host,
    base: &str,
    policy: &Arc<Fixed>,
    transport: &HttpTransport,
) {
    host.set("leaf", LEAF_P384);
    let error = failed_over(transport, base).await;
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    let message = error.to_string();
    assert!(
        message.contains("takes Ed25519 and ECDSA P-256 with SHA-256 certificate signatures only"),
        "{message}"
    );
    assert!(policy.chains().is_empty());
}

#[wasm_bindgen_test]
async fn an_anchored_refusal_names_an_unsupported_signature_algorithm() {
    let host = Host::install();
    host.set("outcome", "chain");
    let pem = format!("-----BEGIN CERTIFICATE-----\n{ROOT_P384}\n-----END CERTIFICATE-----\n");
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("a usable anchor");
    let policy = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::anchored_with(&anchor, shared(&policy));
    refuses_p384_by_name(&host, "https://policy.peer.test", &policy, &transport).await;
}

#[wasm_bindgen_test]
async fn an_ambient_refusal_names_an_unsupported_signature_algorithm() {
    let host = Host::install();
    workload_showing_b(&host);
    host.set("bundle", ROOT_P384);
    let policy = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::ambient_with(shared(&policy));
    refuses_p384_by_name(&host, FLEET, &policy, &transport).await;
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn an_ambient_policy_is_not_asked_about_a_chain_without_a_usable_identity_bundle() {
    let host = Host::install();
    workload_showing_b(&host);
    // Framed as a certificate in the identity, but none.
    host.set("bundle", "MAIBAg==");
    let policy = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::ambient_with(shared(&policy));
    let error = failed_over(&transport, FLEET).await;
    assert_refused(&error, UNUSABLE_ANCHOR, ErrorCode::FailedPrecondition);
    let message = error.to_string();
    assert!(
        message.contains("the trust bundle of the identity is not a usable anchor"),
        "{message}"
    );
    assert!(policy.chains().is_empty());
    end_workload(&host).await;
}

// ---------------------------------------------------------------------------
// A cookie jar
// ---------------------------------------------------------------------------

const PAGE: &str = "https://app.example.com";

/// One `POST` to the page's origin carrying `jar`, and the status answered.
async fn post_with(jar: &CookieJar) -> u16 {
    let request = http::Request::post(format!("{PAGE}{PROCEDURE}"))
        .extension(jar.clone())
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    let answer = HttpTransport::fetch().send(request).await.expect("answer");
    answer.status().as_u16()
}

/// The value of the header `name` in a request the host saw.
fn sent_header(request: &JsValue, name: &str) -> Option<String> {
    js_sys::Array::from(&get(request, "headers"))
        .iter()
        .map(|pair| js_sys::Array::from(&pair))
        .find(|pair| pair.get(0).as_string().as_deref() == Some(name))
        .and_then(|pair| pair.get(1).as_string())
}

#[wasm_bindgen_test]
async fn a_jars_session_is_carried_through_the_exchange_and_a_new_token_replayed_once() {
    let host = Host::install();
    host.set("outcome", "csrf");
    let jar = CookieJar::new(PAGE).expect("origin");
    assert_eq!(post_with(&jar).await, 403);
    let seen = host.take();
    assert_eq!(seen.len(), 2);
    assert_eq!(sent_header(&seen[0], "cookie"), None);
    assert_eq!(sent_header(&seen[0], "origin").as_deref(), Some(PAGE));
    assert_eq!(
        sent_header(&seen[1], "cookie").as_deref(),
        Some("sid=abc; tab=1")
    );
    assert_eq!(sent_header(&seen[1], "x-csrf-token").as_deref(), Some("t1"));
}

#[wasm_bindgen_test]
async fn a_send_that_never_ran_spends_the_one_replay_of_a_jarred_request() {
    let host = Host::install();
    host.set("outcome", "unran-then-csrf");
    let jar = CookieJar::new(PAGE).expect("origin");
    assert_eq!(post_with(&jar).await, 403);
    assert_eq!(host.take().len(), 2);
}

#[wasm_bindgen_test]
async fn a_host_that_is_a_browser_refuses_a_jar_before_anything_is_sent() {
    let host = Host::install();
    let key = JsValue::from_str("window");
    let global: JsValue = js_sys::global().into();
    Reflect::set(&global, &key, &Object::new()).expect("a browser global");
    let request = http::Request::post(format!("{PAGE}{PROCEDURE}"))
        .extension(CookieJar::new(PAGE).expect("origin"))
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    let outcome = HttpTransport::fetch().send(request).await;
    Reflect::delete_property(global.unchecked_ref::<Object>(), &key).expect("restored");
    let error = outcome.err().expect("refused");
    assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
    assert!(host.take().is_empty());
}

#[wasm_bindgen_test]
async fn a_host_that_is_a_browser_makes_no_call_under_an_ambient_policy() {
    let host = Host::install();
    let key = JsValue::from_str("window");
    let global: JsValue = js_sys::global().into();
    Reflect::set(&global, &key, &Object::new()).expect("a browser global");
    let policy = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::ambient_with(shared(&policy));
    let mut outcomes = Vec::new();
    for base in [PAGE, FLEET] {
        outcomes.push(call_over(&transport, base, CallOptions::default()).await);
    }
    Reflect::delete_property(global.unchecked_ref::<Object>(), &key).expect("restored");
    for outcome in outcomes {
        let error = outcome.expect_err("refused");
        assert_refused(
            &error,
            WORKLOAD_IDENTITY_UNAVAILABLE,
            ErrorCode::Unavailable,
        );
    }
    assert!(host.take().is_empty());
    assert!(policy.owns().is_empty());
}

/// The refusal of one `POST` to `base` over `transport` carrying `presented`.
async fn refusal_over(
    transport: &HttpTransport,
    base: &str,
    presented: &ClientPresentation,
) -> ConnectError {
    let request = http::Request::post(format!("{base}{PROCEDURE}"))
        .header("authorization", "opaque-test-value")
        .extension(presented.clone())
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    transport.send(request).await.err().expect("refused")
}

/// Every presentation is refused by its transport before `host` sees a request.
async fn refuses_before_sending(
    host: &Host,
    base: &str,
    mismatched: &[(&HttpTransport, &ClientPresentation)],
) {
    for (transport, presented) in mismatched {
        let error = refusal_over(transport, base, presented).await;
        assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
    }
    assert!(host.take().is_empty());
}

/// A new identity, presented to a server `CA_A` vouches for.
fn presentation() -> ClientPresentation {
    presentation_to(CA_A)
}

/// A new identity, presented to a server `anchor` vouches for.
fn presentation_to(anchor: &str) -> ClientPresentation {
    let [chain, key] = client_pair();
    ClientPresentation::from_pem(anchor.as_bytes(), chain.as_bytes(), key.into_bytes(), &[])
        .expect("usable")
}

/// One `POST` to `base` carrying `presented`, and the refusal answered.
async fn post_presenting(base: &str, presented: &ClientPresentation) -> ConnectError {
    refusal_over(&HttpTransport::fetch(), base, presented).await
}

#[wasm_bindgen_test]
async fn an_anchored_transport_refuses_a_request_presenting_another_anchor_or_identity() {
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://present.peer.test:4432";
    let (own, another) = (presentation(), presentation());
    let other_anchor = ServerAnchor::from_pem(CA_B.as_bytes()).expect("anchor");
    let elsewhere = ClientPresentation::new(&other_anchor, own.identity());
    let presenting = HttpTransport::presenting(own.anchor(), own.identity());
    let anchor_only = anchored(&[CA_A]);
    let mismatched = [
        (&presenting, &another),
        (&presenting, &elsewhere),
        (&anchor_only, &own),
    ];
    refuses_before_sending(&host, base, &mismatched).await;

    let error = refusal_over(&presenting, base, &own).await;
    assert_ne!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
    assert_eq!(host.take().len(), 1);
}

#[wasm_bindgen_test]
async fn a_presented_identity_reaches_the_host_and_another_one_is_a_new_generation() {
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://present.peer.test:4432";
    let (first, second) = (presentation(), presentation());
    call_over(
        &HttpTransport::presenting(first.anchor(), first.identity()),
        base,
        CallOptions::default(),
    )
    .await
    .expect_err("the host resets the call");
    post_presenting(base, &first).await;
    post_presenting(base, &second).await;
    let seen = host.take();
    assert_eq!(seen.len(), 3);
    for request in &seen {
        let cert = text_of(request, "connect.tcp.tls.cert").expect("the certificate");
        assert!(cert.contains("BEGIN CERTIFICATE"));
        assert!(get(request, "connect.tcp.tls.key").is_string());
        assert_eq!(sent_header(request, "authorization"), None);
    }
    let generation = |index: usize| {
        get(&seen[index], "generation")
            .as_f64()
            .expect("generation")
    };
    assert_eq!(generation(1), generation(0));
    assert_eq!(generation(2), generation(0) + 1.0);
}

#[wasm_bindgen_test]
async fn another_expected_peer_set_is_a_new_generation_so_no_pooled_session_crosses_peers() {
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://pool.peer.test:4434";
    let presented = presentation();
    let a = "spiffe://prod/ns/a/svc/a";
    let b = "spiffe://prod/ns/a/svc/b";
    // Same anchor, certificate and address throughout: only the expected peers differ.
    for ids in [&[a][..], &[a], &[b], &[a], &[a, b], &[b, a]] {
        let identity = presented
            .identity()
            .clone()
            .expecting_peers(ids)
            .expect("SPIFFE IDs");
        call_over(
            &HttpTransport::presenting(presented.anchor(), &identity),
            base,
            CallOptions::default(),
        )
        .await
        .expect_err("the host resets the call");
    }
    let seen = host.take();
    let generations: Vec<f64> = seen
        .iter()
        .map(|request| get(request, "generation").as_f64().expect("generation"))
        .collect();
    let first = generations[0];
    // A set seen before never returns to its earlier generation, and order is not a change.
    assert_eq!(
        generations,
        [
            first,
            first,
            first + 1.0,
            first + 2.0,
            first + 3.0,
            first + 3.0
        ]
    );
}

#[wasm_bindgen_test]
async fn a_host_that_is_a_browser_refuses_a_client_identity_before_anything_is_sent() {
    let host = Host::install();
    let presented = presentation();
    let base = "https://browser.peer.test";
    let key = JsValue::from_str("window");
    let global: JsValue = js_sys::global().into();
    Reflect::set(&global, &key, &Object::new()).expect("a browser global");
    let refused = post_presenting(base, &presented).await;
    let admitted = presented.admit(&base.parse().expect("a URI"));
    Reflect::delete_property(global.unchecked_ref::<Object>(), &key).expect("restored");
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
    let admitted = admitted.expect_err("refused");
    assert_eq!(admitted.code, ErrorCode::InvalidArgument, "{admitted:?}");
    assert!(host.take().is_empty());
}

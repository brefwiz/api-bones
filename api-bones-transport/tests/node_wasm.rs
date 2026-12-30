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
use api_bones_transport::host::UnixLineError;
use api_bones_transport::identity::{
    INSECURE_ANCHORED_PEER, INSECURE_IN_FLEET, PEER_ANCHOR_REFUSED, PEER_CHAIN_REFUSED,
    PEER_DESTINATION_REFUSED, PEER_IDENTITY_REFUSED, PEER_SET_CONFLICT, PEER_SET_UNANCHORED,
    Refusal, UNUSABLE_ANCHOR, UNUSABLE_PEER_IDENTITY, WORKLOAD_IDENTITY_UNAVAILABLE,
};
use api_bones_transport::{
    Background, ClientIdentity, ClientPresentation, CookieJar, Deadline, HttpTransport, PeerPin,
    PeerPolicy, WireErrorCode, WireFacts, WireRecorder, WireStage, host, wire_facts,
};
use buffa_types::google::protobuf::StringValue;
use connectrpc::client::{
    BoxFuture, CallOptions, ClientBody, ClientConfig, ClientTransport, call_unary, full_body,
};
use connectrpc::{ConnectError, ErrorCode, HasMessageView, Spec, StreamType};
use http::Uri;
use js_sys::{Function, Object, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;
use x509_parser::prelude::{FromDer as _, GeneralName, X509Certificate};

#[path = "support/test_server.rs"]
mod test_server;
use test_server::server;
#[path = "support/tls_fixtures.rs"]
mod tls_fixtures;
use tls_fixtures::{CA_A, CA_B, LEAF_OF_A, LEAF_OF_B_ID, client_pair, client_pair_of};
#[path = "support/path_fixtures.rs"]
mod path_fixtures;
use path_fixtures::{
    DECOY, LEAF_B, LEAF_INSIDE, LEAF_OK, LEAF_OUTSIDE, LEAF_P384, MID, ROOT, ROOT_P384,
};

const PROCEDURE: &str = "/bones.test.v1.Fetch/Read";

const PLATFORM_SOCKET: &str = "/var/run/brefwiz/workload-api/default/socket/agent.sock";

type Text = <StringValue as HasMessageView>::View<'static>;

/// Names the running test in the runner's output, so a run that stops without a
/// summary still says which tests had begun.
fn started(test: &str) {
    wasm_bindgen_test::console_log!("start {test}");
}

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
  const svid = [...field(1, text(id)), ...field(2, state.own ? [...decode(state.own)] : der), ...field(3, text("key")), ...field(4, bundle)];
  const message = field(1, svid);
  const size = message.length;
  return new Uint8Array([0, (size >>> 24) & 255, (size >>> 16) & 255, (size >>> 8) & 255, size & 255, ...message]);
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
const refusal = () => [["grpc-status", "7"], ["grpc-message", "no%20identity%20for%20this%20caller"]];
// Gives the exchange a `readText` that answers `content`, noting each path.
const reads = [];
state.project = (content) => {
  globalThis[slot].readText = (path) => {
    reads.push(path);
    return Promise.resolve(content);
  };
};
state.reads = () => reads.splice(0).join("\n");

// Reports each payload of `state.wires`; none is a host that never calls
// `recordWire`.
const record = (request) => {
  for (const wire of JSON.parse(state.wires ?? "[]")) request.recordWire?.(wire);
};

globalThis[slot] = (request) => {
  seen.push(request);
  if (!("unix" in request.connect)) open.add(request.owner);
  if ("unix" in request.connect) {
    if (state.mode === "absent") {
      return Promise.reject(Object.assign(new Error("connect ENOENT"), { code: "ENOENT" }));
    }
    if (state.mode === "refuse") return Promise.reject(new Error("the socket is gone"));
    if (state.mode === "503") return Promise.resolve({ status: 503, headers: [], body: null });
    if (state.mode === "denied") return Promise.resolve({ status: 200, headers: refusal(), body: null });
    if (state.mode === "denied-trailers") {
      return Promise.resolve({
        status: 200,
        headers: [],
        body: new ReadableStream({ start: (controller) => controller.close() }),
        trailers: refusal,
      });
    }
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
    // As "chain", but a server whose chain is admitted answers.
    case "checked": {
      state.verdict = request.peerAdmissible(state.leaf.split(",").map(decode));
      if (state.verdict !== undefined) {
        return Promise.reject(Object.assign(new Error("closed"), { code: "ECONNRESET" }));
      }
      state.served = (state.served ?? 0) + 1;
      return Promise.resolve({ status: 200, headers: [], body: null });
    }
    case "verify":
      return Promise.reject(Object.assign(new Error("chain"), { code: "UNABLE_TO_VERIFY_LEAF_SIGNATURE" }));
    case "abort":
      return Promise.reject(new DOMException("gone", "AbortError"));
    case "timeout":
      return Promise.reject(new DOMException("slow", "TimeoutError"));
    case "no-status":
      return Promise.resolve({ status: 0, headers: [], body: null });
    case "hang":
      return new Promise((_, reject) => {
        request.signal.addEventListener("abort", () => {
          record(request);
          reject(new DOMException("gone", "AbortError"));
        });
      });
    case "open-body":
      return Promise.resolve({
        status: 200,
        headers: [],
        body: new ReadableStream({ cancel: () => record(request) }),
      });
    default:
      return Promise.reject(Object.assign(new Error("reset by peer"), { code: "ECONNRESET" }));
  }
};

globalThis[slot].release = (owner) => open.delete(owner);
globalThis[slot].keysPeers = true;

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
      sensitive: request.sensitive,
      peers: request.peers,
      background: request.background,
      sink: request.recordWire === null ? null : typeof request.recordWire,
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
const urls = [];
globalThis.fetch = function (input) {
  calls += 1;
  urls.push(String(input));
  return Promise.reject(new Error("fetch must not be called"));
};
return {
  calls: () => calls,
  urls: () => urls.join("\n"),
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
        let host = Self { handle };
        // The leaf of each SVID delivered, whose expiry is read.
        host.set("own", LEAF_B);
        host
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

    /// Projects `content` as the file the exchange's `readText` answers with.
    fn project(&self, content: &str) {
        let project: Function = get(&self.state(), "project").unchecked_into();
        project
            .call1(&self.state(), &JsValue::from_str(content))
            .expect("the host projects the file");
    }

    /// The paths `readText` was asked for since the last call.
    fn reads(&self) -> String {
        let reads: Function = get(&self.state(), "reads").unchecked_into();
        reads
            .call0(&self.state())
            .expect("the host lists its reads")
            .as_string()
            .expect("as text")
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

/// Names an endpoint in the variable the SPIFFE specification defines, which
/// the platform does not read.
fn set_socket(endpoint: &str) {
    let global: JsValue = js_sys::global().into();
    Reflect::set(
        &get(&global, "process.env"),
        &JsValue::from_str("SPIFFE_ENDPOINT_SOCKET"),
        &JsValue::from_str(endpoint),
    )
    .expect("the environment is writable");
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

/// A transport whose every request is marked [`Background`].
#[derive(Clone)]
struct InBackground(HttpTransport);

impl ClientTransport for InBackground {
    type ResponseBody = <HttpTransport as ClientTransport>::ResponseBody;
    type Error = ConnectError;

    fn send(
        &self,
        mut request: http::Request<ClientBody>,
    ) -> BoxFuture<'static, Result<http::Response<Self::ResponseBody>, ConnectError>> {
        request.extensions_mut().insert(Background);
        self.0.send(request)
    }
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
async fn a_public_url_is_fetched_as_stated_and_never_reaches_the_exchange() {
    started("a_public_url_is_fetched_as_stated_and_never_reaches_the_exchange");
    // The spy empties the slot, so it goes in before the host fills it.
    let spy = Function::new_no_args(FETCH_SPY)
        .call0(&JsValue::NULL)
        .expect("the spy installs");
    let host = Host::install();
    let bases = [
        "http://example.com",
        "https://example.com",
        "http://example.com:8080",
        "https://[::1]:8443",
        "https://127.0.0.1",
    ];
    for base in bases {
        call(base).await.expect_err("the spy rejects the call");
    }
    let urls: Function = get(&spy, "urls").unchecked_into();
    let fetched = urls
        .call0(&spy)
        .expect("the spy lists its URLs")
        .as_string()
        .expect("as text");
    assert_eq!(
        fetched.lines().collect::<Vec<_>>(),
        bases.map(|base| format!("{base}{PROCEDURE}"))
    );
    assert!(host.take().is_empty());
    drop(host);
    let restore: Function = get(&spy, "restore").unchecked_into();
    restore.call0(&spy).expect("the spy restores fetch");
}

#[wasm_bindgen_test]
async fn an_exchange_call_is_dialed_at_its_literal_host_and_scheme_default_port() {
    started("an_exchange_call_is_dialed_at_its_literal_host_and_scheme_default_port");
    let host = Host::install();
    host.set("outcome", "reset");
    let transport = anchored(&[CA_A]);
    for base in ["https://[::1]:8443", "https://10.0.0.1"] {
        call_over(&transport, base, CallOptions::default())
            .await
            .expect_err("the host resets the call");
    }
    workload_showing_b(&host);
    host.set("outcome", "reset");
    call("https://billing")
        .await
        .expect_err("the host resets the call");
    // The Workload API stream dials no TCP peer.
    let seen: Vec<JsValue> = host
        .take()
        .into_iter()
        .filter(|request| !get(request, "connect.tcp").is_undefined())
        .collect();
    assert_eq!(seen.len(), 3);
    let shape = |index: usize| {
        let request = &seen[index];
        (
            text_of(request, "connect.tcp.host"),
            get(request, "connect.tcp.port").as_f64(),
            text_of(request, "connect.tcp.servername"),
            text_of(request, "check"),
            text_of(request, "path"),
        )
    };
    let dialed = |host: &str, port: f64| {
        (
            Some(host.to_owned()),
            Some(port),
            Some(host.to_owned()),
            Some("function".to_owned()),
            Some(PROCEDURE.to_owned()),
        )
    };
    assert_eq!(shape(0), dialed("::1", 8443.0));
    assert_eq!(shape(1), dialed("10.0.0.1", 443.0));
    assert_eq!(shape(2), dialed("billing", 443.0));
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn the_exchange_is_told_which_requests_are_background() {
    started("the_exchange_is_told_which_requests_are_background");
    let host = Host::install();
    host.set("outcome", "reset");
    let transport = anchored(&[CA_A]);
    let base = "https://10.0.0.1";
    call_over(&transport, base, CallOptions::default())
        .await
        .expect_err("the host resets the call");
    let config = ClientConfig::new(base.parse::<Uri>().expect("the base URL is a URI"));
    call_unary::<_, StringValue, Text>(
        &InBackground(transport),
        &config,
        Spec::client(PROCEDURE, StreamType::Unary),
        StringValue::default(),
        CallOptions::default(),
    )
    .await
    .map(drop)
    .expect_err("the host resets the call");
    let marked: Vec<Option<bool>> = host
        .take()
        .iter()
        .map(|request| get(request, "background").as_bool())
        .collect();
    assert_eq!(marked, [Some(false), Some(true)]);
}

#[wasm_bindgen_test]
async fn a_base_url_that_is_not_http_or_https_is_refused_before_the_host_is_called() {
    started("a_base_url_that_is_not_http_or_https_is_refused_before_the_host_is_called");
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
    started("a_port_is_no_part_of_the_fleet_label_of_a_url");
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
    started("a_host_without_the_slot_fails_the_call_and_never_falls_back_to_fetch");
    let spy = Function::new_no_args(FETCH_SPY)
        .call0(&JsValue::NULL)
        .expect("the spy installs");
    let bound = anchored(&[CA_A]);
    let plain = HttpTransport::fetch();
    for (transport, base) in [
        (&bound, "https://example.com"),
        (&plain, "https://billing.prod.svc"),
        (&plain, "http://billing"),
    ] {
        let error = call_over(transport, base, CallOptions::default())
            .await
            .expect_err("no exchange");
        assert_eq!(error.code, ErrorCode::FailedPrecondition, "{base}: {error}");
        assert!(error.to_string().contains("exchange"), "{base}: {error}");
    }
    assert_fetch_untouched_and_restore(&spy);
}

#[wasm_bindgen_test]
async fn a_rejection_of_the_host_maps_to_its_connect_class() {
    started("a_rejection_of_the_host_maps_to_its_connect_class");
    let host = Host::install();
    let bound = anchored(&[CA_A]);
    let rejected = || call_over(&bound, "https://example.com", CallOptions::default());
    for (outcome, class) in [
        ("abort", ErrorCode::Canceled),
        ("timeout", ErrorCode::Canceled),
        ("reset", ErrorCode::Unavailable),
    ] {
        host.set("outcome", outcome);
        let error = rejected().await.expect_err("rejected");
        assert_eq!(error.code, class, "{outcome}: {error}");
        // None of these is a refused peer.
        assert_eq!(stamped(&error), None, "{outcome}");
    }
    // A request the host says never ran is sent once more, and only once; any
    // other rejection is not sent again.
    for (outcome, sends) in [("never-ran", 2), ("reset", 1)] {
        host.set("outcome", outcome);
        host.take();
        let error = rejected().await.expect_err("rejected");
        assert_eq!(error.code, ErrorCode::Unavailable, "{outcome}: {error}");
        assert_eq!(host.take().len(), sends, "{outcome}");
    }
    // A response with no valid status is internal.
    host.set("outcome", "no-status");
    host.take();
    let error = rejected().await.expect_err("no status is internal");
    assert_eq!(error.code, ErrorCode::Internal, "{error}");
    host.take();

    // A public call is the host's `fetch`'s: it is never a refused peer,
    // whatever the code says, a chain verification failure included.
    let global: JsValue = js_sys::global().into();
    let key = JsValue::from_str("fetch");
    let real = Reflect::get(&global, &key).expect("fetch");
    for (raised, class) in [
        (
            "new DOMException('gone', 'AbortError')",
            ErrorCode::Canceled,
        ),
        (
            "new DOMException('slow', 'TimeoutError')",
            ErrorCode::Canceled,
        ),
        (
            "Object.assign(new Error('reset by peer'), { code: 'ECONNRESET' })",
            ErrorCode::Unavailable,
        ),
        (
            "Object.assign(new Error('chain'), { code: 'UNABLE_TO_VERIFY_LEAF_SIGNATURE' })",
            ErrorCode::Unavailable,
        ),
    ] {
        let fetch = Function::new_no_args(&format!("return Promise.reject({raised});"));
        Reflect::set(&global, &key, &fetch).expect("replaced fetch");
        let outcome = call("https://example.com").await;
        Reflect::set(&global, &key, &real).expect("restored");
        let error = outcome.expect_err("rejected");
        assert_eq!(error.code, class, "{raised}: {error}");
        assert_eq!(stamped(&error), None, "{raised}");
    }
    assert!(host.take().is_empty());
}

// ---------------------------------------------------------------------------
// The Workload API stream and the in-fleet profile
// ---------------------------------------------------------------------------

#[wasm_bindgen_test]
async fn an_in_fleet_call_is_made_with_the_workload_identity_or_refused() {
    started("an_in_fleet_call_is_made_with_the_workload_identity_or_refused");
    let host = Host::install();
    host.set("outcome", "peer-check");

    // An in-fleet call over http is refused before anything is sent.
    let error = call("http://billing.prod.svc").await.expect_err("plain");
    assert_refused(&error, INSECURE_IN_FLEET, ErrorCode::FailedPrecondition);
    let sent = host.take();
    assert!(sent.is_empty(), "{sent:?}");

    // No Workload API at the platform socket, whatever endpoint the
    // environment names: nothing but the Workload API is asked.
    for endpoint in ["tcp://127.0.0.1:8081", "unix:///run/spire/agent.sock"] {
        set_socket(endpoint);
        host.set("mode", "absent");
        let error = call("https://billing.prod.svc")
            .await
            .expect_err("no socket");
        assert_refused(
            &error,
            WORKLOAD_IDENTITY_UNAVAILABLE,
            ErrorCode::Unavailable,
        );
        assert!(
            error.to_string().contains("has no workload identity"),
            "{error}"
        );
        let sent = host.take();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(
            get(&sent[0], "connect.unix").as_string().as_deref(),
            Some(PLATFORM_SOCKET)
        );
    }

    // The Workload API stream fails: the socket cannot be reached, answers
    // with a status other than 200, sends a compressed frame, or announces a
    // frame larger than the reader accepts.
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
    // A gRPC refusal states its code and message, whether it arrives in the
    // headers or in the trailers.
    for mode in ["denied", "denied-trailers"] {
        host.set("mode", mode);
        let error = call("https://billing.prod.svc").await.expect_err(mode);
        assert_refused(
            &error,
            WORKLOAD_IDENTITY_UNAVAILABLE,
            ErrorCode::Unavailable,
        );
        assert!(
            error
                .to_string()
                .contains("permission_denied (grpc-status 7): no identity for this caller"),
            "{mode}: {error}"
        );
    }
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
    assert_eq!(streams.len(), 6, "each failure reopened the stream");
    let stream = &streams[0];
    assert_eq!(
        get(stream, "connect.unix").as_string().as_deref(),
        Some(PLATFORM_SOCKET)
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

/// The `x-brefwiz-workload-token` of a request the host saw.
fn workload_token_of(request: &JsValue) -> Option<String> {
    js_sys::Array::from(&get(request, "headers"))
        .iter()
        .map(|pair| js_sys::Array::from(&pair))
        .find(|pair| pair.get(0).as_string().as_deref() == Some("x-brefwiz-workload-token"))
        .and_then(|pair| pair.get(1).as_string())
}

#[wasm_bindgen_test]
async fn the_workload_api_call_alone_carries_the_token_the_host_reads() {
    started("the_workload_api_call_alone_carries_the_token_the_host_reads");
    let host = Host::install();
    let token = format!("dummy-{}", js_sys::Math::random());
    // No `readText`, an empty file, text that is no header value, then a token.
    for (content, expected) in [
        (None, None),
        (Some(" \n".to_owned()), None),
        (Some(format!("{token}\n{token}")), None),
        (Some(format!(" {token}\n")), Some(token.as_str())),
    ] {
        if let Some(content) = &content {
            host.project(content);
        }
        let error = call("https://billing.prod.svc")
            .await
            .expect_err("the peer resets");
        assert!(!error.to_string().contains(&token), "the error states it");
        let sent = host.take();
        assert_eq!(sent.len(), 2, "the stream and the call");
        assert!(get(&sent[0], "connect.unix").is_string());
        assert!(
            workload_token_of(&sent[0]).as_deref() == expected,
            "the Workload API call"
        );
        assert!(get(&sent[1], "connect.tcp").is_object());
        assert!(workload_token_of(&sent[1]).is_none(), "the tcp call");
        let asked = content.map_or("", |_| "/var/run/brefwiz/workload-api/default/token/token");
        assert_eq!(host.reads(), asked);
        host.end_stream();
        sleep(Duration::from_millis(50)).await;
    }
}

#[wasm_bindgen_test]
fn the_environment_is_what_the_host_answers() {
    started("the_environment_is_what_the_host_answers");
    let _host = Host::install();
    assert!(host::env("PRESENT").is_none(), "no readEnv");
    Function::new_no_args(
        r#"globalThis[Symbol.for("brefwiz.api-bones.node-exchange")].readEnv =
            (name) => ({ PRESENT: "value", EMPTY: "" })[name] ?? null;"#,
    )
    .call0(&JsValue::NULL)
    .expect("the host gains readEnv");
    assert_eq!(host::env("PRESENT").as_deref(), Some("value"));
    assert_eq!(host::env("EMPTY").as_deref(), Some(""));
    assert!(host::env("ABSENT").is_none());
}

#[wasm_bindgen_test]
async fn unix_sockets_are_what_the_host_answers() {
    started("unix_sockets_are_what_the_host_answers");
    let _host = Host::install();
    let within = Duration::from_secs(2);
    let ask = |path: &'static str| async move {
        host::unix_line(path, b"ask\n", 64, within)
            .await
            .map(|line| line.to_string())
    };
    assert!(!host::is_socket("/socket").await, "no isSocket");
    assert_eq!(ask("/answers").await, Err(UnixLineError::Unavailable));
    Function::new_no_args(
        r#"const exchange = globalThis[Symbol.for("brefwiz.api-bones.node-exchange")];
        exchange.isSocket = (path) => Promise.resolve(path === "/socket");
        exchange.unixLine = (path, line, max, signal) => path === "/answers"
            ? Promise.resolve(`${new TextDecoder().decode(line).trim()} ${max} ${signal.aborted}`)
            : path === "/silent"
            ? new Promise(() => signal.addEventListener("abort", () => { exchange.stopped = true; }))
            : Promise.reject(Object.assign(new Error("cause"), { code: path }));"#,
    )
    .call0(&JsValue::NULL)
    .expect("the host gains the socket members");
    assert!(host::is_socket("/socket").await);
    assert!(!host::is_socket("/file").await);
    assert_eq!(ask("/answers").await.as_deref(), Ok("ask 64 false"));
    let silent = host::unix_line("/silent", b"ask\n", 64, Duration::from_millis(20)).await;
    assert_eq!(
        silent.map(|line| line.to_string()),
        Err(UnixLineError::Timeout)
    );
    let stopped = Function::new_no_args(
        r#"return globalThis[Symbol.for("brefwiz.api-bones.node-exchange")].stopped === true;"#,
    )
    .call0(&JsValue::NULL)
    .expect("the host states whether it was stopped");
    assert_eq!(
        stopped.as_bool(),
        Some(true),
        "the host was not told to stop"
    );
    for (code, expected) in [
        ("CONNECT", UnixLineError::Connect("cause".to_owned())),
        ("IO", UnixLineError::Io("cause".to_owned())),
        ("TOO_LONG", UnixLineError::TooLong),
        ("CLOSED", UnixLineError::Closed),
    ] {
        assert_eq!(ask(code).await, Err(expected), "{code}");
    }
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
    started("a_host_that_loses_crypto_after_load_has_no_random_source");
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
    started(
        "an_anchored_call_that_is_not_https_without_userinfo_is_refused_before_the_host_is_called",
    );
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
    started(
        "an_anchored_call_on_a_host_without_the_exchange_is_refused_and_never_falls_back_to_fetch",
    );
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
    started(
        "an_anchored_call_hands_the_host_the_anchor_alone_and_a_changed_anchor_is_a_new_generation",
    );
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
    started("an_anchored_calls_destination_check_refuses_loopback_and_admits_a_pod_address");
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
    started(
        "an_anchored_calls_chain_check_names_the_url_host_and_a_failed_verification_is_a_refused_peer",
    );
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
    started(
        "a_presented_identity_admits_any_one_expected_peer_id_and_refuses_a_leaf_with_none_of_them",
    );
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
    started("a_policy_admits_an_accepted_spiffe_id_in_place_of_the_host_name");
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
    started("a_policy_refuses_another_spiffe_id_and_an_empty_set_refuses_a_named_host");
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
    started("the_refusal_of_a_policy_is_the_refusal_of_the_call");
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
    started("a_policy_cannot_admit_what_the_transport_refuses");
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
    for (outcome, code) in [
        ("empty-chain", PEER_ANCHOR_REFUSED),
        ("not-bytes", PEER_IDENTITY_REFUSED),
    ] {
        host.set("outcome", outcome);
        let error = failed_over(&transport, base).await;
        assert_refused(&error, code, ErrorCode::Unavailable);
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
    started("a_policy_is_required_beside_the_expected_ids_and_told_the_callers_own_id");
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
    started("rebuilding_a_policed_transport_leaves_no_owner_behind");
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
    started("the_calls_of_a_policed_transport_share_a_session_with_no_other_transport");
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
    started("a_request_presentation_never_takes_the_policy_off_a_transport");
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
    started("an_ambient_policy_stands_in_place_of_the_url_label_and_is_asked_with_each_identity");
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
async fn an_unpinned_in_fleet_call_states_its_relayed_credential_sensitive() {
    started("an_unpinned_in_fleet_call_states_its_relayed_credential_sensitive");
    let host = Host::install();
    workload_showing_b(&host);
    let transport = HttpTransport::ambient_with(shared(&Fixed::accepting(ID_OF_B)));
    let options =
        CallOptions::default().with_header("brefwiz-relayed-credential", "opaque-test-value");
    call_over(&transport, FLEET, options)
        .await
        .expect_err("the host answers no call");
    let calls: Vec<JsValue> = host
        .take()
        .into_iter()
        .filter(|request| text_of(request, "check").is_some())
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        sent_values(&calls[0], "brefwiz-relayed-credential"),
        ["opaque-test-value"]
    );
    assert!(sensitive_names(&calls[0]).contains("brefwiz-relayed-credential"));
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn an_ambient_transport_names_the_identity_current_now() {
    started("an_ambient_transport_names_the_identity_current_now");
    let host = Host::install();
    workload_showing_b(&host);
    let transport = HttpTransport::ambient_with(shared(&Fixed::accepting(ID_OF_B)));
    let own = transport.own_spiffe_id().await.expect("own id");
    assert_eq!(own.as_deref(), Some("spiffe://new/svc/bff"));
    host.push("spiffe://third/svc/bff");
    sleep(Duration::from_millis(50)).await;
    let own = transport.own_spiffe_id().await.expect("own id");
    assert_eq!(own.as_deref(), Some("spiffe://third/svc/bff"));
    let none = HttpTransport::fetch()
        .own_spiffe_id()
        .await
        .expect("no read");
    assert_eq!(none, None);
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn an_expired_workload_identity_names_no_workload_and_makes_no_call() {
    started("an_expired_workload_identity_names_no_workload_and_makes_no_call");
    let host = Host::install();
    workload_showing_b(&host);
    host.set("own", DECOY);
    let transport = HttpTransport::ambient_with(shared(&Fixed::accepting(ID_OF_B)));
    let error = transport.own_spiffe_id().await.expect_err("expired");
    assert_refused(
        &error,
        WORKLOAD_IDENTITY_UNAVAILABLE,
        ErrorCode::Unavailable,
    );
    host.take();
    let error = failed_over(&transport, FLEET).await;
    assert_refused(
        &error,
        WORKLOAD_IDENTITY_UNAVAILABLE,
        ErrorCode::Unavailable,
    );
    let sent = host.take();
    assert!(sent.is_empty(), "{sent:?}");
    end_workload(&host).await;
}

#[cfg(feature = "testkit")]
#[wasm_bindgen_test]
async fn an_ambient_transport_at_a_socket_reads_the_workload_api_there() {
    started("an_ambient_transport_at_a_socket_reads_the_workload_api_there");
    const SOCKET: &str = "/run/lane/agent.sock";
    let host = Host::install();
    workload_showing_b(&host);
    let transport = HttpTransport::ambient_at(SOCKET, shared(&Fixed::accepting(ID_OF_B)));
    let own = transport.own_spiffe_id().await.expect("own id");
    assert_eq!(own.as_deref(), Some("spiffe://new/svc/bff"));
    let sent = host.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        get(&sent[0], "connect.unix").as_string().as_deref(),
        Some(SOCKET)
    );
    let error = failed_over(&transport, FLEET).await;
    assert_admitted(&host, &error);
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn an_ambient_policy_only_adds_refusals() {
    started("an_ambient_policy_only_adds_refusals");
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
    for (outcome, code) in [
        ("verify", PEER_IDENTITY_REFUSED),
        ("empty-chain", PEER_ANCHOR_REFUSED),
        ("not-bytes", PEER_IDENTITY_REFUSED),
    ] {
        host.set("outcome", outcome);
        let error = failed_over(&transport, FLEET).await;
        assert_refused(&error, code, ErrorCode::Unavailable);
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
    started("rebuilding_an_ambient_transport_leaves_no_owner_behind");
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
    started("the_calls_of_an_ambient_policy_share_a_session_with_no_other_transport");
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
            // A chain with no proven path never reaches the policy.
            let code = if asked.is_some() {
                PEER_IDENTITY_REFUSED
            } else {
                PEER_ANCHOR_REFUSED
            };
            assert!(verdict.contains(code), "{verdict}");
            assert_refused(&error, code, ErrorCode::Unavailable);
        }
        let expected: Vec<_> = asked.map(proven).into_iter().collect();
        assert_eq!(*policy.chains.lock().expect("unpoisoned"), expected);
    }
}

#[wasm_bindgen_test]
async fn an_anchored_policy_is_shown_only_the_proven_path() {
    started("an_anchored_policy_is_shown_only_the_proven_path");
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
    started("an_ambient_policy_is_shown_only_the_proven_path");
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
    assert_refused(&error, PEER_ANCHOR_REFUSED, ErrorCode::Unavailable);
    let message = error.to_string();
    assert!(
        message.contains("takes Ed25519 and ECDSA P-256 with SHA-256 certificate signatures only"),
        "{message}"
    );
    assert!(policy.chains().is_empty());
}

#[wasm_bindgen_test]
async fn an_anchored_refusal_names_an_unsupported_signature_algorithm() {
    started("an_anchored_refusal_names_an_unsupported_signature_algorithm");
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
    started("an_ambient_refusal_names_an_unsupported_signature_algorithm");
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
    started("an_ambient_policy_is_not_asked_about_a_chain_without_a_usable_identity_bundle");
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
// The size of a trust bundle
// ---------------------------------------------------------------------------

fn base64(bytes: &[u8]) -> String {
    let btoa: Function = get(&js_sys::global().into(), "btoa").unchecked_into();
    let binary: String = bytes.iter().map(|&byte| char::from(byte)).collect();
    btoa.call1(&JsValue::NULL, &JsValue::from_str(&binary))
        .expect("base64")
        .as_string()
        .expect("a string")
}

/// `count` distinct roots: `ROOT` and copies of it that differ in the last two
/// bytes of the signature, which this lane leaves to OpenSSL.
fn distinct_roots(count: u16) -> Vec<Vec<u8>> {
    let root = der(ROOT);
    let mut roots = vec![root.clone()];
    roots.extend(
        (0..=u16::MAX)
            .map(|n| {
                let mut copy = root.clone();
                let end = copy.len();
                copy[end - 2..].copy_from_slice(&n.to_be_bytes());
                copy
            })
            .filter(|copy| *copy != root)
            .take(usize::from(count) - 1),
    );
    roots
}

fn pem_of(roots: &[Vec<u8>]) -> String {
    roots
        .iter()
        .map(|root| {
            format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                base64(root)
            )
        })
        .collect()
}

#[wasm_bindgen_test]
fn a_trust_bundle_holds_far_more_roots_than_a_callers_anchor() {
    started("a_trust_bundle_holds_far_more_roots_than_a_callers_anchor");
    let roots = distinct_roots(1025);
    for held in [83, 1024] {
        let anchor = ServerAnchor::from_pem_bundle(pem_of(&roots[..held]).as_bytes())
            .expect("a usable anchor");
        assert_eq!(anchor.len(), held);
    }
    let over = ServerAnchor::from_pem_bundle(pem_of(&roots).as_bytes()).unwrap_err();
    assert_eq!(
        over.to_string(),
        "the anchor is over its cap: 1025 certificates, at most 1024"
    );
    let caller = ServerAnchor::from_pem(pem_of(&roots[..17]).as_bytes()).unwrap_err();
    assert_eq!(
        caller.to_string(),
        "the anchor is over its cap: 17 certificates, at most 16"
    );
}

#[wasm_bindgen_test]
async fn an_ambient_policy_proves_a_chain_to_a_large_trust_bundle() {
    started("an_ambient_policy_proves_a_chain_to_a_large_trust_bundle");
    let host = Host::install();
    workload_showing_b(&host);
    host.set("bundle", &base64(&distinct_roots(83).concat()));
    let policy = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::ambient_with(shared(&policy));
    let error = failed_over(&transport, FLEET).await;
    assert_admitted(&host, &error);
    assert_eq!(policy.chains().len(), 1);
    end_workload(&host).await;
}

// ---------------------------------------------------------------------------
// A cookie jar
// ---------------------------------------------------------------------------

const PAGE: &str = "https://app.example.com";

/// A jar of [`FLEET`], the workload identity already streaming on `host` and
/// the requests that opened it taken off the log.
async fn fleet_jar(host: &Host) -> CookieJar {
    host.set("outcome", "reset");
    failed_over(&HttpTransport::fetch(), FLEET).await;
    host.take();
    CookieJar::new(FLEET).expect("origin")
}

/// One `POST` to [`FLEET`] carrying `jar`, and the status answered.
async fn post_with(jar: &CookieJar) -> u16 {
    let request = http::Request::post(format!("{FLEET}{PROCEDURE}"))
        .extension(jar.clone())
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    let answer = HttpTransport::fetch().send(request).await.expect("answer");
    answer.status().as_u16()
}

/// The header names a request the host saw states as sensitive.
fn sensitive_names(request: &JsValue) -> BTreeSet<String> {
    js_sys::Array::from(&get(request, "sensitive"))
        .iter()
        .filter_map(|name| name.as_string())
        .collect()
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
    started("a_jars_session_is_carried_through_the_exchange_and_a_new_token_replayed_once");
    let host = Host::install();
    let jar = fleet_jar(&host).await;
    host.set("outcome", "csrf");
    assert_eq!(post_with(&jar).await, 403);
    let seen = host.take();
    assert_eq!(seen.len(), 2);
    assert_eq!(sent_header(&seen[0], "cookie"), None);
    assert_eq!(sent_header(&seen[0], "origin").as_deref(), Some(FLEET));
    assert_eq!(
        sent_header(&seen[1], "cookie").as_deref(),
        Some("sid=abc; tab=1")
    );
    assert_eq!(sent_header(&seen[1], "x-csrf-token").as_deref(), Some("t1"));
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn a_send_that_never_ran_spends_the_one_replay_of_a_jarred_request() {
    started("a_send_that_never_ran_spends_the_one_replay_of_a_jarred_request");
    let host = Host::install();
    let jar = fleet_jar(&host).await;
    host.set("outcome", "unran-then-csrf");
    assert_eq!(post_with(&jar).await, 403);
    assert_eq!(host.take().len(), 2);
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn a_jarred_fetch_is_replayed_once_only_for_a_refused_stream() {
    started("a_jarred_fetch_is_replayed_once_only_for_a_refused_stream");
    let global: JsValue = js_sys::global().into();
    let key = JsValue::from_str("fetch");
    let real = Reflect::get(&global, &key).expect("fetch");
    let refused = "Stream closed with error code NGHTTP2_REFUSED_STREAM";
    for (cause, jarred, sends) in [
        (refused, true, 2),
        ("HTTP/2: \"stream error\" received - code 7", true, 2),
        (refused, false, 1),
        ("other side closed", true, 1),
    ] {
        let fetch = Function::new_no_args(&format!(
            "globalThis.__sends = (globalThis.__sends || 0) + 1;\
             return Promise.reject(new TypeError('fetch failed', {{ cause: new Error({cause:?}) }}));"
        ));
        Reflect::set(&global, &key, &fetch).expect("replaced fetch");
        let mut request = http::Request::post(format!("{PAGE}{PROCEDURE}"))
            .body(full_body(bytes::Bytes::from_static(b"{}")))
            .expect("request");
        if jarred {
            request
                .extensions_mut()
                .insert(CookieJar::new(PAGE).expect("origin"));
        }
        let error = HttpTransport::fetch()
            .send(request)
            .await
            .err()
            .expect("failed");
        assert_eq!(error.code, ErrorCode::Unavailable, "{error:?}");
        let count = JsValue::from_str("__sends");
        assert_eq!(
            Reflect::get(&global, &count).expect("count").as_f64(),
            Some(f64::from(sends)),
            "{cause} {jarred}"
        );
        Reflect::delete_property(global.unchecked_ref::<Object>(), &count).expect("cleared");
        let named = error.message.is_some_and(|message| message.contains(cause));
        assert_eq!(named, jarred, "{cause}");
    }
    Reflect::set(&global, &key, &real).expect("restored");
}

#[wasm_bindgen_test]
async fn a_host_that_is_a_browser_refuses_a_jar_before_anything_is_sent() {
    started("a_host_that_is_a_browser_refuses_a_jar_before_anything_is_sent");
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
    started("a_host_that_is_a_browser_makes_no_call_under_an_ambient_policy");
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
    let own = transport.own_spiffe_id().await;
    Reflect::delete_property(global.unchecked_ref::<Object>(), &key).expect("restored");
    let refusals = outcomes
        .into_iter()
        .map(|outcome| outcome.expect_err("refused"))
        .chain([own.expect_err("refused")]);
    for error in refusals {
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

#[wasm_bindgen_test]
async fn a_presenting_transport_names_the_spiffe_id_of_its_identity() {
    started("a_presenting_transport_names_the_spiffe_id_of_its_identity");
    let presented = presentation();
    let presenting = HttpTransport::presenting(presented.anchor(), presented.identity());
    let own = presenting.own_spiffe_id().await.expect("own id");
    assert_eq!(own, presented.identity().spiffe_id());
    for anonymous in [HttpTransport::fetch(), anchored(&[CA_A])] {
        assert_eq!(anonymous.own_spiffe_id().await.expect("own id"), None);
    }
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
    started("an_anchored_transport_refuses_a_request_presenting_another_anchor_or_identity");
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

/// Sends one request carrying a presentation policed by each of three policies
/// over the transport `transport_for` gives, and holds the peer check to the
/// policy: only the admitted server is served. A leaf with no URI name is
/// refused before the policy is asked, whatever host it names.
async fn assert_presented_policy_decides(
    host: &Host,
    transport_for: impl Fn(&ClientPresentation, &Arc<Fixed>) -> HttpTransport,
) {
    host.set("outcome", "checked");
    let served = || get(&host.state(), "served").as_f64().unwrap_or(0.0);
    for (leaf, base, accepted, chain, asked, admitted) in [
        (
            LEAF_B,
            "https://policy.peer.test",
            ID_OF_B,
            Ok(()),
            true,
            true,
        ),
        // The leaf names this host but no SPIFFE ID: it is refused before the
        // policy is asked, so the host name admits nothing.
        (
            LEAF_OK,
            "https://ok.peer.test",
            "spiffe://prod/ns/a/svc/other",
            Ok(()),
            false,
            false,
        ),
        (
            LEAF_B,
            "https://policy.peer.test",
            ID_OF_B,
            Err(Refusal::PeerIdentityRefused),
            true,
            false,
        ),
    ] {
        host.set("leaf", leaf);
        let policy = Fixed::new(Ok(vec![accepted]), chain);
        let presented = presentation_to(&root_pem()).policed(shared(&policy));
        let request = http::Request::post(format!("{base}{PROCEDURE}"))
            .extension(presented.clone())
            .body(full_body(bytes::Bytes::from_static(b"{}")))
            .expect("request");
        let before = served();
        let outcome = transport_for(&presented, &policy).send(request).await;
        assert_eq!(
            !policy.owns().is_empty(),
            asked,
            "whether the policy was asked about {base}, error: {:?}",
            outcome.as_ref().err()
        );
        if admitted {
            assert_eq!(outcome.expect("served").status().as_u16(), 200);
            assert_eq!(served(), before + 1.0);
        } else {
            let error = outcome.err().expect("refused");
            assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
            assert_eq!(served(), before, "a refused server was sent a request");
        }
    }
}

#[wasm_bindgen_test]
async fn a_policy_naming_the_chain_rule_ends_the_verdict_and_the_error_with_it() {
    started("a_policy_naming_the_chain_rule_ends_the_verdict_and_the_error_with_it");
    let host = Host::install();
    host.set("outcome", "checked");
    host.set("leaf", LEAF_B);
    let rule = "the issuer is revoked";
    let policy = Fixed::new(Ok(vec![ID_OF_B]), Err(Refusal::PeerChainRefused(rule)));
    let error = failed_over(&policed(&policy), "https://policy.peer.test").await;
    let named = format!(": {rule}");
    let verdict = get(&host.state(), "verdict")
        .as_string()
        .expect("the check refused");
    assert!(verdict.contains(PEER_CHAIN_REFUSED), "{verdict}");
    assert!(verdict.ends_with(&named), "{verdict}");
    assert_refused(&error, PEER_CHAIN_REFUSED, ErrorCode::Unavailable);
    assert!(
        error
            .message
            .as_deref()
            .is_some_and(|message| message.ends_with(&named)),
        "{error}"
    );
    assert!(
        get(&host.state(), "served").is_undefined(),
        "a refused server was sent a request"
    );
}

#[wasm_bindgen_test]
async fn a_policed_presentation_is_enforced_by_a_transport_without_an_anchor() {
    started("a_policed_presentation_is_enforced_by_a_transport_without_an_anchor");
    let host = Host::install();
    assert_presented_policy_decides(&host, |_, _| HttpTransport::fetch()).await;
}

#[wasm_bindgen_test]
async fn a_policed_presentation_is_enforced_by_a_transport_anchored_with_its_policy() {
    started("a_policed_presentation_is_enforced_by_a_transport_anchored_with_its_policy");
    let host = Host::install();
    assert_presented_policy_decides(&host, |presented, policy| {
        HttpTransport::presenting_with(presented.anchor(), presented.identity(), shared(policy))
    })
    .await;
}

#[wasm_bindgen_test]
async fn an_anchored_transport_not_enforcing_the_presented_policy_refuses_the_request() {
    started("an_anchored_transport_not_enforcing_the_presented_policy_refuses_the_request");
    let host = Host::install();
    host.set("outcome", "reset");
    let (policy, other) = (Fixed::accepting(ID_OF_B), Fixed::accepting(ID_OF_B));
    let presented = presentation_to(&root_pem()).policed(shared(&policy));
    let unpoliced = HttpTransport::presenting(presented.anchor(), presented.identity());
    let otherwise =
        HttpTransport::presenting_with(presented.anchor(), presented.identity(), shared(&other));
    let mismatched = [(&unpoliced, &presented), (&otherwise, &presented)];
    refuses_before_sending(&host, "https://policy.peer.test", &mismatched).await;
}

#[wasm_bindgen_test]
async fn a_presented_identity_reaches_the_host_and_another_one_is_a_new_generation() {
    started("a_presented_identity_reaches_the_host_and_another_one_is_a_new_generation");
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
async fn a_pinned_request_sends_the_carried_value_and_nothing_on_the_public_path() {
    started("a_pinned_request_sends_the_carried_value_and_nothing_on_the_public_path");
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://carried.peer.test:4435";
    let presented = presentation();
    let ids = Arc::new(BTreeSet::from(["spiffe://prod/ns/a/svc/a".to_owned()]));
    let pin = PeerPin::carrying(ids, http::HeaderValue::from_static("Bearer fake-carried"))
        .expect("usable");
    let transport = HttpTransport::presenting(presented.anchor(), presented.identity());
    for path in [PROCEDURE.to_owned(), format!("/public{PROCEDURE}")] {
        let request = http::Request::post(format!("{base}{path}"))
            .header("authorization", "fake-from-request")
            .header("cookie", "fake-from-request")
            .extension(presented.clone())
            .extension(pin.clone())
            .body(full_body(bytes::Bytes::from_static(b"{}")))
            .expect("request");
        assert!(transport.send(request).await.is_err(), "the host resets");
    }
    let seen = host.take();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        sent_header(&seen[0], "authorization").as_deref(),
        Some("Bearer fake-carried")
    );
    assert_eq!(sent_header(&seen[1], "authorization"), None);
    for request in &seen {
        assert_eq!(sent_header(request, "cookie"), None);
    }
}

/// Every value of the header `name` in a request the host saw.
fn sent_values(request: &JsValue, name: &str) -> Vec<String> {
    js_sys::Array::from(&get(request, "headers"))
        .iter()
        .map(|pair| js_sys::Array::from(&pair))
        .filter(|pair| pair.get(0).as_string().as_deref() == Some(name))
        .filter_map(|pair| pair.get(1).as_string())
        .collect()
}

/// A POST to `url` holding forged credential headers, pinned by `pin`.
fn forging_post(
    url: &str,
    presented: &ClientPresentation,
    pin: PeerPin,
) -> http::Request<connectrpc::client::ClientBody> {
    http::Request::post(url)
        .header("authorization", "fake-from-request")
        .header("brefwiz-relayed-credential", "fake-from-request")
        .extension(presented.clone())
        .extension(pin)
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request")
}

#[wasm_bindgen_test]
async fn a_relaying_pin_sends_both_credentials_of_its_own_request() {
    started("a_relaying_pin_sends_both_credentials_of_its_own_request");
    let host = Host::install();
    host.set("outcome", "reset");
    let base = "https://relayed.peer.test:4436";
    let presented = presentation();
    let ids = || Arc::new(BTreeSet::from(["spiffe://prod/ns/a/svc/a".to_owned()]));
    let value = http::HeaderValue::from_static;
    let relaying =
        |own, relayed| PeerPin::relaying(ids(), value(own), value(relayed)).expect("usable");
    let session = format!("{base}{PROCEDURE}");
    let public = format!("{base}/public{PROCEDURE}");
    let transport = HttpTransport::presenting(presented.anchor(), presented.identity());
    for (url, pin) in [
        (&session, relaying("Bearer fake-own-a", "fake-relayed-a")),
        (&session, relaying("Bearer fake-own-b", "fake-relayed-b")),
        (&public, relaying("Bearer fake-own-c", "fake-relayed-c")),
        (
            &session,
            PeerPin::carrying(ids(), value("Bearer fake-own-d")).expect("usable"),
        ),
    ] {
        let request = forging_post(url, &presented, pin);
        assert!(transport.send(request).await.is_err(), "the host resets");
    }
    let seen: Vec<_> = host
        .take()
        .iter()
        .map(|request| {
            (
                sent_values(request, "authorization"),
                sent_values(request, "brefwiz-relayed-credential"),
                sensitive_names(request),
            )
        })
        .collect();
    let one = |value: &str| vec![value.to_owned()];
    let names = |names: &[&str]| {
        names
            .iter()
            .map(|&name| name.to_owned())
            .collect::<BTreeSet<_>>()
    };
    let both = || names(&["authorization", "brefwiz-relayed-credential"]);
    assert_eq!(
        seen,
        [
            (one("Bearer fake-own-a"), one("fake-relayed-a"), both()),
            (one("Bearer fake-own-b"), one("fake-relayed-b"), both()),
            (Vec::new(), Vec::new(), names(&[])),
            (
                one("Bearer fake-own-d"),
                Vec::new(),
                names(&["authorization"])
            ),
        ]
    );

    let expecting = presented
        .identity()
        .clone()
        .expecting_peers(&["spiffe://prod/ns/a/svc/other"])
        .expect("usable");
    let request = forging_post(
        &session,
        &presented,
        relaying("Bearer fake-own-a", "fake-relayed-a"),
    );
    let error = HttpTransport::presenting(presented.anchor(), &expecting)
        .send(request)
        .await
        .expect_err("refused");
    assert_refused(&error, PEER_SET_CONFLICT, ErrorCode::InvalidArgument);
    assert!(host.take().is_empty());
}

#[wasm_bindgen_test]
async fn another_expected_peer_set_is_a_new_generation_so_no_pooled_session_crosses_peers() {
    started("another_expected_peer_set_is_a_new_generation_so_no_pooled_session_crosses_peers");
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
    started("a_host_that_is_a_browser_refuses_a_client_identity_before_anything_is_sent");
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

// ---------------------------------------------------------------------------
// recordWire: the facts of an exchange this side abandons
// ---------------------------------------------------------------------------

const WIRE_BASE: &str = "https://wire.example.com";

/// A payload the core keeps, as the host states it at `stage`.
fn payload(stage: &str) -> String {
    format!(
        r#"{{"stage":"{stage}","remoteAddress":"203.0.113.7","remotePort":443,"bytesWritten":12,"bytesRead":0}}"#
    )
}

/// A POST carrying `recorder`, its budget short enough to expire unanswered.
fn recorded_request(recorder: &WireRecorder) -> http::Request<connectrpc::client::ClientBody> {
    http::Request::post(format!("{WIRE_BASE}{PROCEDURE}"))
        .extension(Deadline(
            api_bones_rt::Instant::now() + Duration::from_millis(50),
        ))
        .extension(recorder.clone())
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request")
}

/// The transport of the recorded calls: anchored, so the exchange carries them.
fn wire_transport() -> HttpTransport {
    anchored(&[CA_A])
}

/// A call the deadline abandons while the host, reporting `wires`, hangs.
async fn aborted_with(wires: &str) -> (ConnectError, Option<WireFacts>) {
    let host = Host::install();
    host.set("outcome", "hang");
    host.set("wires", wires);
    let recorder = WireRecorder::default();
    let error = wire_transport()
        .send(recorded_request(&recorder))
        .await
        .err()
        .expect("the deadline expires");
    assert_eq!(host.take().len(), 1);
    (error, recorder.take())
}

/// A response whose body is dropped before its end while the host reports
/// `wires`.
async fn cancelled_with(wires: &str) -> Option<WireFacts> {
    let host = Host::install();
    host.set("outcome", "open-body");
    host.set("wires", wires);
    let recorder = WireRecorder::default();
    let answer = wire_transport()
        .send(recorded_request(&recorder))
        .await
        .expect("the head arrives");
    assert_eq!(recorder.take(), None);
    drop(answer);
    recorder.take()
}

fn assert_canceled_at(facts: &WireFacts, stage: WireStage) {
    assert_eq!(facts.stage, stage);
    assert_eq!(facts.error_code, WireErrorCode::Canceled);
    assert_eq!(
        facts.remote,
        Some("203.0.113.7:443".parse().expect("address"))
    );
    assert_eq!(facts.bytes_written, Some(12));
    assert_eq!(facts.bytes_read, Some(0));
    assert_eq!(facts.presented, None);
}

#[wasm_bindgen_test]
async fn an_aborted_call_carries_the_facts_the_host_records_as_canceled() {
    started("an_aborted_call_carries_the_facts_the_host_records_as_canceled");
    let (error, recorded) = aborted_with(&format!("[{}]", payload("after_request_write"))).await;
    let recorded = recorded.expect("the sink recorded");
    assert_canceled_at(&recorded, WireStage::AfterRequestWrite);
    assert_eq!(wire_facts(&error), Some(&recorded), "{error:?}");
}

#[wasm_bindgen_test]
async fn a_cancelled_body_records_the_facts_of_the_host_as_canceled() {
    started("a_cancelled_body_records_the_facts_of_the_host_as_canceled");
    let recorded = cancelled_with(&format!("[{}]", payload("after_response_head")))
        .await
        .expect("the sink recorded");
    assert_canceled_at(&recorded, WireStage::AfterResponseHead);
}

#[wasm_bindgen_test]
async fn the_first_record_of_an_attempt_wins() {
    started("the_first_record_of_an_attempt_wins");
    let wires = format!(
        "[{},{}]",
        payload("after_response_head"),
        payload("reused_after_response_head")
    );
    let recorded = cancelled_with(&wires).await.expect("the sink recorded");
    assert_eq!(recorded.stage, WireStage::AfterResponseHead);
}

#[wasm_bindgen_test]
async fn a_malformed_wire_is_dropped_whole() {
    started("a_malformed_wire_is_dropped_whole");
    let malformed = [
        r#"[{"stage":"half_way"}]"#,
        r#"[{"remoteAddress":"203.0.113.7","remotePort":443}]"#,
        r#"[{"stage":"after_request_write","remoteAddress":"203.0.113.7"}]"#,
        r#"[{"stage":"after_request_write","remoteAddress":"nowhere","remotePort":443}]"#,
        r#"[{"stage":"after_request_write","bytesWritten":-1}]"#,
        r#"[{"stage":"after_request_write","tlsVersion":"SSLv3"}]"#,
    ];
    for wires in malformed {
        let (error, recorded) = aborted_with(wires).await;
        assert_eq!(recorded, None, "{wires}");
        assert_eq!(wire_facts(&error), None, "{wires}");
        assert_eq!(cancelled_with(wires).await, None, "{wires}");
    }
}

#[wasm_bindgen_test]
async fn a_host_that_never_records_gives_no_facts() {
    started("a_host_that_never_records_gives_no_facts");
    let (error, recorded) = aborted_with("[]").await;
    assert_eq!(recorded, None);
    assert_eq!(wire_facts(&error), None, "{error:?}");
    assert_eq!(cancelled_with("[]").await, None);
}

#[wasm_bindgen_test]
async fn only_a_request_with_a_recorder_hands_the_host_a_sink() {
    started("only_a_request_with_a_recorder_hands_the_host_a_sink");
    let host = Host::install();
    host.set("outcome", "open-body");
    let recorder = WireRecorder::default();
    let bare = http::Request::post(format!("{WIRE_BASE}{PROCEDURE}"))
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    for (request, sink) in [
        (bare, None),
        (recorded_request(&recorder), Some("function")),
    ] {
        let answer = wire_transport().send(request).await.expect("answer");
        drop(answer);
        let seen = host.take();
        assert_eq!(seen.len(), 1);
        assert_eq!(text_of(&seen[0], "sink").as_deref(), sink);
    }
}

// ---------------------------------------------------------------------------
// A pinned peer set rooted in the workload identity
// ---------------------------------------------------------------------------

/// The refusal or host error of one `POST` to `base` over `transport`, pinned
/// to `ids` and presenting no client identity.
async fn post_pinned(transport: &HttpTransport, base: &str, ids: &[&str]) -> ConnectError {
    let ids: BTreeSet<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    let request = http::Request::post(format!("{base}{PROCEDURE}"))
        .extension(PeerPin::new(Arc::new(ids)).expect("SPIFFE IDs"))
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    transport.send(request).await.err().expect("the call fails")
}

/// The requests `host` was handed for a peer, without the Workload API reads.
fn dialed(host: &Host) -> Vec<JsValue> {
    host.take()
        .into_iter()
        .filter(|request| text_of(request, "check").is_some())
        .collect()
}

/// A workload in the trust domain of [`ID_OF_B`], whose peer shows `LEAF_B`.
async fn workload_beside_b(host: &Host) {
    workload_showing_b(host);
    host.set("outcome", "reset");
    failed_over(&HttpTransport::fetch(), FLEET).await;
    host.push("spiffe://prod/svc/bff");
    sleep(Duration::from_millis(50)).await;
    host.take();
    host.set("outcome", "chain");
}

#[wasm_bindgen_test]
async fn a_pinned_set_outside_the_trust_domain_of_the_workload_is_never_dialed() {
    started("a_pinned_set_outside_the_trust_domain_of_the_workload_is_never_dialed");
    let host = Host::install();
    workload_showing_b(&host);
    // The workload is `spiffe://new/...`: another domain, and one that only
    // starts with its name.
    for ids in [
        &[ID_OF_B][..],
        &["spiffe://new.evil/x"],
        &["spiffe://new/svc/a", ID_OF_B],
    ] {
        let error = post_pinned(&HttpTransport::fetch(), FLEET, ids).await;
        assert_refused(&error, PEER_SET_UNANCHORED, ErrorCode::FailedPrecondition);
    }
    assert!(dialed(&host).is_empty());
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn a_pinned_set_to_a_public_url_is_refused_before_anything_is_dialed() {
    started("a_pinned_set_to_a_public_url_is_refused_before_anything_is_dialed");
    let host = Host::install();
    workload_showing_b(&host);
    let base = "https://api.example.com";
    let error = post_pinned(&HttpTransport::fetch(), base, &[ID_OF_B]).await;
    assert_refused(&error, PEER_SET_UNANCHORED, ErrorCode::FailedPrecondition);
    assert!(host.take().is_empty());
}

#[wasm_bindgen_test]
async fn a_pinned_set_admits_its_member_in_place_of_the_url_label() {
    started("a_pinned_set_admits_its_member_in_place_of_the_url_label");
    let host = Host::install();
    workload_beside_b(&host).await;
    let error = post_pinned(&HttpTransport::fetch(), FLEET, &[ID_OF_B]).await;
    assert_admitted(&host, &error);
    assert_eq!(dialed(&host).len(), 1);
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn a_pinned_set_refuses_a_server_outside_it_at_the_handshake() {
    started("a_pinned_set_refuses_a_server_outside_it_at_the_handshake");
    let host = Host::install();
    workload_beside_b(&host).await;
    let other = "spiffe://prod/ns/a/svc/other";
    let error = post_pinned(&HttpTransport::fetch(), FLEET, &[other]).await;
    // The host fails the handshake with the verdict, so nothing of the request
    // is written.
    let verdict = get(&host.state(), "verdict")
        .as_string()
        .expect("the check refused");
    assert!(verdict.contains(PEER_IDENTITY_REFUSED), "{verdict}");
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn an_ambient_policy_refuses_a_member_of_the_pinned_set() {
    started("an_ambient_policy_refuses_a_member_of_the_pinned_set");
    let host = Host::install();
    workload_beside_b(&host).await;
    let policy = Fixed::accepting("spiffe://prod/ns/a/svc/other");
    let transport = HttpTransport::ambient_with(shared(&policy));
    let ids = [ID_OF_B, "spiffe://prod/ns/a/svc/other"];
    let error = post_pinned(&transport, FLEET, &ids).await;
    assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
    assert!(policy.chains().is_empty());
    end_workload(&host).await;
}

#[wasm_bindgen_test]
async fn two_pinned_sets_over_a_plain_fetch_transport_are_two_sessions() {
    started("two_pinned_sets_over_a_plain_fetch_transport_are_two_sessions");
    let host = Host::install();
    workload_beside_b(&host).await;
    host.set("outcome", "reset");
    let transport = HttpTransport::fetch();
    let other = "spiffe://prod/ns/a/svc/other";
    post_pinned(&transport, FLEET, &[ID_OF_B]).await;
    post_pinned(&transport, FLEET, &[other]).await;
    let seen = dialed(&host);
    assert_eq!(seen.len(), 2);
    // The host keys a session by owner, address and pinned set.
    assert_eq!(text_of(&seen[0], "owner"), text_of(&seen[1], "owner"));
    let pinned = |request: &JsValue| {
        js_sys::Array::from(&get(request, "peers"))
            .iter()
            .filter_map(|id| id.as_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(pinned(&seen[0]), [ID_OF_B]);
    assert_eq!(pinned(&seen[1]), [other]);
    end_workload(&host).await;
}

// ---------------------------------------------------------------------------
// Public calls of one Node process, against the real test server
// ---------------------------------------------------------------------------

/// Passes every call to the real `fetch` and notes the CSRF token it carried.
const CSRF_RECORDER: &str = r#"
const original = globalThis.fetch;
const sent = [];
globalThis.fetch = function (input, init) {
  sent.push(init.headers.get("x-csrf-token"));
  return original.call(globalThis, input, init);
};
return { sent, restore() { globalThis.fetch = original; } };
"#;

/// The page store's token for `origin`, set to `token` first when given.
const PAGE_TOKEN: &str = r#"
const shared = (globalThis[Symbol.for("brefwiz.api-bones.page-shared")] ??= {});
const tokens = (shared.csrfTokens ??= {});
if (token === null) delete tokens[origin];
else if (token !== undefined) tokens[origin] = token;
return tokens[origin];
"#;

fn page_token(origin: &str, token: &JsValue) -> Option<String> {
    Function::new_with_args("origin, token", PAGE_TOKEN)
        .call2(&JsValue::NULL, &JsValue::from_str(origin), token)
        .expect("the page store is reachable")
        .as_string()
}

/// The request body of `Write`: a `StringValue` in JSON is a bare string.
const WRITTEN: &str = r#""draft""#;

/// The tokens of the fetches `recorder` saw since the last call.
fn tokens_sent(recorder: &JsValue) -> Vec<Option<String>> {
    let sent: js_sys::Array = get(recorder, "sent").unchecked_into();
    let tokens = sent.iter().map(|token| token.as_string()).collect();
    sent.set_length(0);
    tokens
}

/// `message` is the JSON of the procedure's request.
async fn session_call(
    procedure: &'static str,
    message: &'static str,
    jar: Option<&CookieJar>,
) -> Result<(), ConnectError> {
    let mut request = http::Request::post(format!("{}{procedure}", server()))
        .header("content-type", "application/json")
        .header("connect-protocol-version", "1");
    if let Some(jar) = jar {
        request = request.extension(jar.clone());
    }
    let request = request
        .body(full_body(bytes::Bytes::from_static(message.as_bytes())))
        .expect("request");
    let answer = HttpTransport::fetch().send(request).await?;
    match answer.status().as_u16() {
        200 => Ok(()),
        403 => Err(ConnectError::permission_denied("refused")),
        status => Err(ConnectError::internal(format!("status {status}"))),
    }
}

#[wasm_bindgen_test]
async fn the_csrf_tokens_of_two_callers_under_node_never_cross() {
    started("the_csrf_tokens_of_two_callers_under_node_never_cross");
    let origin = server();
    page_token(&origin, &JsValue::NULL);
    let recorder = Function::new_with_args("", CSRF_RECORDER)
        .call0(&JsValue::NULL)
        .expect("the recorder installs");

    // The first caller is handed a token; the process keeps none of it.
    session_call("/bones.test.v1.Fetch/Session", "{}", None)
        .await
        .expect("the first caller's session call succeeds");
    assert_eq!(page_token(&origin, &JsValue::UNDEFINED), None);
    assert_eq!(tokens_sent(&recorder), [None]);

    // The second caller sends none, and the refusal's token is neither
    // replayed nor kept.
    let refused = session_call("/bones.test.v1.Fetch/Write", WRITTEN, None)
        .await
        .expect_err("a write with no token is refused");
    assert_eq!(refused.code, ErrorCode::PermissionDenied, "{refused}");
    assert_eq!(page_token(&origin, &JsValue::UNDEFINED), None);
    assert_eq!(tokens_sent(&recorder), [None]);

    // A token in the page store goes with no call, including one whose jar is
    // bound to another origin.
    page_token(&origin, &JsValue::from_str("another-callers-token"));
    let elsewhere = CookieJar::new(PAGE).expect("origin");
    for jar in [None, Some(&elsewhere)] {
        let refused = session_call("/bones.test.v1.Fetch/Write", WRITTEN, jar)
            .await
            .expect_err("a write with no token is refused");
        assert_eq!(refused.code, ErrorCode::PermissionDenied, "{refused}");
        assert_eq!(tokens_sent(&recorder), [None]);
    }
    assert_eq!(
        page_token(&origin, &JsValue::UNDEFINED).as_deref(),
        Some("another-callers-token")
    );

    page_token(&origin, &JsValue::NULL);
    let restore: Function = get(&recorder, "restore").unchecked_into();
    restore
        .call0(&recorder)
        .expect("the recorder restores fetch");
}

#[wasm_bindgen_test]
async fn a_node_without_get_set_cookie_refuses_a_jarred_call_before_sending_it() {
    started("a_node_without_get_set_cookie_refuses_a_jarred_call_before_sending_it");
    let taken = Function::new_with_args(
        "",
        r#"
const method = Headers.prototype.getSetCookie;
const original = globalThis.fetch;
const sent = [];
delete Headers.prototype.getSetCookie;
globalThis.fetch = function (input, init) {
  sent.push(null);
  return original.call(globalThis, input, init);
};
return {
  sent,
  restore() { Headers.prototype.getSetCookie = method; globalThis.fetch = original; },
};
"#,
    )
    .call0(&JsValue::NULL)
    .expect("the host loses getSetCookie");
    let jar = CookieJar::new(&server()).expect("origin");

    let refused = session_call("/bones.test.v1.Fetch/Session", "{}", Some(&jar)).await;
    let sent = tokens_sent(&taken);
    let restore: Function = get(&taken, "restore").unchecked_into();
    restore.call0(&taken).expect("the host is restored");

    let refused = refused.expect_err("a jar needs getSetCookie");
    assert_eq!(refused.code, ErrorCode::FailedPrecondition, "{refused}");
    assert!(sent.is_empty(), "nothing was sent");
}

#[wasm_bindgen_test]
async fn a_redirect_under_node_is_handed_back_unfollowed() {
    started("a_redirect_under_node_is_handed_back_unfollowed");
    let other = call_unary::<_, buffa_types::google::protobuf::Empty, Text>(
        &HttpTransport::fetch(),
        &ClientConfig::new(server().parse::<Uri>().expect("a URI")),
        Spec::client("/bones.test.v1.Fetch/Redirector", StreamType::Unary),
        buffa_types::google::protobuf::Empty::default(),
        CallOptions::default(),
    )
    .await
    .expect("the server names its redirecting origin")
    .into_owned()
    .value;

    let request = http::Request::post(format!("{other}/bones.test.v1.Fetch/Write"))
        .header("content-type", "application/json")
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    let answer = HttpTransport::fetch()
        .send(request)
        .await
        .expect("the redirect is the response");
    assert_eq!(answer.status().as_u16(), 307);

    let refused = call_over(&HttpTransport::fetch(), &other, CallOptions::default())
        .await
        .expect_err("a redirect is no answer");
    assert_eq!(refused.code, ErrorCode::Unknown, "{refused}");
}

#[wasm_bindgen_test]
async fn a_bootstrap_call_to_the_fleet_hands_the_host_the_anchor_alone_and_refuses_credentials() {
    started(
        "a_bootstrap_call_to_the_fleet_hands_the_host_the_anchor_alone_and_refuses_credentials",
    );
    let host = Host::install();
    host.set("outcome", "reset");
    let anchor = ServerAnchor::from_pem(CA_A.as_bytes()).expect("a usable anchor");
    let transport = HttpTransport::bootstrap(&anchor, "spiffe://prod/ns/a/svc/b");
    for header in ["authorization", "cookie", "brefwiz-relayed-credential"] {
        let options = CallOptions::default().with_header(header, "opaque-test-value");
        let error = call_over(&transport, FLEET, options)
            .await
            .expect_err("refused");
        assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
        assert!(
            api_bones::connect::is_local_peer_refusal(&error),
            "{header}"
        );
    }
    assert!(host.take().is_empty());
    call_over(&transport, FLEET, CallOptions::default())
        .await
        .expect_err("the host resets the call");
    let seen = host.take();
    assert_eq!(seen.len(), 1);
    assert!(get(&seen[0], "connect.tcp.tls.cert").is_null());
    assert!(get(&seen[0], "connect.tcp.tls.key").is_null());
    assert_eq!(text_of(&seen[0], "check").as_deref(), Some("function"));
}

#[wasm_bindgen_test]
async fn a_bootstrap_call_under_a_policy_reaches_the_fleet_with_no_credential() {
    started("a_bootstrap_call_under_a_policy_reaches_the_fleet_with_no_credential");
    let host = Host::install();
    host.set("leaf", LEAF_B);
    host.set("outcome", "chain");
    let policy = Fixed::accepting(ID_OF_B);
    let transport = HttpTransport::bootstrap_with(&root_anchor(), shared(&policy));
    let options = CallOptions::default().with_header("authorization", "opaque-test-value");
    let error = call_over(&transport, FLEET, options)
        .await
        .expect_err("refused");
    assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
    assert!(api_bones::connect::is_local_peer_refusal(&error));
    assert!(policy.owns().is_empty());
    let error = failed_over(&transport, FLEET).await;
    assert_admitted(&host, &error);
    assert_eq!(policy.owns(), [None]);
    assert_eq!(policy.chains(), [2]);
}

#[wasm_bindgen_test]
async fn a_bootstrap_call_is_refused_when_its_policy_refuses_the_chain() {
    started("a_bootstrap_call_is_refused_when_its_policy_refuses_the_chain");
    let host = Host::install();
    host.set("leaf", LEAF_B);
    host.set("outcome", "chain");
    let policy = Fixed::new(Ok(vec![ID_OF_B]), Err(Refusal::UnusablePeerIdentity));
    let transport = HttpTransport::bootstrap_with(&root_anchor(), shared(&policy));
    let error = failed_over(&transport, FLEET).await;
    assert!(get(&host.state(), "verdict").is_string());
    assert_refused(
        &error,
        UNUSABLE_PEER_IDENTITY,
        ErrorCode::FailedPrecondition,
    );
}

#[wasm_bindgen_test]
async fn a_host_that_is_a_browser_makes_no_bootstrap_call() {
    started("a_host_that_is_a_browser_makes_no_bootstrap_call");
    let host = Host::install();
    let anchor = ServerAnchor::from_pem(CA_A.as_bytes()).expect("a usable anchor");
    let transport = HttpTransport::bootstrap(&anchor, "spiffe://prod/ns/a/svc/b");
    let key = JsValue::from_str("window");
    let global: JsValue = js_sys::global().into();
    Reflect::set(&global, &key, &Object::new()).expect("a browser global");
    let outcome = call_over(&transport, FLEET, CallOptions::default()).await;
    Reflect::delete_property(global.unchecked_ref::<Object>(), &key).expect("restored");
    assert_refused(
        &outcome.expect_err("refused"),
        WORKLOAD_IDENTITY_UNAVAILABLE,
        ErrorCode::Unavailable,
    );
    assert!(host.take().is_empty());
}

#[wasm_bindgen_test]
async fn an_anchored_transport_without_a_client_certificate_dials_no_workload_of_the_fleet() {
    started("an_anchored_transport_without_a_client_certificate_dials_no_workload_of_the_fleet");
    let host = Host::install();
    let policy = Fixed::accepting(ID_OF_B);
    for transport in [anchored(&[CA_A]), policed(&policy)] {
        let error = failed_over(&transport, FLEET).await;
        assert_refused(
            &error,
            WORKLOAD_IDENTITY_UNAVAILABLE,
            ErrorCode::Unavailable,
        );
        assert!(
            api_bones::connect::is_local_peer_refusal(&error),
            "{error:?}"
        );
    }
    assert!(host.take().is_empty());
    assert!(policy.owns().is_empty());
}

#[wasm_bindgen_test]
async fn a_client_certificate_of_the_transport_or_the_request_reaches_the_fleet() {
    started("a_client_certificate_of_the_transport_or_the_request_reaches_the_fleet");
    let host = Host::install();
    host.set("outcome", "reset");
    let presented = presentation();
    let presenting = HttpTransport::presenting(presented.anchor(), presented.identity());
    failed_over(&presenting, FLEET).await;
    let request = http::Request::post(format!("{FLEET}{PROCEDURE}"))
        .extension(presented.clone())
        .body(full_body(bytes::Bytes::from_static(b"{}")))
        .expect("request");
    HttpTransport::fetch()
        .send(request)
        .await
        .err()
        .expect("the host resets the call");
    let seen = host.take();
    assert_eq!(seen.len(), 2);
    for request in &seen {
        assert!(text_of(request, "connect.tcp.tls.cert").is_some());
    }
}

/// The runtime's own exchange in the slot, over a real Postgres server. The
/// Makefile builds the module and names it in `API_BONES_NODE_EXCHANGE`.
struct RealExchange;

impl RealExchange {
    async fn install() -> (Self, String) {
        let outcome = Function::new_no_args(
            r#"const slot = Symbol.for("brefwiz.api-bones.node-exchange");
            return import("file://" + process.env.API_BONES_NODE_EXCHANGE).then((module) => {
                globalThis.previousExchange = globalThis[slot];
                globalThis[slot] = module.createNodeExchange().exchange;
            });"#,
        )
        .call0(&JsValue::NULL)
        .expect("the runtime exchange is imported");
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&outcome))
            .await
            .expect("API_BONES_NODE_EXCHANGE names the built runtime exchange");
        let url = host::env("DATABASE_URL").expect("DATABASE_URL names a Postgres server");
        (Self, url)
    }
}

impl Drop for RealExchange {
    fn drop(&mut self) {
        Function::new_no_args(
            r#"globalThis[Symbol.for("brefwiz.api-bones.node-exchange")] =
                globalThis.previousExchange;"#,
        )
        .call0(&JsValue::NULL)
        .expect("the slot is restored");
    }
}

const SQL_WITHIN: Duration = Duration::from_secs(5);

async fn sql_open(url: &str) -> host::SqlConn {
    let opts = host::SqlOpts {
        application_name: Some("node-wasm".to_owned()),
        connect_timeout: Some(SQL_WITHIN),
        label: "node-wasm".to_owned(),
    };
    host::sql_connect(url, &opts).await.expect("a connection")
}

async fn sql_cell(
    connection: &host::SqlConn,
    sql: &str,
    params: &[Option<&str>],
) -> Option<String> {
    let mut answer = connection
        .query(sql, params, SQL_WITHIN)
        .await
        .expect("an answer");
    answer.rows.remove(0).remove(0)
}

#[wasm_bindgen_test]
async fn values_cross_to_postgres_and_back_as_text() {
    started("values_cross_to_postgres_and_back_as_text");
    let (_exchange, url) = RealExchange::install().await;
    let connection = sql_open(&url).await;
    let answer = connection
        .query(
            "SELECT $1::text AS plain, $2::text AS none, $3::bytea::text AS bytes, \
             $4::int[]::text AS numbers, current_setting('application_name') AS application",
            &[Some("a b"), None, Some("\\x00ff"), Some("{1,2}")],
            SQL_WITHIN,
        )
        .await
        .expect("an answer");
    assert_eq!(
        answer.columns,
        ["plain", "none", "bytes", "numbers", "application"]
    );
    let text = |value: &str| Some(value.to_owned());
    assert_eq!(
        answer.rows,
        [vec![
            text("a b"),
            None,
            text("\\x00ff"),
            text("{1,2}"),
            text("node-wasm")
        ]]
    );
    assert_eq!(answer.affected, Some(1));
    let refused = connection
        .query("SELECT $1::uuid::text", &[Some("no")], SQL_WITHIN)
        .await
        .expect_err("no uuid");
    assert!(
        matches!(&refused, host::SqlError::Server { sqlstate, .. } if sqlstate == "22P02"),
        "{refused}"
    );
    assert_eq!(connection.end().await, None);
}

#[wasm_bindgen_test]
async fn an_advisory_lock_stays_with_its_connection_until_that_is_lost() {
    started("an_advisory_lock_stays_with_its_connection_until_that_is_lost");
    let (_exchange, url) = RealExchange::install().await;
    let holder = sql_open(&url).await;
    let other = sql_open(&url).await;
    let key = [Some("node-wasm-lease")];
    let take = "SELECT pg_try_advisory_lock(hashtext($1::text))::text";
    assert_eq!(sql_cell(&holder, take, &key).await.as_deref(), Some("true"));
    assert_eq!(sql_cell(&other, take, &key).await.as_deref(), Some("false"));
    let pid = sql_cell(&holder, "SELECT pg_backend_pid()::text", &[]).await;
    let ended = sql_cell(
        &other,
        "SELECT pg_terminate_backend($1::int, 5000)::text",
        &[pid.as_deref()],
    )
    .await;
    assert_eq!(ended.as_deref(), Some("true"));
    holder
        .query("SELECT 1::text", &[], SQL_WITHIN)
        .await
        .expect_err("the backend is gone");
    assert!(holder.end().await.is_some(), "the loss is reported");
    assert_eq!(other.end().await, None);
}

#[wasm_bindgen_test]
async fn a_statement_out_of_time_closes_the_connection() {
    started("a_statement_out_of_time_closes_the_connection");
    let (_exchange, url) = RealExchange::install().await;
    let connection = sql_open(&url).await;
    let slow = connection
        .query("SELECT pg_sleep(30)::text", &[], Duration::from_millis(50))
        .await;
    assert_eq!(slow, Err(host::SqlError::Timeout));
    assert!(connection.end().await.is_some(), "the loss is reported");
}

#[wasm_bindgen_test]
async fn a_host_without_a_postgres_client_is_unavailable() {
    started("a_host_without_a_postgres_client_is_unavailable");
    let _host = Host::install();
    let opts = host::SqlOpts::default();
    let absent = host::sql_connect("postgres://nowhere", &opts).await;
    assert!(matches!(absent, Err(host::SqlError::Unavailable)));
    Function::new_no_args(
        r#"globalThis[Symbol.for("brefwiz.api-bones.node-exchange")].sqlConnect =
            () => Promise.reject(Object.assign(new Error("no pg"), { code: "UNAVAILABLE" }));"#,
    )
    .call0(&JsValue::NULL)
    .expect("the host gains sqlConnect");
    let unloaded = host::sql_connect("postgres://nowhere", &opts).await;
    assert!(matches!(unloaded, Err(host::SqlError::Unavailable)));
}

// ---------------------------------------------------------------------------
// An operator: the caller's authorization under a caller's anchor
// ---------------------------------------------------------------------------

#[cfg(feature = "operator-credential")]
mod operator {
    use super::*;
    use api_bones_transport::ServerTrust;

    /// A workload of the fleet, reached with no identity of the caller's.
    const BASE: &str = "https://billing.prod.svc:4440";
    const BEARER: &str = "Bearer opaque-test-value";

    /// A transport whose every request carries `extension`.
    #[derive(Clone)]
    struct Stating<E>(HttpTransport, E);

    impl<E: Clone + Send + Sync + 'static> ClientTransport for Stating<E> {
        type ResponseBody = <HttpTransport as ClientTransport>::ResponseBody;
        type Error = ConnectError;

        fn send(
            &self,
            mut request: http::Request<ClientBody>,
        ) -> BoxFuture<'static, Result<http::Response<Self::ResponseBody>, ConnectError>> {
            request.extensions_mut().insert(self.1.clone());
            self.0.send(request)
        }
    }

    fn bearing() -> CallOptions {
        CallOptions::default().with_header("authorization", BEARER)
    }

    fn stating_trust() -> Stating<ServerTrust> {
        Stating(
            HttpTransport::fetch(),
            ServerTrust::new(&root_anchor(), ID_OF_B),
        )
    }

    async fn refused_stating<E: Clone + Send + Sync + 'static>(
        transport: &Stating<E>,
        base: &str,
        options: CallOptions,
    ) -> ConnectError {
        let config = ClientConfig::new(base.parse::<Uri>().expect("the base URL is a URI"));
        let spec = Spec::client(PROCEDURE, StreamType::Unary);
        let request = StringValue {
            value: "hello".to_owned(),
            ..Default::default()
        };
        call_unary::<_, StringValue, Text>(transport, &config, spec, request, options)
            .await
            .map(|_| ())
            .expect_err("the call fails")
    }

    /// The one request the host saw: the anchor, no certificate, the bearer.
    #[track_caller]
    fn assert_sent_without_certificate(seen: &[JsValue]) {
        assert_eq!(seen.len(), 1, "no identity is read");
        let request = &seen[0];
        let ca = text_of(request, "connect.tcp.tls.ca").expect("the anchor");
        assert_eq!(ca.matches("BEGIN CERTIFICATE").count(), 1);
        assert!(get(request, "connect.tcp.tls.cert").is_null());
        assert!(get(request, "connect.tcp.tls.key").is_null());
        assert_eq!(text_of(request, "check").as_deref(), Some("function"));
        assert_eq!(text_of(request, "destination").as_deref(), Some("function"));
        let sent: Vec<(Option<String>, Option<String>)> =
            js_sys::Array::from(&get(request, "headers"))
                .iter()
                .map(|pair| {
                    let pair = js_sys::Array::from(&pair);
                    (pair.get(0).as_string(), pair.get(1).as_string())
                })
                .collect();
        assert!(
            sent.contains(&(Some("authorization".to_owned()), Some(BEARER.to_owned()))),
            "the bearer did not reach the host: {sent:?}"
        );
    }

    #[wasm_bindgen_test]
    async fn an_operator_call_to_the_fleet_sends_the_bearer_and_no_certificate() {
        started("an_operator_call_to_the_fleet_sends_the_bearer_and_no_certificate");
        let host = Host::install();
        host.set("leaf", LEAF_B);
        host.set("outcome", "chain");
        let transport = HttpTransport::operator(&root_anchor(), Some(ID_OF_B));
        let error = call_over(&transport, BASE, bearing())
            .await
            .expect_err("the host resets the call");
        assert_admitted(&host, &error);
        assert_sent_without_certificate(&host.take());
    }

    #[wasm_bindgen_test]
    async fn a_request_stating_a_server_trust_is_sent_as_an_operator_call() {
        started("a_request_stating_a_server_trust_is_sent_as_an_operator_call");
        let host = Host::install();
        host.set("leaf", LEAF_B);
        host.set("outcome", "chain");
        let transport = stating_trust();
        let error = refused_stating(&transport, BASE, bearing()).await;
        assert_admitted(&host, &error);
        let first = host.take();
        assert_sent_without_certificate(&first);
        // The clones of one trust keep one exchange owner, so its connections.
        let error = refused_stating(&transport.clone(), BASE, bearing()).await;
        assert_admitted(&host, &error);
        let second = host.take();
        assert_eq!(text_of(&first[0], "owner"), text_of(&second[0], "owner"));
    }

    #[wasm_bindgen_test]
    async fn an_operator_takes_an_id_behind_only_an_intermediate_that_holds_it() {
        started("an_operator_takes_an_id_behind_only_an_intermediate_that_holds_it");
        let host = Host::install();
        host.set("outcome", "chain");
        let outside = format!("{LEAF_OUTSIDE},{MID}");
        for (server_id, leaf) in [
            ("spiffe://prod/ns/a/svc/c", LEAF_B),
            ("spiffe://td/o/B/w", outside.as_str()),
        ] {
            host.set("leaf", leaf);
            let transport = HttpTransport::operator(&root_anchor(), Some(server_id));
            let error = call_over(&transport, BASE, bearing())
                .await
                .expect_err("refused");
            let verdict = get(&host.state(), "verdict")
                .as_string()
                .expect("the check refused");
            assert!(verdict.contains(PEER_IDENTITY_REFUSED), "{verdict}");
            assert_refused(&error, PEER_IDENTITY_REFUSED, ErrorCode::Unavailable);
        }
        host.set("leaf", &format!("{LEAF_INSIDE},{MID}"));
        let transport = HttpTransport::operator(&root_anchor(), Some("spiffe://td/o/A/w"));
        let error = call_over(&transport, BASE, bearing())
            .await
            .expect_err("the host resets the call");
        assert_admitted(&host, &error);
    }

    #[wasm_bindgen_test]
    async fn an_operator_call_is_refused_before_the_host_for_any_other_credential_or_destination() {
        started(
            "an_operator_call_is_refused_before_the_host_for_any_other_credential_or_destination",
        );
        let host = Host::install();
        let transport = HttpTransport::operator(&root_anchor(), Some(ID_OF_B));
        let stated = stating_trust();
        for header in ["cookie", "brefwiz-relayed-credential", "x-csrf-token"] {
            let carrying = bearing().with_header(header, "opaque-test-value");
            for error in [
                call_over(&transport, BASE, carrying.clone())
                    .await
                    .expect_err("refused"),
                refused_stating(&stated, BASE, carrying).await,
            ] {
                assert_eq!(error.code, ErrorCode::FailedPrecondition, "{header}");
            }
        }
        let jarred = Stating(transport.clone(), CookieJar::new(BASE).expect("origin"));
        let presenting = Stating(transport.clone(), presentation());
        for error in [
            refused_stating(&jarred, BASE, bearing()).await,
            refused_stating(&presenting, BASE, bearing()).await,
        ] {
            assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error}");
        }
        for transport in [
            anchored(&[CA_A]),
            HttpTransport::ambient_with(Fixed::accepting(ID_OF_B)),
            HttpTransport::operator(&root_anchor(), Some(ID_OF_B)),
        ] {
            let stated = Stating(transport, ServerTrust::new(&root_anchor(), ID_OF_B));
            let error = refused_stating(&stated, BASE, bearing()).await;
            assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error}");
        }
        let transport = HttpTransport::operator(&root_anchor(), Some(ID_OF_B));
        let error = call_over(&transport, "https://peer.example.com", bearing())
            .await
            .expect_err("refused");
        assert_refused(
            &error,
            PEER_DESTINATION_REFUSED,
            ErrorCode::FailedPrecondition,
        );
        let error = call_over(&transport, "http://billing.prod.svc", bearing())
            .await
            .expect_err("refused");
        assert_refused(
            &error,
            INSECURE_ANCHORED_PEER,
            ErrorCode::FailedPrecondition,
        );
        assert!(host.take().is_empty());
    }
}

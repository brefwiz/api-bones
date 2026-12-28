// SPDX-License-Identifier: MIT
//! The call helper on `wasm32`, run in Node by `wasm-bindgen-test-runner`
//! against the real test server (`tests/wasm-server`, started by
//! `make ci-wasm-test`, which exports its base URL in `API_BONES_TEST_SERVER`).
//!
//! The calls go through the helper and `HttpTransport::fetch()`, which in Node
//! sends every request through the host exchange slot
//! (`globalThis[Symbol.for("brefwiz.api-bones.node-exchange")]`). The suite
//! installs a host there that carries each request to the server over
//! plaintext HTTP/2 with `node:http2`: what the helper hands a send (the
//! deadline the transport states, the credential, the abort) is observed
//! where it lands, on the server. The runtime's own exchange is exercised by
//! its suite and by the sdk-call contract.
//!
//! Native targets, and builds without the crate's own `wasm` feature, compile
//! this file to nothing.

#![cfg(all(feature = "wasm", target_arch = "wasm32"))]

#[cfg(feature = "testkit")]
#[path = "call_wasm/relay.rs"]
mod relay;

use std::time::Duration;

use api_bones::connect::Idempotency;
use api_bones_batch::{Credential, CredentialAsk, CredentialSource, Identity};
use api_bones_rt::{Instant, sleep};
use api_bones_sdk::__private::{HostInterface, decode_call_error, promise};
use api_bones_sdk::HostUnavailable;
use api_bones_sdk::call::{AbortFlag, CALL_BUDGET, CallEnv, Store, StoreScope};
use api_bones_sdk::{CANCELED, Error};
use api_bones_transport::HttpTransport;
use api_bones_transport::anchor::ServerAnchor;
use buffa_types::google::protobuf::{Empty, Int64Value, StringValue};
use connectrpc::client::{CallOptions, ClientConfig, call_unary};
use connectrpc::{ConnectError, ErrorCode, HasMessageView, Spec, StreamType};
use futures_util::future::join;
use http::Uri;
use js_sys::{Array, Function, Object, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::wasm_bindgen_test;

const SERVICE: &str = "bones.test.v1.Fetch";
const DELAY: &str = "/bones.test.v1.Fetch/Delay";
const ABORTED: &str = "/bones.test.v1.Fetch/Aborted";

type Text = <StringValue as HasMessageView>::View<'static>;

#[path = "../../api-bones-transport/tests/support/test_server.rs"]
mod test_server;
use test_server::server;
#[path = "../../api-bones-transport/tests/support/tls_fixtures.rs"]
mod tls_fixtures;
use tls_fixtures::{CA_A, CA_B, LEAF_OF_B_ID, client_pair, client_pair_of};

/// The host the suite runs in: an exchange in the slot, unless one is already
/// there, that opens one plaintext HTTP/2 session per request to the test
/// server and closes it with the stream. Aborting the signal or cancelling the
/// body resets the stream with `CANCEL`, so the server sees the request
/// abandoned.
const HOST: &str = r#"
const slot = Symbol.for("brefwiz.api-bones.node-exchange");
if (globalThis[slot] !== undefined) return;
const http2 = process.getBuiltinModule("node:http2");
const abortError = () => new DOMException("the call was aborted", "AbortError");
globalThis[slot] = (request) => new Promise((resolve, reject) => {
  const { signal } = request;
  if (signal.aborted) return reject(abortError());
  const tcp = request.connect.tcp;
  if (tcp === undefined || tcp.tls !== null) {
    return reject(new Error("this test host carries plaintext HTTP/2 only"));
  }
  const session = http2.connect(`http://${tcp.host}:${tcp.port}`);
  const headers = { ":method": request.method, ":path": request.path };
  for (const [name, value] of request.headers) {
    const earlier = headers[name];
    headers[name] = earlier === undefined ? value : [].concat(earlier, value);
  }
  const stream = session.request(headers);
  let open = true;
  let body;
  const fail = (reason) => {
    reject(reason);
    if (open && body !== undefined) body.error(reason);
    open = false;
  };
  const cancel = () => {
    if (!stream.closed) stream.close(http2.constants.NGHTTP2_CANCEL);
  };
  const onAbort = () => {
    cancel();
    fail(abortError());
  };
  signal.addEventListener("abort", onAbort, { once: true });
  session.on("error", fail);
  stream.on("error", fail);
  stream.on("data", (chunk) => {
    if (open) body.enqueue(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength));
  });
  stream.on("end", () => {
    if ((stream.rstCode ?? 0) !== 0) return fail(new Error(`the stream was reset (code ${stream.rstCode})`));
    if (open) {
      open = false;
      body.close();
    }
  });
  stream.on("close", () => {
    signal.removeEventListener("abort", onAbort);
    if (open) fail(new Error(`the stream closed before it ended (code ${stream.rstCode ?? "none"})`));
    session.close();
  });
  stream.on("response", (head) => {
    const out = [];
    for (const [name, value] of Object.entries(head)) {
      if (name.startsWith(":") || value === undefined) continue;
      for (const each of [].concat(value)) out.push([name, String(each)]);
    }
    resolve({
      status: Number(head[":status"]),
      headers: out,
      body: new ReadableStream({
        start(controller) {
          body = controller;
        },
        cancel() {
          open = false;
          cancel();
        },
      }),
    });
  });
  stream.end(request.body);
});
"#;

/// The client configuration for the test server, with [`HOST`] installed so
/// the call has an exchange to go through.
fn config() -> ClientConfig {
    Function::new_no_args(HOST)
        .call0(&JsValue::NULL)
        .expect("the host exchange installs");
    ClientConfig::new(server().parse::<Uri>().expect("the base URL is a URI"))
}

fn millis(value: i64) -> Int64Value {
    Int64Value {
        value,
        ..Default::default()
    }
}

fn credential(subject: &str) -> Credential {
    Credential {
        identity: Identity {
            subject: subject.to_owned(),
            org: "org".to_owned(),
        },
        headers: Vec::new(),
    }
}

fn user(subject: &str) -> impl CredentialSource {
    let credential = credential(subject);
    move |_: CredentialAsk| {
        let answer: Result<Credential, ConnectError> = Ok(credential.clone());
        async move { answer }
    }
}

/// The `Delay` RPC through the call helper: the server answers after `wait`
/// with the `connect-timeout-ms` it saw.
async fn delay(env: &CallEnv, flag: Option<AbortFlag>, wait: i64) -> Result<String, Error> {
    let mut call = env.call(SERVICE, "Delay");
    if let Some(flag) = flag {
        call = call.with_abort(flag);
    }
    call.unary(Idempotency::NoSideEffects, |attempt| async move {
        let transport = attempt.transport(HttpTransport::fetch());
        let options = attempt.options()?;
        let spec = Spec::client(DELAY, StreamType::Unary);
        let response =
            call_unary::<_, Int64Value, Text>(&transport, &config(), spec, millis(wait), options)
                .await?;
        Ok(response.into_owned().value)
    })
    .await
}

/// How many `Delay` requests the server has seen the client abandon.
async fn abandoned() -> usize {
    let spec = Spec::client(ABORTED, StreamType::Unary);
    let transport = HttpTransport::fetch();
    let labels = call_unary::<_, Empty, Text>(
        &transport,
        &config(),
        spec,
        Empty::default(),
        CallOptions::default(),
    )
    .await
    .expect("the server answers the abandoned-request query")
    .into_owned()
    .value;
    labels.split(',').filter(|seen| *seen == "Delay").count()
}

/// Waits, bounded, until the server has noticed one more abandoned `Delay`.
async fn await_abandoned(before: usize) {
    for _ in 0..50 {
        if abandoned().await > before {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("the server never saw a `Delay` request abandoned");
}

/// A JS `AbortController` and its signal.
fn controller() -> (JsValue, web_sys::AbortSignal) {
    let constructor: Function =
        Reflect::get(&js_sys::global(), &JsValue::from_str("AbortController"))
            .expect("Node has AbortController")
            .dyn_into()
            .expect("AbortController is a constructor");
    let controller =
        Reflect::construct(&constructor, &Array::new()).expect("an AbortController is made");
    let signal = Reflect::get(&controller, &JsValue::from_str("signal"))
        .expect("a controller has a signal")
        .dyn_into()
        .expect("the signal is an AbortSignal");
    (controller, signal)
}

fn fire(controller: &JsValue) {
    Reflect::get(controller, &JsValue::from_str("abort"))
        .expect("a controller aborts")
        .dyn_into::<Function>()
        .expect("abort is a function")
        .call0(controller)
        .expect("the controller aborts");
}

#[wasm_bindgen_test]
async fn the_server_sees_the_call_budget_as_the_time_remaining() {
    let env = CallEnv::new(user("a"));
    let stated: u64 = delay(&env, None, 30)
        .await
        .expect("the call finishes inside its budget")
        .parse()
        .expect("the server saw a connect-timeout-ms header");
    let budget = u64::try_from(CALL_BUDGET.as_millis()).expect("the budget fits");
    assert!(
        (budget - 1_000..=budget).contains(&stated),
        "{stated} ms is not the time left of the call budget"
    );
}

#[wasm_bindgen_test]
async fn an_identity_that_changed_sends_nothing_and_says_so() {
    let reads = std::rc::Rc::new(std::cell::Cell::new(0_u32));
    let seen = std::rc::Rc::clone(&reads);
    let env = CallEnv::new(move |_: CredentialAsk| {
        let n = seen.get();
        seen.set(n + 1);
        let answer: Result<Credential, ConnectError> =
            Ok(credential(if n == 0 { "a" } else { "b" }));
        async move { answer }
    });
    let before = abandoned().await;
    let refusal = delay(&env, None, 30).await.expect_err("refused");
    assert_eq!(refusal.code, api_bones_sdk::IDENTITY_CHANGED);
    assert_eq!(abandoned().await, before);
}

#[wasm_bindgen_test]
async fn an_abort_signal_cancels_the_call_and_aborts_its_fetch() {
    let before = abandoned().await;
    let (controller, signal) = controller();
    let flag = AbortFlag::from_signal(Some(&signal));
    let env = CallEnv::new(user("a"));
    let started = Instant::now();
    let (result, ()) = join(delay(&env, Some(flag), 10_000), async {
        sleep(Duration::from_millis(200)).await;
        fire(&controller);
    })
    .await;
    assert_eq!(result.expect_err("canceled").code, CANCELED);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    await_abandoned(before).await;
}

#[wasm_bindgen_test]
async fn a_signal_aborted_before_the_call_sends_nothing() {
    let before = abandoned().await;
    let (controller, signal) = controller();
    fire(&controller);
    let flag = AbortFlag::from_signal(Some(&signal));
    let env = CallEnv::new(user("a"));
    let refusal = delay(&env, Some(flag), 30).await.expect_err("canceled");
    assert_eq!(refusal.code, CANCELED);
    assert_eq!(abandoned().await, before);
}

/// The error an export's promise rejected with.
async fn rejection(promise: js_sys::Promise) -> Error {
    let bytes = JsFuture::from(promise).await.expect_err("rejected");
    decode_call_error(&js_sys::Uint8Array::new(&bytes).to_vec()).expect("a call error")
}

#[wasm_bindgen_test]
async fn an_export_aborted_before_its_call_takes_the_signal_rejects_canceled_without_wire() {
    let (controller, signal) = controller();
    let env = CallEnv::new(user("a"));
    let before_the_call = async move {
        sleep(Duration::from_secs(10)).await;
        delay(&env, None, 30)
            .await
            .map(|label| JsValue::from_str(&label))
    };
    let started = Instant::now();
    let (refusal, ()) = join(rejection(promise(Some(signal), before_the_call)), async {
        sleep(Duration::from_millis(200)).await;
        fire(&controller);
    })
    .await;
    assert_eq!(refusal.code, CANCELED);
    assert_eq!(refusal.wire(), None);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[wasm_bindgen_test]
async fn the_call_an_export_makes_takes_its_signal_and_answers_the_abort_itself() {
    let before = abandoned().await;
    let (controller, signal) = controller();
    let env = CallEnv::new(user("a"));
    let returned = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = std::rc::Rc::clone(&returned);
    let export = async move {
        let outcome = delay(&env, None, 10_000).await;
        // Reached only when the call returned: a dropped export stops above.
        seen.set(true);
        outcome.map(|label| JsValue::from_str(&label))
    };
    let (refusal, ()) = join(rejection(promise(Some(signal), export)), async {
        sleep(Duration::from_millis(200)).await;
        fire(&controller);
    })
    .await;
    assert_eq!(refusal.code, CANCELED);
    assert!(returned.get());
    await_abandoned(before).await;
}

#[wasm_bindgen_test]
async fn a_call_without_a_signal_is_never_canceled() {
    let flag = AbortFlag::from_signal(None);
    assert!(!flag.is_aborted());
    let env = CallEnv::new(user("a"));
    delay(&env, Some(flag), 30).await.expect("answered");
}

struct Probe {
    canceled: std::rc::Rc<std::cell::Cell<bool>>,
}

impl api_bones_sdk::__private::Opened for Probe {
    fn cancel(&self) {
        self.canceled.set(true);
    }

    fn span(&self) -> Option<String> {
        Some("span".to_owned())
    }
}

#[wasm_bindgen_test]
async fn a_lazy_handle_canceled_before_its_first_read_refuses_that_read_unopened() {
    let started = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = started.clone();
    let lazy = api_bones_sdk::__private::Lazy::new(async move {
        seen.set(true);
        Ok(Probe {
            canceled: std::rc::Rc::default(),
        })
    });
    lazy.cancel();
    let refusal = lazy.open().await.err().expect("canceled");
    assert_eq!(refusal.code, CANCELED);
    assert!(!started.get(), "the opening call never started");
    assert!(lazy.open().await.expect("closed").is_none());
}

#[wasm_bindgen_test]
async fn a_lazy_handle_has_no_span_before_it_opens_and_one_after() {
    let lazy = api_bones_sdk::__private::Lazy::new(async {
        Ok(Probe {
            canceled: std::rc::Rc::default(),
        })
    });
    assert_eq!(lazy.span(), None);
    lazy.open().await.expect("opened").expect("a handle");
    assert_eq!(lazy.span().as_deref(), Some("span"));
}

#[wasm_bindgen_test]
async fn a_second_read_while_the_first_opens_is_refused_busy() {
    let canceled = std::rc::Rc::new(std::cell::Cell::new(false));
    let flag = canceled.clone();
    let lazy = api_bones_sdk::__private::Lazy::new(async move {
        sleep(Duration::from_millis(30)).await;
        Ok(Probe { canceled: flag })
    });
    let (first, second) = join(lazy.open(), lazy.open()).await;
    assert!(first.expect("opened").is_some());
    assert_eq!(second.err().expect("busy").code, api_bones_sdk::HANDLE_BUSY);
    assert!(!canceled.get());
}

/// A browser host whose members are the JS `members`, as an object literal body.
fn host(members: &str) -> JsValue {
    Function::new_no_args(&format!("return {{ {members} }};"))
        .call0(&JsValue::NULL)
        .expect("the host object is built")
}

fn member(host: &JsValue, name: &str) -> JsValue {
    Reflect::get(host, &JsValue::from_str(name)).expect("the host has the member")
}

#[wasm_bindgen_test]
fn a_script_address_is_refused_before_the_host_navigates() {
    let host = host("anonymous: true, moved: [], navigate(href) { this.moved.push(href) }");
    let env = CallEnv::from_host(host.clone());
    let refused = env.navigate("java\tscript:alert(1)").expect_err("refused");
    assert_eq!(refused.platform, "VALIDATION_FAILED");
    env.navigate("/login").expect("taken");
    let moved = Array::from(&member(&host, "moved"));
    assert_eq!(moved.length(), 1);
    assert_eq!(moved.get(0).as_string().as_deref(), Some("/login"));
}

#[wasm_bindgen_test]
async fn a_host_without_a_credential_function_fails_closed_naming_why() {
    let env = CallEnv::from_host(host("credential: 1"));
    let refusal = delay(&env, None, 30).await.expect_err("refused");
    assert!(refusal.message.contains("is not a function"), "{refusal:?}");
}

#[wasm_bindgen_test]
async fn a_host_credential_that_throws_synchronously_is_unavailable() {
    let env = CallEnv::from_host(host("credential() { throw new Error('boom'); }"));
    let refusal = delay(&env, None, 30).await.expect_err("refused");
    assert!(refusal.message.contains("could not answer"), "{refusal:?}");
}

#[wasm_bindgen_test]
async fn a_host_credential_that_rejects_is_unavailable() {
    let env = CallEnv::from_host(host("credential: () => Promise.reject(new Error('no'))"));
    let refusal = delay(&env, None, 30).await.expect_err("refused");
    assert!(refusal.message.contains("could not answer"), "{refusal:?}");
}

#[wasm_bindgen_test]
async fn a_host_credential_that_answers_a_non_bytes_value_is_refused() {
    let env = CallEnv::from_host(host("credential: () => 'text'"));
    let refusal = delay(&env, None, 30).await.expect_err("refused");
    assert!(refusal.message.contains("is not bytes"), "{refusal:?}");
}

#[wasm_bindgen_test]
async fn a_settled_credential_read_leaves_the_host_signal_unaborted() {
    let host = host(
        "credential(refresh, signal) { this.signal = signal; return Promise.resolve(new Uint8Array()); }",
    );
    let env = CallEnv::from_host(host.clone());
    delay(&env, None, 30)
        .await
        .expect_err("an empty answer names nothing");
    let signal: web_sys::AbortSignal = member(&host, "signal").dyn_into().expect("a signal");
    assert!(!signal.aborted());
}

#[wasm_bindgen_test]
async fn a_call_canceled_while_its_credential_is_awaited_aborts_the_host_signal() {
    let host =
        host("credential(refresh, signal) { this.signal = signal; return new Promise(() => {}); }");
    let env = CallEnv::from_host(host.clone());
    let (controller, signal) = controller();
    let flag = AbortFlag::from_signal(Some(&signal));
    let (result, ()) = join(delay(&env, Some(flag), 30), async {
        sleep(Duration::from_millis(100)).await;
        fire(&controller);
    })
    .await;
    assert_eq!(result.expect_err("canceled").code, CANCELED);
    let seen: web_sys::AbortSignal = member(&host, "signal").dyn_into().expect("a signal");
    assert!(seen.aborted());
}

/// A Web Storage object over a `Map`, as the JS expression of a host member.
const MAP_STORE: &str = "(() => { const entries = new Map(); return { entries, \
    getItem(key) { return this.entries.get(key) ?? null; }, \
    setItem(key, value) { this.entries.set(key, value); }, \
    removeItem(key) { this.entries.delete(key); } }; })()";

/// The `scope` store of the env `host` describes, bound to a server and a
/// surface.
fn store(host: &JsValue, scope: StoreScope) -> Result<Store, Error> {
    let (_, env) = CallEnv::from_host(host.clone())
        .at("http://localhost:8080/public")
        .expect("a base address");
    env.with_surface("sdk-call").store(scope)
}

fn assert_no_storage<T>(result: Result<T, Error>) {
    assert_eq!(
        result.err().expect("refused").code,
        "HOST_CAPABILITY_UNAVAILABLE"
    );
}

#[wasm_bindgen_test]
fn each_store_of_a_host_holds_its_own_partitioned_keys() {
    let host = host(&format!("durableStore: {MAP_STORE}, tabStore: {MAP_STORE}"));
    let durable = store(&host, StoreScope::Durable).expect("durable");
    let tab = store(&host, StoreScope::Tab).expect("tab");
    assert_eq!(durable.get("k").expect("read"), None);
    durable.put("k", "kept").expect("written");
    assert_eq!(durable.get("k").expect("read").as_deref(), Some("kept"));
    assert_eq!(tab.get("k").expect("read"), None);
    let entries: js_sys::Map = member(&member(&host, "durableStore"), "entries")
        .dyn_into()
        .expect("a map");
    let key = JsValue::from_str("brefwiz.api-bones/v1/http://localhost:8080/sdk-call/k");
    assert_eq!(entries.get(&key).as_string().as_deref(), Some("kept"));
    durable.remove("k").expect("removed");
    assert_eq!(entries.size(), 0);
}

#[wasm_bindgen_test]
fn a_host_that_supplies_no_store_refuses_it() {
    for members in [
        "anonymous: true",
        "durableStore: null, tabStore: undefined",
        "durableStore: 'text', tabStore: 1",
        "get durableStore() { throw new Error('SecurityError'); }, \
         get tabStore() { throw new Error('SecurityError'); }",
    ] {
        let host = host(members);
        for scope in [StoreScope::Durable, StoreScope::Tab] {
            assert_no_storage(store(&host, scope));
        }
    }
}

#[wasm_bindgen_test]
fn a_store_whose_access_fails_refuses_every_operation() {
    for members in [
        "durableStore: {}",
        "durableStore: { getItem() { throw new Error('SecurityError'); }, \
         setItem() { throw new Error('QuotaExceededError'); }, \
         removeItem() { throw new Error('SecurityError'); } }",
    ] {
        let durable = store(&host(members), StoreScope::Durable).expect("a store");
        assert_no_storage(durable.get("k"));
        assert_no_storage(durable.put("k", "v"));
        assert_no_storage(durable.remove("k"));
    }
    let numbers = store(
        &host("durableStore: { getItem: () => 1 }"),
        StoreScope::Durable,
    );
    assert_no_storage(numbers.expect("a store").get("k"));
}

/// The members of a host with a store, a channel and resume events that keeps
/// what the core did with them.
fn signalling_host() -> JsValue {
    host(&format!(
        "durableStore: {MAP_STORE}, opened: [], told: 0, unsubscribed: 0, \
         channel(name) {{ this.opened.push(name); \
         return this.line = {{ closed: 0, onmessage: null, postMessage() {{}}, \
         close() {{ this.closed += 1; }} }}; }}, \
         onResume(listener) {{ this.resume = listener; \
         return () => {{ this.unsubscribed += 1; }}; }}, \
         unauthenticated() {{ this.told += 1; }}"
    ))
}

fn count(of: &JsValue, name: &str) -> u32 {
    format!("{}", member(of, name).as_f64().expect("a number"))
        .parse()
        .expect("a count")
}

fn invoke(of: &JsValue, name: &str, argument: &JsValue) {
    let function: Function = member(of, name).dyn_into().expect("a function");
    function.call1(of, argument).expect("called");
}

/// Gives the page a CSRF token for the origin of the signalling envs.
fn seed_csrf_token() {
    js_sys::eval(
        "((globalThis[Symbol.for('brefwiz.api-bones.page-shared')] ??= {}).csrfTokens ??= {})\
         ['http://localhost:8080'] = 'old'",
    )
    .expect("seeded");
}

/// The CSRF token the page holds for that origin.
fn csrf_token() -> JsValue {
    js_sys::eval(
        "globalThis[Symbol.for('brefwiz.api-bones.page-shared')].csrfTokens\
         ['http://localhost:8080']",
    )
    .expect("read")
}

#[wasm_bindgen_test]
fn the_envs_of_one_host_learn_of_an_end_once_and_close_what_they_opened() {
    let host = signalling_host();
    let (_, first) = CallEnv::from_host(host.clone())
        .at("http://localhost:8080/api")
        .expect("a base address");
    let (_, second) = CallEnv::from_host(host.clone())
        .at("http://localhost:8080/api")
        .expect("a base address");
    let opened: Array = member(&host, "opened").dyn_into().expect("an array");
    assert_eq!(opened.length(), 1);
    assert_eq!(
        opened.get(0).as_string().as_deref(),
        Some("brefwiz.api-bones/v1/http://localhost:8080")
    );

    seed_csrf_token();
    // `HostSignal { session_ended { epoch: 3 } }`.
    let signal: JsValue = js_sys::Uint8Array::from(&[0x0a, 0x02, 0x08, 0x03][..]).into();
    let line = member(&host, "line");
    invoke(&line, "onmessage", &signal);
    invoke(&line, "onmessage", &signal);
    invoke(&line, "onmessage", &JsValue::from_str("noise"));
    assert_eq!(count(&host, "told"), 1);
    assert!(csrf_token().is_undefined());

    // A newer stored epoch ends the session again on resume. The host is not
    // told a second time: no call with credentials has succeeded since.
    seed_csrf_token();
    let entries: js_sys::Map = member(&member(&host, "durableStore"), "entries")
        .dyn_into()
        .expect("a map");
    entries.set(
        &JsValue::from_str("brefwiz.api-bones/v1/http://localhost:8080/session-epoch"),
        &JsValue::from_str("4"),
    );
    invoke(&host, "resume", &JsValue::UNDEFINED);
    invoke(&host, "resume", &JsValue::UNDEFINED);
    assert!(csrf_token().is_undefined());
    assert_eq!(count(&host, "told"), 1);

    drop(first);
    assert_eq!(count(&line, "closed"), 0);
    drop(second);
    assert_eq!(count(&line, "closed"), 1);
    assert_eq!(count(&host, "unsubscribed"), 1);
}

/// What binding the env of a host stating the `clientIdentity` `stated` to an
/// https server is refused with; `None` when it binds.
fn identity_refusal(stated: &str) -> Option<Error> {
    CallEnv::from_host(host(&format!("anonymous: true, clientIdentity: {stated}")))
        .at("https://widgets.example")
        .err()
}

#[wasm_bindgen_test]
fn a_host_stating_no_client_identity_binds_without_one() {
    assert!(identity_refusal("undefined").is_none());
    assert!(identity_refusal("null").is_none());
}

#[wasm_bindgen_test]
fn a_client_identity_without_its_members_as_text_binds_no_server() {
    for stated in [
        "'pem'",
        "{}",
        "{ chainPem: 'c', keyPem: 'k' }",
        "{ chainPem: 'c', keyPem: 1, trustPem: 't' }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', peerSpiffeIds: 7 }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', peerSpiffeIds: 'spiffe://a' }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', peerSpiffeIds: [7] }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', peerSpiffeIds: ['spiffe://a', null] }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', peerSpiffeIds: new Array(1) }",
        "{ get chainPem() { throw new Error('no') }, keyPem: 'k', trustPem: 't' }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', peerSpiffeId: 'spiffe://a' }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', peerSpiffeIds: ['spiffe://a'], serverName: 'a' }",
        "{ chainPem: 'c', keyPem: 'k', trustPem: 't', [Symbol('pin')]: 'spiffe://a' }",
    ] {
        let refused = identity_refusal(stated).expect(stated);
        assert!(
            refused.message.contains("clientIdentity must hold"),
            "{stated}: {refused:?}"
        );
    }
}

#[wasm_bindgen_test]
fn a_client_identity_of_unusable_pem_is_refused_without_repeating_it() {
    let refused = identity_refusal(
        "{ chainPem: 'secret-chain', keyPem: 'secret-key', trustPem: 'secret-trust', peerSpiffeIds: null }",
    )
    .expect("refused");
    assert!(
        !refused.message.contains("clientIdentity must hold"),
        "{refused:?}"
    );
    assert!(!format!("{refused:?}").contains("secret-"), "{refused:?}");
}

/// The env of a host that calls as the anonymous identity and presents a client
/// certificate to a server `CA_A` vouches for.
fn presenting_env() -> CallEnv {
    let identity = stated_identity(client_pair());
    let stated = host("anonymous: true");
    Reflect::set(&stated, &"clientIdentity".into(), &identity).expect("a member is set");
    CallEnv::from_host(stated)
}

/// An exchange in front of the one in the slot: it keeps the TLS material of
/// every request to `name` and fails it, and carries every other request on.
const CAPTURE: &str = r#"
const slot = Symbol.for("brefwiz.api-bones.node-exchange");
const carried = globalThis[slot];
const seen = [];
globalThis[slot] = (request) => {
  if (request.connect.tcp?.host !== name) return carried(request);
  seen.push(request.connect.tcp.tls);
  return Promise.reject(new Error("captured"));
};
return seen;
"#;

/// One call of `env` to `base`, which the exchange fails.
async fn send_to(env: &CallEnv, base: &str) {
    let (config, env) = env.at(base).expect("bound");
    env.call(SERVICE, "Delay")
        .unary(Idempotency::NonIdempotent, |attempt| {
            let config = config.clone();
            async move {
                let transport = attempt.transport(HttpTransport::fetch());
                let options = attempt.options()?;
                let spec = Spec::client(DELAY, StreamType::Unary);
                let response = call_unary::<_, Int64Value, Text>(
                    &transport,
                    &config,
                    spec,
                    millis(0),
                    options,
                )
                .await?;
                Ok(response.into_owned().value)
            }
        })
        .await
        .expect_err("the exchange fails the call");
}

fn any_pin() -> std::sync::Arc<dyn api_bones_transport::PeerPolicy> {
    let ids = std::collections::BTreeSet::from(["spiffe://prod/svc/trusted".to_owned()]);
    let pin = api_bones_transport::PeerPin::new(std::sync::Arc::new(ids)).expect("a SPIFFE ID");
    std::sync::Arc::new(pin)
}

#[wasm_bindgen_test]
async fn a_trusting_env_hands_the_node_exchange_the_new_anchor_and_the_same_certificate() {
    const NAME: &str = "trusting.peer.test";
    let held = presenting_env();
    let trusting = held.trusting(CA_B, any_pin()).expect("trusted");
    // Installs the suite's host, which the capture stands in front of.
    config();
    let seen: Array = Function::new_with_args("name", CAPTURE)
        .call1(&JsValue::NULL, &NAME.into())
        .expect("the capture installs")
        .unchecked_into();
    let base = format!("https://{NAME}");
    send_to(&held, &base).await;
    let before = seen.length();
    send_to(&trusting, &base).await;
    assert!(before > 0 && seen.length() > before);
    let material = |index: u32, name: &str| {
        member(&seen.get(index), name)
            .as_string()
            .expect("PEM text")
    };
    let squashed = |pem: &str| pem.split_whitespace().collect::<String>();
    assert_eq!(squashed(&material(0, "ca")), squashed(CA_A));
    assert_eq!(squashed(&material(before, "ca")), squashed(CA_B));
    assert_eq!(material(before, "cert"), material(0, "cert"));
}

#[wasm_bindgen_test]
fn a_host_that_is_a_browser_refuses_trusting() {
    let env = presenting_env();
    let global: JsValue = js_sys::global().into();
    let key = JsValue::from_str("window");
    Reflect::set(&global, &key, &Object::new()).expect("a browser global");
    let refused = env.trusting(CA_B, any_pin());
    Reflect::delete_property(global.unchecked_ref::<Object>(), &key).expect("restored");
    let refused = refused.expect_err("refused");
    assert_eq!(
        refused.connect_code.as_wire(),
        "invalid_argument",
        "{refused:?}"
    );
}

/// What the interface `source`, a JavaScript expression, answers `claim`.
fn claimed(source: &str) -> bool {
    let claims = Function::new_no_args(&format!("return {source};"))
        .call0(&JsValue::NULL)
        .expect("host");
    HostInterface::new(claims).ask_bool("claim", &[JsValue::from_str("w1")])
}

#[wasm_bindgen_test]
fn a_host_interface_answers_what_its_method_returns() {
    assert!(claimed("{ claim: (id) => id === 'w1' }"));
    assert!(!claimed("{ claim: () => false }"));
    assert!(claimed(
        "new (class { constructor() { this.held = 'w1'; } claim(id) { return id === this.held; } })()"
    ));
}

/// What the interface `source`, a JavaScript expression, answers a method
/// that may refuse.
fn tried(source: &str) -> Result<bool, HostUnavailable> {
    let claims = Function::new_no_args(&format!("return {source};"))
        .call0(&JsValue::NULL)
        .expect("host");
    HostInterface::new(claims).try_ask_bool("claim", &[JsValue::from_str("w1")])
}

#[wasm_bindgen_test]
fn a_fallible_host_interface_answers_the_boolean_its_method_returns() {
    assert_eq!(tried("{ claim: (id) => id === 'w1' }"), Ok(true));
    assert_eq!(tried("{ claim: () => false }"), Ok(false));
}

#[wasm_bindgen_test]
fn a_fallible_host_interface_that_cannot_answer_is_unavailable() {
    for host in [
        "{ claim: () => { throw new Error('secret'); } }",
        "{ claim: () => Promise.reject(new Error('secret')) }",
        "{ claim: () => Promise.resolve(true) }",
        "{ claim: () => 'true' }",
        "{ claim: () => 1 }",
        "{ claim: () => undefined }",
        "{ claim: () => ({ get then() { throw new Error('secret'); } }) }",
        "{}",
        "null",
    ] {
        assert_eq!(tried(host), Err(HostUnavailable), "{host}");
    }
}

#[wasm_bindgen_test]
fn a_thenable_a_host_interface_returns_is_handled_by_both_asks() {
    let source = "(() => { const claims = { handled: 0, claim: () => ({ then: (a, b) => { \
                  if (typeof a === 'function' && typeof b === 'function') claims.handled += 1; \
                  } }) }; return claims; })()";
    let claims = Function::new_no_args(&format!("return {source};"))
        .call0(&JsValue::NULL)
        .expect("host");
    let asked = HostInterface::new(claims.clone());
    assert!(!asked.ask_bool("claim", &[]));
    assert_eq!(asked.try_ask_bool("claim", &[]), Err(HostUnavailable));
    let handled = Reflect::get(&claims, &JsValue::from_str("handled")).expect("count");
    assert_eq!(handled.as_f64(), Some(2.0));
}

#[wasm_bindgen_test]
fn a_host_interface_receives_its_arguments_exactly_and_in_order() {
    let claims = Function::new_no_args(
        "return { claim: (id, at, fresh, tag, ...rest) => id === 'w1' \
         && at === 1900000000000000123n && fresh === true \
         && tag instanceof Uint8Array && tag.join() === '7,9' && rest.length === 0 };",
    )
    .call0(&JsValue::NULL)
    .expect("host");
    assert!(HostInterface::new(claims).ask_bool(
        "claim",
        &[
            JsValue::from_str("w1"),
            JsValue::from(1_900_000_000_000_000_123_i64),
            JsValue::from_bool(true),
            js_sys::Uint8Array::from([7_u8, 9].as_slice()).into(),
        ],
    ));
}

#[wasm_bindgen_test]
fn a_host_interface_is_no_for_every_answer_that_is_not_the_boolean_true() {
    for answer in [
        "'true'",
        "1",
        "{}",
        "new Boolean(true)",
        "Promise.resolve(true)",
        "{ then: (resolve) => resolve(true) }",
        "undefined",
        "null",
    ] {
        assert!(
            !claimed(&format!("{{ claim: () => ({answer}) }}")),
            "{answer}"
        );
    }
}

#[wasm_bindgen_test]
fn a_host_interface_is_no_when_its_method_cannot_be_asked() {
    for source in [
        "null",
        "undefined",
        "true",
        "'claim'",
        "Object.assign(() => {}, { claim: () => true })",
        "{}",
        "{ claim: true }",
        "{ get claim() { throw new Error('unreadable') } }",
        "{ claim: () => { throw new Error('refused') } }",
    ] {
        assert!(!claimed(source), "{source}");
    }
}

/// The host interface the JavaScript expression `source` builds, and the
/// object itself.
fn sourced(source: &str) -> (HostInterface, JsValue) {
    let held = Function::new_no_args(&format!("return {source};"))
        .call0(&JsValue::NULL)
        .expect("host");
    (HostInterface::new(held.clone()), held)
}

/// What the interface `source` answers `read` of `w1`.
async fn read(source: &str) -> Result<Vec<u8>, HostUnavailable> {
    sourced(source)
        .0
        .ask_bytes("read", &[JsValue::from_str("w1")])
        .await
}

#[wasm_bindgen_test]
async fn a_bytes_host_interface_answers_bytes_at_once_or_later() {
    for host in [
        "{ read: (id) => id === 'w1' ? new Uint8Array([7, 9]) : null }",
        "{ read: async () => new Uint8Array([7, 9]) }",
        "{ read: () => ({ then: (resolve) => resolve(new Uint8Array([7, 9])) }) }",
        "new (class { held = new Uint8Array([7, 9]); read() { return this.held; } })()",
        "{ read: () => new (class extends Uint8Array {})([7, 9]) }",
    ] {
        assert_eq!(read(host).await, Ok(vec![7, 9]), "{host}");
    }
}

#[wasm_bindgen_test]
async fn a_bytes_host_interface_that_cannot_answer_is_unavailable() {
    for host in [
        "{ read: () => { throw new Error('secret'); } }",
        "{ read: () => Promise.reject(new Error('secret')) }",
        "{ read: () => Promise.resolve('secret') }",
        "{ read: async () => [7, 9] }",
        "{ read: () => 'secret' }",
        "{ read: () => new Uint8Array([7]).buffer }",
        "{ read: () => new Uint8ClampedArray([7]) }",
        "{ read: () => Object.create(Uint8Array.prototype) }",
        "{ read: () => undefined }",
        "{ read: () => ({ get then() { throw new Error('secret'); } }) }",
        "{ read: () => ({ then: () => { throw new Error('secret'); } }) }",
        "{ get read() { throw new Error('secret'); } }",
        "{ read: true }",
        "{}",
        "null",
    ] {
        assert_eq!(read(host).await, Err(HostUnavailable), "{host}");
    }
}

/// What the interface `source` answers `read` of `w1` as a message.
async fn read_message(source: &str) -> Result<String, HostUnavailable> {
    sourced(source)
        .0
        .ask_message::<StringValue>("read", &[JsValue::from_str("w1")])
        .await
        .map(|message| message.value)
}

#[wasm_bindgen_test]
async fn a_message_host_interface_answers_the_message_its_bytes_encode() {
    for host in [
        "{ read: () => new Uint8Array([10, 2, 111, 107]) }",
        "{ read: async () => new Uint8Array([10, 2, 111, 107]) }",
    ] {
        assert_eq!(read_message(host).await.as_deref(), Ok("ok"), "{host}");
    }
}

#[wasm_bindgen_test]
async fn a_message_host_interface_that_cannot_answer_is_unavailable() {
    for host in [
        // A truncated field, a field the message lacks and a wrong wire type.
        "{ read: () => new Uint8Array([10, 5, 111]) }",
        "{ read: () => new Uint8Array([10, 2, 111, 107, 16, 1]) }",
        "{ read: () => new Uint8Array([8, 1]) }",
        "{ read: () => new Uint8Array([255]) }",
        "{ read: () => ({ value: 'secret' }) }",
        "{ read: () => 'secret' }",
        "{ read: () => { throw new Error('secret'); } }",
        "{ read: () => Promise.reject(new Error('secret')) }",
        "{}",
        "null",
    ] {
        assert_eq!(read_message(host).await, Err(HostUnavailable), "{host}");
    }
}

#[wasm_bindgen_test]
async fn a_dropped_bytes_ask_aborts_the_signal_its_host_was_passed_last() {
    let (asked, held) = sourced(
        "(() => { const held = { read: (id, signal, ...rest) => { held.signal = signal; \
         held.shape = id === 'w1' && rest.length === 0; return new Promise(() => {}); } }; \
         return held; })()",
    );
    let ask = asked.ask_bytes("read", &[JsValue::from_str("w1")]);
    drop(futures_util::future::select(ask, Box::pin(sleep(Duration::from_millis(5)))).await);
    assert_eq!(member(&held, "shape").as_bool(), Some(true));
    assert_eq!(
        member(&member(&held, "signal"), "aborted").as_bool(),
        Some(true)
    );
}

#[wasm_bindgen_test]
async fn a_settled_bytes_ask_never_aborts_its_signal() {
    for answer in [
        "return new Uint8Array();",
        "return Promise.reject(new Error('secret'));",
        "throw new Error('secret');",
    ] {
        let (asked, held) = sourced(&format!(
            "(() => {{ const held = {{ read: (signal) => {{ held.signal = signal; {answer} }} }}; \
             return held; }})()"
        ));
        drop(asked.ask_bytes("read", &[]).await);
        assert_eq!(
            member(&member(&held, "signal"), "aborted").as_bool(),
            Some(false),
            "{answer}"
        );
    }
}

/// An exchange that notes the certificate of every request to `name`, asks the
/// request's peer check about `leaf` and fails the request.
const PEER_CHECKED: &str = r#"
const slot = Symbol.for("brefwiz.api-bones.node-exchange");
const carried = globalThis[slot];
const seen = [];
globalThis[slot] = (request) => {
  if (request.connect.tcp?.host !== name) return carried(request);
  const der = Uint8Array.from(atob(leaf), (c) => c.charCodeAt(0));
  const verdict = String(request.peerAdmissible([der]));
  seen.push({ cert: request.connect.tcp.tls.cert, verdict });
  return Promise.reject(new Error("captured"));
};
return seen;
"#;

fn peer_checked(name: &str) -> Array {
    // Installs the suite's host, which the check stands in front of.
    config();
    Function::new_with_args("name, leaf", PEER_CHECKED)
        .call2(&JsValue::NULL, &name.into(), &LEAF_OF_B_ID.into())
        .expect("the check installs")
        .unchecked_into()
}

/// The SPIFFE ID of [`LEAF_OF_B_ID`], and one of the same length.
const FIRST_ID: &str = "spiffe://prod/ns/a/svc/b";
const NEXT_ID: &str = "spiffe://prod/ns/a/svc/d";

/// [`LEAF_OF_B_ID`] with `id` written over its own SPIFFE ID.
fn leaf_naming(id: &str) -> String {
    Function::new_with_args(
        "leaf, held, named",
        "return Buffer.from(Buffer.from(leaf, 'base64').toString('latin1').replace(held, named), 'latin1').toString('base64');",
    )
    .call3(
        &JsValue::NULL,
        &LEAF_OF_B_ID.into(),
        &FIRST_ID.into(),
        &id.into(),
    )
    .expect("the leaf is rewritten")
    .as_string()
    .expect("base64 text")
}

/// A `clientIdentity` of the certificate chain and key `pair`.
fn stated_identity([chain, key]: [String; 2]) -> Object {
    let identity = Object::new();
    for (name, pem) in [
        ("chainPem", chain.as_str()),
        ("keyPem", key.as_str()),
        ("trustPem", CA_A),
    ] {
        Reflect::set(&identity, &name.into(), &pem.into()).expect("a member is set");
    }
    identity
}

async fn post_over(transport: &HttpTransport, name: &str) -> ConnectError {
    let base: Uri = format!("https://{name}").parse().expect("a URI");
    call_unary::<_, Int64Value, Text>(
        transport,
        &ClientConfig::new(base),
        Spec::client(DELAY, StreamType::Unary),
        millis(0),
        CallOptions::default(),
    )
    .await
    .map(drop)
    .expect_err("the exchange fails the call")
}

fn text_member(value: &JsValue, name: &str) -> String {
    member(value, name).as_string().expect("text")
}

#[wasm_bindgen_test]
async fn a_presenting_transport_presents_the_identity_the_host_states_at_each_request() {
    const NAME: &str = "rotating.peer.test";
    let stated = host("anonymous: true");
    let identity = JsValue::from_str("clientIdentity");
    Reflect::set(
        &stated,
        &identity,
        &stated_identity(client_pair_of(&leaf_naming(FIRST_ID))),
    )
    .expect("a member is set");
    let env = CallEnv::from_host(stated.clone());
    let anchor = ServerAnchor::from_pem(CA_A.as_bytes()).expect("an anchor");
    let transport = env
        .presenting_transport(&anchor, "spiffe://prod/ns/a/svc/b")
        .expect("presenting");
    let seen = peer_checked(NAME);
    let named = |id: &str| Some(id.to_owned());
    assert_eq!(env.own_spiffe_id().expect("usable"), named(FIRST_ID));
    let own = transport.own_spiffe_id().await.expect("usable");
    assert_eq!(own, named(FIRST_ID));
    post_over(&transport, NAME).await;
    Reflect::set(
        &stated,
        &identity,
        &stated_identity(client_pair_of(&leaf_naming(NEXT_ID))),
    )
    .expect("a member is set");
    assert_eq!(env.own_spiffe_id().expect("usable"), named(NEXT_ID));
    let own = transport.own_spiffe_id().await.expect("usable");
    assert_eq!(own, named(NEXT_ID));
    post_over(&transport, NAME).await;
    assert_eq!(seen.length(), 2);
    assert_ne!(
        text_member(&seen.get(0), "cert"),
        text_member(&seen.get(1), "cert")
    );
    assert_eq!(text_member(&seen.get(1), "verdict"), "undefined");

    Reflect::set(&stated, &identity, &JsValue::UNDEFINED).expect("a member is set");
    let refused = post_over(&transport, NAME).await;
    assert_eq!(Error::from(refused).code, "WORKLOAD_IDENTITY_UNAVAILABLE");
    assert_eq!(seen.length(), 2);
    // A host that states none has no name; its transport has lost its identity.
    assert_eq!(env.own_spiffe_id().expect("none stated"), None);
    let unnamed = transport.own_spiffe_id().await.expect_err("no identity");
    assert_eq!(Error::from(unnamed).code, "WORKLOAD_IDENTITY_UNAVAILABLE");

    Reflect::set(&stated, &identity, &Object::new()).expect("a member is set");
    let unusable = env.own_spiffe_id().expect_err("unusable");
    assert_eq!(unusable.code, ErrorCode::InvalidArgument);
    let unusable = transport.own_spiffe_id().await.expect_err("unusable");
    assert_eq!(unusable.code, ErrorCode::InvalidArgument);
}

#[wasm_bindgen_test]
async fn a_presenting_transport_refuses_a_server_of_another_id() {
    const NAME: &str = "other-id.peer.test";
    let anchor = ServerAnchor::from_pem(CA_A.as_bytes()).expect("an anchor");
    let transport = presenting_env()
        .presenting_transport(&anchor, "spiffe://prod/ns/a/svc/c")
        .expect("presenting");
    let seen = peer_checked(NAME);
    post_over(&transport, NAME).await;
    let verdict = text_member(&seen.get(0), "verdict");
    assert!(verdict.contains("PEER_IDENTITY_REFUSED"), "{verdict}");
}

#[wasm_bindgen_test]
fn a_host_stating_no_client_identity_has_no_presenting_transport() {
    let anchor = ServerAnchor::from_pem(CA_A.as_bytes()).expect("an anchor");
    let refused = CallEnv::from_host(host("anonymous: true"))
        .presenting_transport(&anchor, "spiffe://prod/ns/a/svc/b")
        .map(drop)
        .expect_err("refused");
    assert_eq!(Error::from(refused).code, "WORKLOAD_IDENTITY_UNAVAILABLE");
}

#[wasm_bindgen_test]
fn a_browser_host_has_no_presenting_transport() {
    let anchor = ServerAnchor::from_pem(CA_A.as_bytes()).expect("an anchor");
    let env = presenting_env();
    let global = js_sys::global();
    let window = JsValue::from_str("window");
    // No await until the global is gone again: no other test sees it.
    Reflect::set(&global, &window, &Object::new()).expect("a global is set");
    let answered = env
        .presenting_transport(&anchor, "spiffe://prod/ns/a/svc/b")
        .map(drop);
    Reflect::delete_property(&global, &window).expect("the global is removed");
    let refused = answered.expect_err("refused");
    assert_eq!(Error::from(refused).code, "WORKLOAD_IDENTITY_UNAVAILABLE");
}

/// A descriptor set that declares the test server's `Delay` a read, so the
/// helper shares identical calls to it.
fn fetch_descriptor() -> &'static [u8] {
    use prost_reflect::prost::Message as _;
    use prost_reflect::prost_types::{
        DescriptorProto, FileDescriptorProto, FileDescriptorSet, MethodDescriptorProto,
        MethodOptions, ServiceDescriptorProto,
    };

    const NO_SIDE_EFFECTS_LEVEL: i32 = 1;
    let message = |name: &str| DescriptorProto {
        name: Some(name.to_owned()),
        ..DescriptorProto::default()
    };
    let file = FileDescriptorProto {
        name: Some("bones/test/v1/fetch.proto".to_owned()),
        package: Some("bones.test.v1".to_owned()),
        syntax: Some("proto3".to_owned()),
        message_type: vec![message("Req"), message("Res")],
        service: vec![ServiceDescriptorProto {
            name: Some("Fetch".to_owned()),
            method: vec![MethodDescriptorProto {
                name: Some("Delay".to_owned()),
                input_type: Some(".bones.test.v1.Req".to_owned()),
                output_type: Some(".bones.test.v1.Res".to_owned()),
                options: Some(MethodOptions {
                    idempotency_level: Some(NO_SIDE_EFFECTS_LEVEL),
                    ..MethodOptions::default()
                }),
                ..MethodDescriptorProto::default()
            }],
            ..ServiceDescriptorProto::default()
        }],
        ..FileDescriptorProto::default()
    };
    Box::leak(
        FileDescriptorSet { file: vec![file] }
            .encode_to_vec()
            .into_boxed_slice(),
    )
}

/// An env bound to the test server, which the helper needs to name the caller
/// of a read it shares.
fn bound_env() -> CallEnv {
    config();
    CallEnv::new(user("a"))
        .at(&server())
        .expect("the test server is a URI")
        .1
}

/// The `Delay` RPC through the call helper's shared read, counting the sends
/// the helper made for it.
async fn shared_delay(
    env: &CallEnv,
    flag: Option<AbortFlag>,
    wait: i64,
    sent: std::rc::Rc<std::cell::Cell<u32>>,
) -> Result<String, Error> {
    let mut call = env.call(SERVICE, "Delay");
    if let Some(flag) = flag {
        call = call.with_abort(flag);
    }
    call.unary_shared(
        Idempotency::NoSideEffects,
        fetch_descriptor(),
        &millis(wait),
        move |attempt| {
            sent.set(sent.get() + 1);
            async move {
                let transport = attempt.transport(HttpTransport::fetch());
                let options = attempt.options()?;
                let spec = Spec::client(DELAY, StreamType::Unary);
                let response = call_unary::<_, Int64Value, Text>(
                    &transport,
                    &config(),
                    spec,
                    millis(wait),
                    options,
                )
                .await?;
                Ok(response.into_owned().value)
            }
        },
    )
    .await
}

#[wasm_bindgen_test]
async fn two_identical_reads_on_the_wire_are_one_fetch() {
    let env = bound_env();
    let sent = std::rc::Rc::new(std::cell::Cell::new(0_u32));
    let first = shared_delay(&env, None, 1_500, std::rc::Rc::clone(&sent));
    let second = async {
        // The first read is on the wire by now.
        sleep(Duration::from_millis(200)).await;
        shared_delay(&env, None, 1_500, std::rc::Rc::clone(&sent)).await
    };
    let (first, second) = join(first, second).await;
    let (first, second) = (
        first.expect("the first read is answered"),
        second.expect("the second read is answered"),
    );
    assert_eq!(first, second, "both readers got the one answer");
    assert_eq!(sent.get(), 1, "the two reads made one fetch");
}

#[wasm_bindgen_test]
async fn the_fetch_is_aborted_only_when_every_reader_has_left() {
    let before = abandoned().await;
    let env = bound_env();
    let sent = std::rc::Rc::new(std::cell::Cell::new(0_u32));
    let (first_controller, first_signal) = controller();
    let (second_controller, second_signal) = controller();
    let first = shared_delay(
        &env,
        Some(AbortFlag::from_signal(Some(&first_signal))),
        10_000,
        std::rc::Rc::clone(&sent),
    );
    let second = async {
        // The first read is on the wire by now.
        sleep(Duration::from_millis(200)).await;
        shared_delay(
            &env,
            Some(AbortFlag::from_signal(Some(&second_signal))),
            10_000,
            std::rc::Rc::clone(&sent),
        )
        .await
    };
    let leaving = async {
        sleep(Duration::from_millis(500)).await;
        fire(&first_controller);
        sleep(Duration::from_millis(500)).await;
        assert_eq!(
            abandoned().await,
            before,
            "the fetch was aborted while a reader still waited"
        );
        fire(&second_controller);
    };
    let (first, second, ()) = futures_util::future::join3(first, second, leaving).await;
    assert_eq!(first.expect_err("the first reader left").code, CANCELED);
    assert_eq!(second.expect_err("the second reader left").code, CANCELED);
    assert_eq!(sent.get(), 1, "the two reads made one fetch");
    await_abandoned(before).await;
}

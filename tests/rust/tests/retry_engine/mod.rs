// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of the Rust half of the undelivered-replay and retry-observer contracts, sent
//! through the call engine and the real transport to a peer on loopback that
//! speaks HTTP/2 frame by frame, so each failure is one a socket really
//! produces.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones::connect::{ErrorInfo, Idempotency, error_info, with_error_info};
use api_bones_contract_rust::{GetWidgetRequest, WidgetsServiceClient};
use api_bones_sdk::call::{CallEnv, RetryEvent};
use api_bones_transport::HttpTransport;
use connectrpc::client::ClientConfig;
use connectrpc::{ConnectError, ErrorCode};
use cucumber::{World, given, then, when};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls;

/// What the peer, or the address, does to a failed attempt.
#[derive(Debug, Clone, Default)]
enum Fault {
    #[default]
    None,
    DropBeforeHandshake,
    NeverOpened(String),
    RefuseStream,
    GoAwayBelow,
    StreamError,
    ConnectionError,
    ResetBeforeResponse,
    ResetAfterHead,
    Unavailable,
    Throttle(String),
}

#[derive(Debug, Default, World)]
pub struct RetryWorld {
    env: Option<CallEnv>,
    idempotency: Option<Idempotency>,
    fault: Fault,
    failures: usize,
    rewrapped: bool,
    attempts: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<RetryEvent>>>,
    succeeded: Option<bool>,
    /// What the call failed with, shown when a success was expected.
    failure: Option<api_bones_sdk::Error>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RetryWorld, refusals);

const FRAME_DATA: u8 = 0;
const FRAME_HEADERS: u8 = 1;
const FRAME_RST_STREAM: u8 = 3;
const FRAME_SETTINGS: u8 = 4;
const FRAME_GOAWAY: u8 = 7;
const END_STREAM: u8 = 0x1;
const END_HEADERS: u8 = 0x4;
const INTERNAL_ERROR: u32 = 2;
const REFUSED_STREAM: u32 = 7;
/// Long enough for the client to read what was written before the socket goes.
const SETTLE: Duration = Duration::from_millis(100);

async fn write_frame(socket: &mut TcpStream, kind: u8, flags: u8, stream: u32, payload: &[u8]) {
    let length = u32::try_from(payload.len()).expect("a short frame");
    let mut frame = length.to_be_bytes()[1..].to_vec();
    frame.extend([kind, flags]);
    frame.extend(stream.to_be_bytes());
    frame.extend(payload);
    // The client may already have gone; the scenario asserts what it saw.
    drop(socket.write_all(&frame).await);
}

/// HPACK literals without indexing, every string shorter than 127 bytes.
fn headers(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut block = Vec::new();
    for (name, value) in fields {
        block.push(0);
        for text in [name, value] {
            block.push(u8::try_from(text.len()).expect("a short header"));
            block.extend(text.bytes());
        }
    }
    block
}

async fn refuse(socket: &mut TcpStream, stream: u32, status: &str, body: &str) {
    let mut fields = vec![(":status", status), ("content-type", "application/json")];
    if status == "429" {
        fields.push(("retry-after", "0"));
    }
    write_frame(
        socket,
        FRAME_HEADERS,
        END_HEADERS,
        stream,
        &headers(&fields),
    )
    .await;
    write_frame(socket, FRAME_DATA, END_STREAM, stream, body.as_bytes()).await;
}

fn go_away(last: u32, code: u32) -> Vec<u8> {
    [last.to_be_bytes(), code.to_be_bytes()].concat()
}

/// Ends the connection in order: a FIN, then everything the client still sends
/// is read, so the socket is never reset.
async fn close_in_order(mut socket: TcpStream) {
    // The client may already have gone; the scenario asserts what it saw.
    drop(socket.shutdown().await);
    drop(tokio::io::copy(&mut socket, &mut tokio::io::sink()).await);
}

/// Serves one connection. A socket dropped with request bytes still unread is
/// reset rather than closed.
async fn serve(mut socket: TcpStream, fault: Fault, failures: usize, attempts: Arc<AtomicUsize>) {
    let mut preface = [0_u8; 24];
    if socket.read_exact(&mut preface).await.is_err() {
        return;
    }
    write_frame(&mut socket, FRAME_SETTINGS, 0, 0, &[]).await;
    loop {
        let mut head = [0_u8; 9];
        if socket.read_exact(&mut head).await.is_err() {
            return;
        }
        let length = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
        let (kind, flags) = (head[3], head[4]);
        let stream = u32::from_be_bytes([head[5], head[6], head[7], head[8]]);
        let mut payload = vec![0; length];
        if socket.read_exact(&mut payload).await.is_err() {
            return;
        }
        if kind == FRAME_SETTINGS && flags == 0 {
            write_frame(&mut socket, FRAME_SETTINGS, 1, 0, &[]).await;
        }
        if kind != FRAME_HEADERS {
            continue;
        }
        if attempts.fetch_add(1, Ordering::SeqCst) >= failures {
            let fields = [(":status", "200"), ("content-type", "application/proto")];
            let flags = END_HEADERS | END_STREAM;
            write_frame(&mut socket, FRAME_HEADERS, flags, stream, &headers(&fields)).await;
            continue;
        }
        match &fault {
            Fault::RefuseStream => {
                let code = REFUSED_STREAM.to_be_bytes();
                write_frame(&mut socket, FRAME_RST_STREAM, 0, stream, &code).await;
            }
            Fault::StreamError => {
                let code = INTERNAL_ERROR.to_be_bytes();
                write_frame(&mut socket, FRAME_RST_STREAM, 0, stream, &code).await;
            }
            Fault::GoAwayBelow => {
                write_frame(&mut socket, FRAME_GOAWAY, 0, 0, &go_away(0, 0)).await;
                tokio::time::sleep(SETTLE).await;
                return;
            }
            Fault::ConnectionError => {
                let payload = go_away(stream, INTERNAL_ERROR);
                write_frame(&mut socket, FRAME_GOAWAY, 0, 0, &payload).await;
                close_in_order(socket).await;
                return;
            }
            Fault::ResetBeforeResponse => {
                tokio::time::sleep(SETTLE).await;
                return;
            }
            Fault::ResetAfterHead => {
                let fields = [(":status", "200"), ("content-type", "application/proto")];
                let block = headers(&fields);
                write_frame(&mut socket, FRAME_HEADERS, END_HEADERS, stream, &block).await;
                tokio::time::sleep(SETTLE).await;
                return;
            }
            Fault::Unavailable => {
                refuse(&mut socket, stream, "503", r#"{"code":"unavailable"}"#).await;
            }
            Fault::Throttle(code) => {
                let info = ErrorInfo {
                    code: code.clone(),
                    emitter: "limiter".to_owned(),
                    ..Default::default()
                };
                let refusal = with_error_info(ConnectError::resource_exhausted("slow"), &info);
                let details = serde_json::to_string(&refusal.details).expect("details");
                let body = format!(r#"{{"code":"resource_exhausted","details":{details}}}"#);
                refuse(&mut socket, stream, "429", &body).await;
            }
            Fault::None | Fault::DropBeforeHandshake | Fault::NeverOpened(_) => return,
        }
    }
}

async fn listen(fault: Fault, failures: usize, attempts: Arc<AtomicUsize>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(serve(
                socket,
                fault.clone(),
                failures,
                Arc::clone(&attempts),
            ));
        }
    });
    address
}

/// An address whose connection fails before any request can be written.
async fn unopened(fault: &Fault) -> Option<String> {
    match fault {
        Fault::DropBeforeHandshake => {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
            let address = listener.local_addr().expect("an address");
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    drop(socket);
                }
            });
            Some(format!("https://{address}"))
        }
        Fault::NeverOpened(failure) if failure.contains("ECONNREFUSED") => {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
            let address = listener.local_addr().expect("an address");
            drop(listener);
            Some(format!("http://{address}"))
        }
        Fault::NeverOpened(failure) if failure.starts_with("getaddrinfo") => {
            Some("http://unresolvable.invalid".to_owned())
        }
        // A timeout or an unreachable route cannot be staged on demand; TCP to
        // a multicast address is refused by the kernel in the same phase.
        Fault::NeverOpened(_) => Some("http://224.0.0.1:443".to_owned()),
        _ => None,
    }
}

fn transport_for(target: &ClientConfig) -> HttpTransport {
    if target.base_uri().scheme_str() != Some("https") {
        return HttpTransport::h2c();
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    HttpTransport::tls(Arc::new(config))
}

/// The client of the scenario: the one a When gave an observer, or a plain one.
fn client(world: &RetryWorld) -> CallEnv {
    world.env.clone().unwrap_or_else(CallEnv::anonymous)
}

async fn send(world: &mut RetryWorld) {
    let idempotency = world.idempotency.unwrap_or(Idempotency::Unspecified);
    let attempts = Arc::clone(&world.attempts);
    let served = listen(world.fault.clone(), world.failures, Arc::clone(&attempts)).await;
    let served = format!("http://{served}");
    let dead = unopened(&world.fault).await;
    let (config, env) = client(world).at(&served).expect("a loopback origin");
    let dead = dead.map(|url| env.at(&url).expect("an origin").0);
    let (failures, rewrapped) = (world.failures, world.rewrapped);
    let answer = env
        .call("pkg.v1.Widgets", "GetWidget")
        .unary(idempotency, move |attempt| {
            // An attempt that never reaches a peer is counted here; the peer
            // counts the rest.
            let target = match &dead {
                Some(dead) if attempts.load(Ordering::SeqCst) < failures => {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    dead.clone()
                }
                _ => config.clone(),
            };
            async move {
                let options = attempt.options()?;
                let transport = attempt.transport(transport_for(&target));
                let client = WidgetsServiceClient::new(transport, target);
                let request = GetWidgetRequest {
                    id: "x".into(),
                    ..Default::default()
                };
                client
                    .get_widget_with_options(request, options)
                    .await
                    .map(drop)
                    .map_err(|error| {
                        if rewrapped {
                            ConnectError::unavailable_from_transport("another layer", error)
                        } else {
                            error
                        }
                    })
            }
        })
        .await;
    world.succeeded = Some(answer.is_ok());
    world.failure = answer.err();
}

#[given(expr = "a method declared {string}")]
fn declared(world: &mut RetryWorld, idempotency: String) {
    world.idempotency = Some(match idempotency.as_str() {
        "NO_SIDE_EFFECTS" => Idempotency::NoSideEffects,
        "IDEMPOTENT" => Idempotency::Idempotent,
        _ => Idempotency::Unspecified,
    });
}

fn failing(world: &mut RetryWorld, fault: Fault, failures: usize) {
    world.fault = fault;
    world.failures = failures;
}

#[given(expr = "its connection fails {int} times before the TLS handshake completed")]
fn before_handshake(world: &mut RetryWorld, failures: usize) {
    failing(world, Fault::DropBeforeHandshake, failures);
}

#[given(expr = "its connection never opened {int} times with {string}")]
fn never_opened(world: &mut RetryWorld, failures: usize, failure: String) {
    failing(world, Fault::NeverOpened(failure), failures);
}

#[given(expr = "the peer refuses its stream {int} times with REFUSED_STREAM")]
fn refused_stream(world: &mut RetryWorld, failures: usize) {
    failing(world, Fault::RefuseStream, failures);
}

#[given(expr = "the peer shuts its session down {int} times below its stream")]
fn gone_away(world: &mut RetryWorld, failures: usize) {
    failing(world, Fault::GoAwayBelow, failures);
}

#[given(expr = "its stream fails {int} times after the peer processed it")]
fn processed(world: &mut RetryWorld, failures: usize) {
    failing(world, Fault::StreamError, failures);
}

#[given(expr = "its connection fails {int} times after the request was sent")]
fn after_sent(world: &mut RetryWorld, failures: usize) {
    failing(world, Fault::ConnectionError, failures);
}

#[given(expr = "its connection is reset {int} times before any response byte")]
fn reset_before(world: &mut RetryWorld, failures: usize) {
    failing(world, Fault::ResetBeforeResponse, failures);
}

#[given(expr = "its connection is reset {int} times after the response began")]
fn reset_after(world: &mut RetryWorld, failures: usize) {
    failing(world, Fault::ResetAfterHead, failures);
}

#[given("another bundled package copy marks the undelivered failure")]
fn rewrapped(world: &mut RetryWorld) {
    world.rewrapped = true;
}

#[when("the call is sent through the retry interceptor")]
async fn sent(world: &mut RetryWorld) {
    send(world).await;
}

#[then(expr = "the call succeeds on attempt {int}")]
fn succeeds_on(world: &mut RetryWorld, attempt: usize) {
    let sent = world.attempts.load(Ordering::SeqCst);
    let failure = &world.failure;
    assert_eq!(
        world.succeeded,
        Some(true),
        "failed after {sent} attempts with {failure:?}"
    );
    assert_eq!(sent, attempt);
}

#[then(expr = "the call fails on attempt {int}")]
fn fails_on(world: &mut RetryWorld, attempt: usize) {
    assert_eq!(world.succeeded, Some(false));
    assert_eq!(world.attempts.load(Ordering::SeqCst), attempt);
}

fn flaky(world: &mut RetryWorld, code: &str, failures: usize) {
    assert_eq!(code, "unavailable", "the only code the contract states");
    world.idempotency = Some(Idempotency::NoSideEffects);
    failing(world, Fault::Unavailable, failures);
}

#[given(expr = "a retryable method that fails twice with code {string} before succeeding")]
fn fails_twice(world: &mut RetryWorld, code: String) {
    flaky(world, &code, 2);
}

#[given(expr = "a retryable method that fails once with code {string} before succeeding")]
fn fails_once(world: &mut RetryWorld, code: String) {
    flaky(world, &code, 1);
}

#[given("a retryable method that succeeds immediately")]
fn succeeds_at_once(world: &mut RetryWorld) {
    world.idempotency = Some(Idempotency::NoSideEffects);
}

#[given(expr = "a non-retryable method that fails with code {string}")]
fn never_retried(world: &mut RetryWorld, code: String) {
    flaky(world, &code, usize::MAX);
    world.idempotency = Some(Idempotency::Unspecified);
}

#[given(expr = "a throttled method refused once with the error code {string}")]
fn throttled_once(world: &mut RetryWorld, code: String) {
    failing(world, Fault::Throttle(code), 1);
}

#[when("the call is sent with a retry observer attached")]
async fn observed(world: &mut RetryWorld) {
    let events = Arc::clone(&world.events);
    let env = CallEnv::anonymous().with_retry_observer(move |event| {
        events.lock().expect("events").push(event.clone());
    });
    world.env = Some(env);
    send(world).await;
}

#[when("the call is sent with an observer that throws")]
async fn observed_by_a_panic(world: &mut RetryWorld) {
    let env = CallEnv::anonymous().with_retry_observer(|_| panic!("the observer throws"));
    world.env = Some(env);
    send(world).await;
}

#[then("the call succeeds")]
fn succeeds(world: &mut RetryWorld) {
    assert_eq!(world.succeeded, Some(true));
}

#[then(expr = "the call succeeds after {int} sends")]
fn succeeds_after(world: &mut RetryWorld, sends: usize) {
    assert_eq!(world.succeeded, Some(true));
    assert_eq!(world.attempts.load(Ordering::SeqCst), sends);
}

#[then("the call fails")]
fn fails(world: &mut RetryWorld) {
    assert_eq!(world.succeeded, Some(false));
}

#[then(expr = "the observer recorded {int} retried attempts")]
fn recorded(world: &mut RetryWorld, count: usize) {
    assert_eq!(world.events.lock().expect("events").len(), count);
}

#[then(expr = "recorded attempt {int} carries code {string}")]
fn carries_code(world: &mut RetryWorld, attempt: usize, code: String) {
    let events = world.events.lock().expect("events");
    let event = &events[attempt - 1];
    assert_eq!(usize::from(event.attempt), attempt);
    assert_eq!(event.code().as_str(), code);
    assert_ne!(event.code(), ErrorCode::Unknown);
}

#[then(expr = "recorded attempt {int} carries the error code {string}")]
fn carries_error_code(world: &mut RetryWorld, attempt: usize, code: String) {
    let events = world.events.lock().expect("events");
    let info = error_info(&events[attempt - 1].error).expect("an error info");
    assert_eq!(info.code, code);
}

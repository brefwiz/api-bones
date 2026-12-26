// SPDX-License-Identifier: MIT
//! `HttpTransport` against a real in-process HTTP/2 server.
//!
//! The server is the `h2` crate's own, so each test can make the peer do
//! exactly what the classification is about: a GOAWAY with `NO_ERROR` or an
//! error code, a `REFUSED_STREAM`, a connection cut after a request arrived.
//! It counts accepted connections and every attempt of each request, keyed by
//! the request's `x-request-id`.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones_rt as rt;
use api_bones_transport::anchor::ServerAnchor;
use api_bones_transport::identity::{
    INSECURE_ANCHORED_PEER, PEER_ANCHOR_REFUSED, PEER_DESTINATION_REFUSED, PEER_IDENTITY_REFUSED,
    PEER_SET_CONFLICT, Refusal, UNUSABLE_ANCHOR, UNUSABLE_PEER_IDENTITY,
};
use api_bones_transport::{
    ClientIdentity, ClientPresentation, CookieJar, Deadline, HttpTransport, PeerPin, PeerPolicy,
    failed_to_connect, never_ran,
};
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::client::{ClientBody, ClientTransport, full_body};
use connectrpc::rustls;
use futures_util::future::join_all;
use h2::Reason;
use http::{Request, Response};
use http_body_util::BodyExt as _;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite};
use tokio::net::TcpListener;

const MAX_STREAMS: u32 = 200;

#[derive(Clone, Copy)]
enum Policy {
    /// Answer every request after `ANSWER_DELAY`.
    Answer,
    /// On the first connection, send a graceful GOAWAY (`NO_ERROR`) once this
    /// many streams were accepted.
    GoAwayAfter(usize),
    /// On the first connection, accept no stream: wait `UNPROCESSED_WAIT` so
    /// the client's streams are all on the wire, then send a GOAWAY with
    /// `INTERNAL_ERROR` and last-stream-id 0. Every stream the client sent
    /// is one the server did not process.
    AbruptUnprocessed,
    /// As `AbruptUnprocessed`, but the GOAWAY carries `NO_ERROR`: every stream
    /// the client sent, open or pending-open, is excluded and replayable.
    AbruptNoError,
    /// Close the connection as soon as a request arrived.
    DropAfterRequest,
    /// On the first request, send a graceful GOAWAY that does not exclude it,
    /// flush it, then close the connection without answering.
    GoAwayThenDrop,
    /// Refuse each request's first `times` attempts with `REFUSED_STREAM`,
    /// after `delay`.
    Refuse { times: usize, delay: Duration },
    /// Refuse each request's first `unran` attempts with `REFUSED_STREAM`,
    /// and answer every later one 403 with a session cookie and a CSRF token
    /// no earlier attempt was handed.
    Csrf { unran: usize },
}

const ANSWER_DELAY: Duration = Duration::from_millis(20);

/// How long `Policy::AbruptUnprocessed` lets the client's burst reach the
/// server before the GOAWAY.
const UNPROCESSED_WAIT: Duration = Duration::from_millis(300);

struct State {
    policy: Policy,
    connections: AtomicUsize,
    /// Request id to the `connect-timeout-ms` each attempt carried.
    attempts: Mutex<HashMap<String, Vec<Option<String>>>>,
    /// The headers of every request that arrived.
    headers: Mutex<Vec<http::HeaderMap>>,
    /// Whether each TLS handshake the server completed was a full one.
    full_handshakes: Mutex<Vec<bool>>,
    /// Each TLS handshake the server completed: when it began (since the server
    /// started) and how long it took.
    handshake_timings: Mutex<Vec<(Duration, Duration)>>,
    /// When the server started.
    started: std::time::Instant,
}

impl State {
    /// Runs the server side of a TLS handshake and records when it began and
    /// how long it took.
    async fn handshake(
        &self,
        acceptor: &tokio_rustls::TlsAcceptor,
        tcp: tokio::net::TcpStream,
    ) -> tokio_rustls::server::TlsStream<tokio::net::TcpStream> {
        let begun = self.started.elapsed();
        let t = std::time::Instant::now();
        let tls = acceptor
            .accept(tcp)
            .await
            .unwrap_or_else(|e| panic!("tls handshake after {:?}: {e:?}", t.elapsed()));
        self.handshake_timings
            .lock()
            .expect("handshake timings")
            .push((begun, t.elapsed()));
        tls
    }

    /// One line per handshake giving its index, start offset from server start
    /// and duration; `no TLS handshakes` when there were none.
    fn handshake_report(&self) -> String {
        let timings = self.handshake_timings.lock().expect("handshake timings");
        if timings.is_empty() {
            return "no TLS handshakes".to_owned();
        }
        timings
            .iter()
            .enumerate()
            .map(|(i, (begun, took))| {
                format!("handshake {i} began {begun:?} after the server started and took {took:?}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn record<B>(&self, request: &Request<B>) -> usize {
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        self.headers
            .lock()
            .expect("headers")
            .push(request.headers().clone());
        let id = header("x-request-id").unwrap_or_default();
        let mut attempts = self.attempts.lock().expect("attempts");
        let seen = attempts.entry(id).or_default();
        seen.push(header("connect-timeout-ms"));
        seen.len()
    }
}

/// A listener bound to an ephemeral port on `ip`, and the fresh server state
/// its connections report into.
async fn bind_with_state(ip: &str, policy: Policy) -> (TcpListener, SocketAddr, Arc<State>) {
    let listener = TcpListener::bind((ip, 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let state = Arc::new(State {
        policy,
        connections: AtomicUsize::new(0),
        attempts: Mutex::default(),
        headers: Mutex::default(),
        full_handshakes: Mutex::default(),
        handshake_timings: Mutex::default(),
        started: std::time::Instant::now(),
    });
    (listener, addr, state)
}

/// Accepts connections on `listener` for as long as the runtime lives, handing
/// each one to `on_conn` with its zero-based arrival index and the shared state.
fn accept_each<F>(listener: TcpListener, state: &Arc<State>, on_conn: F)
where
    F: Fn(tokio::net::TcpStream, usize, Arc<State>) + Send + 'static,
{
    let accepting = Arc::clone(state);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let index = accepting.connections.fetch_add(1, Ordering::SeqCst);
            on_conn(tcp, index, Arc::clone(&accepting));
        }
    });
}

struct Server {
    addr: SocketAddr,
    state: Arc<State>,
}

impl Server {
    async fn start(policy: Policy) -> Self {
        Self::start_with(policy, None).await
    }

    async fn start_with(policy: Policy, tls: Option<tokio_rustls::TlsAcceptor>) -> Self {
        Self::start_on("127.0.0.1", policy, tls).await
    }

    async fn start_on(ip: &str, policy: Policy, tls: Option<tokio_rustls::TlsAcceptor>) -> Self {
        let (listener, addr, state) = bind_with_state(ip, policy).await;
        accept_each(listener, &state, move |tcp, index, state| {
            match tls.clone() {
                None => drop(tokio::spawn(serve(tcp, index, state))),
                Some(acceptor) => drop(tokio::spawn(async move {
                    let tls = state.handshake(&acceptor, tcp).await;
                    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
                    serve(tls, index, state).await;
                })),
            }
        });
        Self { addr, state }
    }

    fn uri(&self, scheme: &str) -> String {
        let host = if scheme == "https" {
            "localhost"
        } else {
            "127.0.0.1"
        };
        format!("{scheme}://{host}:{}/test.v1.Echo/Call", self.addr.port())
    }

    fn connections(&self) -> usize {
        self.state.connections.load(Ordering::SeqCst)
    }

    fn attempts(&self, id: &str) -> Vec<Option<String>> {
        self.state
            .attempts
            .lock()
            .expect("attempts")
            .get(id)
            .cloned()
            .unwrap_or_default()
    }

    fn headers(&self) -> Vec<http::HeaderMap> {
        self.state.headers.lock().expect("headers").clone()
    }

    fn max_attempts(&self) -> usize {
        let attempts = self.state.attempts.lock().expect("attempts");
        attempts.values().map(Vec::len).max().unwrap_or(0)
    }
}

async fn serve<T>(io: T, index: usize, state: Arc<State>)
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Ok(mut connection) = h2::server::Builder::new()
        .max_concurrent_streams(MAX_STREAMS)
        .handshake::<_, Bytes>(io)
        .await
    else {
        return;
    };
    if index == 0
        && matches!(
            state.policy,
            Policy::AbruptUnprocessed | Policy::AbruptNoError
        )
    {
        tokio::time::sleep(UNPROCESSED_WAIT).await;
        let reason = if matches!(state.policy, Policy::AbruptNoError) {
            Reason::NO_ERROR
        } else {
            Reason::INTERNAL_ERROR
        };
        connection.abrupt_shutdown(reason);
    }
    let mut streams = 0;
    while let Some(Ok((request, mut respond))) = connection.accept().await {
        streams += 1;
        let attempt = state.record(&request);
        match state.policy {
            Policy::DropAfterRequest => return,
            Policy::GoAwayThenDrop => {
                connection.graceful_shutdown();
                // Polling `accept` flushes the GOAWAY frames before the close.
                drop(tokio::time::timeout(Duration::from_millis(200), connection.accept()).await);
                return;
            }
            Policy::Refuse { times, delay } if attempt <= times => {
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    respond.send_reset(Reason::REFUSED_STREAM);
                    drop(request);
                });
                continue;
            }
            Policy::Csrf { unran } if attempt <= unran => {
                respond.send_reset(Reason::REFUSED_STREAM);
                continue;
            }
            Policy::Csrf { .. } => {
                let response = Response::builder()
                    .status(403)
                    .header("set-cookie", "sid=abc; Path=/")
                    .header("x-csrf-token", format!("t{attempt}"))
                    .body(())
                    .expect("response");
                let _sent = respond.send_response(response, true);
                continue;
            }
            Policy::GoAwayAfter(after) if index == 0 && streams == after => {
                connection.graceful_shutdown();
            }
            _ => {}
        }
        tokio::spawn(async move {
            tokio::time::sleep(ANSWER_DELAY).await;
            let response = Response::builder().status(200).body(()).expect("response");
            let _sent = respond.send_response(response, true);
            drop(request);
        });
    }
}

fn request(uri: &str, id: &str, timeout_ms: Option<u64>) -> Request<ClientBody> {
    request_with(uri, id, timeout_ms, full_body(Bytes::from_static(b"{}")))
}

fn request_with(
    uri: &str,
    id: &str,
    timeout_ms: Option<u64>,
    body: ClientBody,
) -> Request<ClientBody> {
    let mut builder = Request::post(uri)
        .header("content-type", "application/json")
        .header("x-request-id", id);
    if let Some(ms) = timeout_ms {
        builder = builder.header("connect-timeout-ms", ms);
    }
    builder.body(body).expect("request")
}

async fn call(
    transport: &HttpTransport,
    request: Request<ClientBody>,
) -> Result<u16, ConnectError> {
    let response = transport.send(request).await?;
    let status = response.status().as_u16();
    response
        .into_body()
        .collect()
        .await
        .map_err(|e| ConnectError::internal(e.to_string()))?;
    Ok(status)
}

async fn burst(
    transport: &HttpTransport,
    uri: &str,
    calls: usize,
) -> Vec<Result<u16, ConnectError>> {
    burst_with(transport, uri, calls, || {
        full_body(Bytes::from_static(b"{}"))
    })
    .await
}

/// A burst whose request bodies come from `body`.
async fn burst_with(
    transport: &HttpTransport,
    uri: &str,
    calls: usize,
    body: fn() -> ClientBody,
) -> Vec<Result<u16, ConnectError>> {
    tokio::time::timeout(
        Duration::from_secs(60),
        join_all((0..calls).map(|i| {
            let transport = transport.clone();
            let request = request_with(uri, &format!("r{i}"), None, body());
            async move { call(&transport, request).await }
        })),
    )
    .await
    .unwrap_or_else(|_| panic!("a burst of {calls} calls hung instead of completing"))
}

fn all_ok(server: &Server, results: &[Result<u16, ConnectError>]) {
    for (i, result) in results.iter().enumerate() {
        assert_eq!(
            result.as_ref().ok(),
            Some(&200),
            "call r{i}: {result:?}\n{}",
            server.state.handshake_report()
        );
    }
}

#[test]
fn a_connection_outlives_the_runtime_of_the_call_that_opened_it() {
    let runtime = || tokio::runtime::Runtime::new().expect("a runtime");
    let serving = runtime();
    let server = serving.block_on(Server::start(Policy::Answer));
    let (transport, uri) = (HttpTransport::h2c(), server.uri("http"));
    for _caller in 0..2 {
        // Each caller's runtime is dropped before the next one calls.
        let results = runtime().block_on(burst(&transport, &uri, 1));
        all_ok(&server, &results);
    }
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cold_burst_of_300_calls_shares_one_connection() {
    let server = Server::start(Policy::Answer).await;
    let results = burst(&HttpTransport::h2c(), &server.uri("http"), 300).await;
    all_ok(&server, &results);
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cold_tls_burst_shares_one_connection_negotiated_as_h2() {
    let (acceptor, client) = tls_pair();
    let server = Server::start_with(Policy::Answer, Some(acceptor)).await;
    let results = burst(&HttpTransport::fleet(client), &server.uri("https"), 100).await;
    all_ok(&server, &results);
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn five_hundred_calls_over_a_200_stream_limit_all_succeed() {
    let server = Server::start(Policy::Answer).await;
    let results = burst(&HttpTransport::h2c(), &server.uri("http"), 500).await;
    all_ok(&server, &results);
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goaway_mid_burst_leaves_every_call_handled_exactly_once() {
    let server = Server::start(Policy::GoAwayAfter(100)).await;
    let results = burst(&HttpTransport::h2c(), &server.uri("http"), 300).await;
    all_ok(&server, &results);
    for i in 0..300 {
        assert_eq!(
            server.attempts(&format!("r{i}")).len(),
            1,
            "r{i} handled once"
        );
    }
    assert_eq!(
        server.connections(),
        2,
        "one connection per peer at a time: the excluded calls share one fresh connection"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goaway_mid_burst_of_empty_bodies_leaves_every_call_handled_exactly_once() {
    // An empty body ends the stream with its HEADERS frame, so a stream the
    // server accepted has already run when the GOAWAY arrives.
    let server = Server::start(Policy::GoAwayAfter(100)).await;
    let results = burst_with(&HttpTransport::h2c(), &server.uri("http"), 300, || {
        full_body(Bytes::new())
    })
    .await;
    all_ok(&server, &results);
    for i in 0..300 {
        assert_eq!(
            server.attempts(&format!("r{i}")).len(),
            1,
            "r{i} handled once"
        );
    }
    assert_eq!(
        server.connections(),
        2,
        "one connection per peer at a time: a single GOAWAY costs one fresh connection"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goaway_below_the_open_and_pending_open_streams_replays_each_exactly_once() {
    // 300 calls over a 200-stream limit: 200 streams are open, one is
    // pending-open and the rest wait for the right to open. The GOAWAY
    // excludes them all.
    const CALLS: usize = 300;
    let server = Server::start(Policy::AbruptNoError).await;
    let results = burst(&HttpTransport::h2c(), &server.uri("http"), CALLS).await;
    all_ok(&server, &results);
    for i in 0..CALLS {
        assert_eq!(
            server.attempts(&format!("r{i}")).len(),
            1,
            "r{i} reached the server once"
        );
    }
    assert_eq!(
        server.connections(),
        2,
        "one connection per peer at a time: a single GOAWAY costs one fresh connection"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_a_goaway_did_not_exclude_is_not_replayed_when_the_connection_ends() {
    let server = Server::start(Policy::GoAwayThenDrop).await;
    let result = call(
        &HttpTransport::h2c(),
        request(&server.uri("http"), "included", None),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(server.attempts("included").len(), 1);
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_coded_goaway_is_not_replayed() {
    const CALLS: usize = 50;
    let server = Server::start(Policy::AbruptUnprocessed).await;
    let results = burst(&HttpTransport::h2c(), &server.uri("http"), CALLS).await;

    // The first connection processed no stream, so the streams the client put
    // on it are the ones the GOAWAY excluded: the server never saw them.
    let unseen: Vec<usize> = (0..CALLS)
        .filter(|i| server.attempts(&format!("r{i}")).is_empty())
        .collect();
    assert!(
        !unseen.is_empty(),
        "the GOAWAY excluded streams the server never saw"
    );
    for i in &unseen {
        assert!(
            results[*i].is_err(),
            "r{i} was excluded by an error-coded GOAWAY and must not be replayed: {:?}",
            results[*i]
        );
    }
    assert!(
        server.max_attempts() <= 1,
        "no request reached the server twice"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_sent_then_cut_off_is_not_replayed() {
    let server = Server::start(Policy::DropAfterRequest).await;
    let result = call(
        &HttpTransport::h2c(),
        request(&server.uri("http"), "cut", None),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(server.attempts("cut").len(), 1);
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_stream_is_replayed_once_with_a_smaller_timeout() {
    let server = Server::start(Policy::Refuse {
        times: 1,
        delay: Duration::from_millis(50),
    })
    .await;
    let transport = HttpTransport::h2c();
    let result = call(
        &transport,
        request(&server.uri("http"), "once", Some(5_000)),
    )
    .await;
    assert_eq!(result.ok(), Some(200));
    let attempts = server.attempts("once");
    assert_eq!(attempts.len(), 2);
    let stated = |i: usize| -> u64 {
        attempts[i]
            .as_deref()
            .expect("timeout header")
            .parse()
            .expect("ms")
    };
    assert_eq!(stated(0), 5_000);
    assert!(
        stated(1) < stated(0),
        "the replay states the time remaining"
    );
    assert_eq!(
        server.connections(),
        2,
        "the replay went to a fresh connection"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_refused_twice_fails_after_exactly_two_attempts() {
    let server = Server::start(Policy::Refuse {
        times: 2,
        delay: Duration::ZERO,
    })
    .await;
    let result = call(
        &HttpTransport::h2c(),
        request(&server.uri("http"), "twice", None),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(server.attempts("twice").len(), 2);
}

/// One `POST` carrying a jar of the server's own origin, and that jar.
async fn call_with_jar(server: &Server, id: &str) -> (Result<u16, ConnectError>, CookieJar) {
    let jar = CookieJar::new(&format!("http://{}", server.addr)).expect("origin");
    let mut sent = request(&server.uri("http"), id, Some(5_000));
    sent.extensions_mut().insert(jar.clone());
    (call(&HttpTransport::h2c(), sent).await, jar)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_handing_the_jar_a_new_token_is_replayed_once_with_it() {
    let server = Server::start(Policy::Csrf { unran: 0 }).await;
    let (result, jar) = call_with_jar(&server, "csrf").await;
    assert_eq!(result.ok(), Some(403));
    assert_eq!(jar.cookies().len(), 1);
    let seen = server.state.headers.lock().expect("headers").clone();
    assert_eq!(seen.len(), 2);
    assert!(!seen[0].contains_key("cookie") && !seen[0].contains_key("x-csrf-token"));
    assert_eq!(seen[1]["cookie"], "sid=abc");
    assert_eq!(seen[1]["x-csrf-token"], "t1");
    assert_eq!(
        seen[1]["origin"],
        format!("http://{}", server.addr).as_str()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_replayed_for_never_running_is_not_replayed_for_its_token_too() {
    let server = Server::start(Policy::Csrf { unran: 1 }).await;
    let (result, _) = call_with_jar(&server, "both").await;
    assert_eq!(result.ok(), Some(403));
    assert_eq!(server.attempts("both").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_without_a_jar_is_not_replayed_for_a_token() {
    let server = Server::start(Policy::Csrf { unran: 0 }).await;
    let sent = request(&server.uri("http"), "bare", None);
    assert_eq!(call(&HttpTransport::h2c(), sent).await.ok(), Some(403));
    assert_eq!(server.attempts("bare").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_replay_past_the_deadline() {
    let server = Server::start(Policy::Refuse {
        times: 1,
        delay: Duration::from_millis(120),
    })
    .await;
    let result = call(
        &HttpTransport::h2c(),
        request(&server.uri("http"), "late", Some(60)),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(server.attempts("late").len(), 1);
}

/// The `x-client-sdk` values of the one request the server saw.
fn named_sdks(server: &Server) -> Vec<String> {
    let seen = server.headers();
    assert_eq!(seen.len(), 1);
    seen[0]
        .get_all("x-client-sdk")
        .iter()
        .map(|value| value.to_str().expect("ASCII").to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_names_no_sdk_is_sent_naming_the_transport() {
    let server = Server::start(Policy::Answer).await;
    let sent = request(&server.uri("http"), "bare", None);
    let status = call(&HttpTransport::h2c(), sent).await;
    assert_eq!(status.expect("served"), 200);
    let own = env!("CARGO_PKG_VERSION");
    assert_eq!(
        named_sdks(&server),
        [format!("rust/{own};core={own};runtime=native")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sdk_a_request_names_is_kept() {
    let server = Server::start(Policy::Answer).await;
    let mut sent = request(&server.uri("http"), "named", None);
    let value = "rust/9.9.9;core=8.8.8;runtime=native";
    sent.headers_mut()
        .insert("x-client-sdk", http::HeaderValue::from_static(value));
    let status = call(&HttpTransport::h2c(), sent).await;
    assert_eq!(status.expect("served"), 200);
    assert_eq!(named_sdks(&server), [value]);
}

fn with_deadline(mut request: Request<ClientBody>, within: Duration) -> Request<ClientBody> {
    request
        .extensions_mut()
        .insert(Deadline(rt::Instant::now() + within));
    request
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_states_the_time_remaining_in_the_timeout_header() {
    let server = Server::start(Policy::Answer).await;
    let transport = HttpTransport::h2c();
    let result = call(
        &transport,
        with_deadline(
            request(&server.uri("http"), "stated", Some(60_000)),
            Duration::from_secs(5),
        ),
    )
    .await;
    assert_eq!(result.ok(), Some(200));
    let attempts = server.attempts("stated");
    assert_eq!(attempts.len(), 1);
    let stated: u64 = attempts[0]
        .as_deref()
        .expect("timeout header")
        .parse()
        .expect("ms");
    assert!(
        (1..=5_000).contains(&stated),
        "the header states the deadline's remainder, got {stated}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passed_deadline_answers_deadline_exceeded_without_sending() {
    let server = Server::start(Policy::Answer).await;
    let transport = HttpTransport::h2c();
    let result = call(
        &transport,
        with_deadline(
            request(&server.uri("http"), "expired", None),
            Duration::ZERO,
        ),
    )
    .await;
    let error = result.expect_err("an expired deadline is not sent");
    assert_eq!(error.code, connectrpc::ErrorCode::DeadlineExceeded);
    assert_eq!(server.attempts("expired"), Vec::<Option<String>>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_that_passes_before_the_response_head_answers_deadline_exceeded() {
    let server = Server::start(Policy::Refuse {
        times: 1,
        delay: Duration::from_millis(500),
    })
    .await;
    let started = std::time::Instant::now();
    let result = call(
        &HttpTransport::h2c(),
        with_deadline(
            request(&server.uri("http"), "slow", None),
            Duration::from_millis(100),
        ),
    )
    .await;
    let error = result.expect_err("the head did not arrive in time");
    assert_eq!(error.code, connectrpc::ErrorCode::DeadlineExceeded);
    assert!(
        started.elapsed() < Duration::from_millis(450),
        "the call gave up at its deadline, not at the server's pace"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_streaming_body_is_never_replayed() {
    let server = Server::start(Policy::Refuse {
        times: 1,
        delay: Duration::ZERO,
    })
    .await;
    let frames = futures_util::stream::iter(vec![Ok::<_, ConnectError>(http_body::Frame::data(
        Bytes::from_static(b"{}"),
    ))]);
    let body = http_body_util::StreamBody::new(frames).boxed();
    let result = call(
        &HttpTransport::h2c(),
        request_with(&server.uri("http"), "stream", None, body),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(server.attempts("stream").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_http1_only_server_fails_cleanly() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let service = hyper::service::service_fn(|_request| async {
                Ok::<_, std::convert::Infallible>(Response::new(
                    http_body_util::Empty::<Bytes>::new(),
                ))
            });
            tokio::spawn(
                hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(tcp), service),
            );
        }
    });
    let uri = format!("http://127.0.0.1:{}/test.v1.Echo/Call", addr.port());
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        call(&HttpTransport::h2c(), request(&uri, "h1", None)),
    )
    .await;
    assert!(
        matches!(outcome, Ok(Err(_))),
        "fails, and does not hang: {outcome:?}"
    );
}

/// What a TLS listener saw from a client: the first byte on the wire, and the
/// application data after the handshake.
#[derive(Default)]
struct Seen {
    first_wire_bytes: Mutex<Vec<u8>>,
    application_data: Mutex<Vec<u8>>,
    /// Signalled once the listener is done with a connection.
    closed: tokio::sync::Notify,
}

/// A TLS listener that completes the handshakes its ALPN offer allows, records
/// what the client sends for up to 500 ms, then closes. It never answers.
async fn spy(acceptor: tokio_rustls::TlsAcceptor) -> (SocketAddr, Arc<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let seen = Arc::new(Seen::default());
    let recording = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, seen) = (acceptor.clone(), Arc::clone(&recording));
            tokio::spawn(async move {
                let mut head = [0_u8; 5];
                let peeked = tcp.peek(&mut head).await.unwrap_or(0);
                seen.first_wire_bytes
                    .lock()
                    .expect("seen")
                    .extend_from_slice(&head[..peeked]);
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    seen.closed.notify_one();
                    return;
                };
                let mut buf = [0_u8; 4096];
                while let Ok(Ok(n)) =
                    tokio::time::timeout(Duration::from_millis(500), tls.read(&mut buf)).await
                {
                    if n == 0 {
                        break;
                    }
                    seen.application_data
                        .lock()
                        .expect("seen")
                        .extend_from_slice(&buf[..n]);
                }
                seen.closed.notify_one();
            });
        }
    });
    (addr, seen)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// A call through `fleet` to a TLS server offering `alpn` fails in bounded
/// time, and the server saw a TLS handshake and no HTTP/1.1 request.
async fn assert_fails_without_http1(alpn: Vec<Vec<u8>>) {
    let (acceptor, client) = tls_pair_offering(alpn);
    let (addr, seen) = spy(acceptor).await;
    let uri = format!("https://127.0.0.1:{}/test.v1.Echo/Call", addr.port());
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        call(&HttpTransport::fleet(client), request(&uri, "alpn", None)),
    )
    .await;
    assert!(
        matches!(outcome, Ok(Err(_))),
        "fails, and does not hang: {outcome:?}"
    );

    tokio::time::timeout(Duration::from_secs(10), seen.closed.notified())
        .await
        .expect("spy saw the connection end");
    let wire = seen.first_wire_bytes.lock().expect("seen").clone();
    assert_eq!(
        wire.first(),
        Some(&0x16),
        "the wire starts with a TLS handshake"
    );
    assert!(!contains(&wire, b"POST ") && !contains(&wire, b"HTTP/"));
    let data = seen.application_data.lock().expect("seen").clone();
    assert!(
        !contains(&data, b"HTTP/1.") && !contains(&data, b"POST "),
        "no HTTP/1.1 request reached the server: {data:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tls_server_offering_only_http1_fails_cleanly() {
    assert_fails_without_http1(vec![b"http/1.1".to_vec()]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tls_server_offering_no_alpn_fails_cleanly() {
    assert_fails_without_http1(Vec::new()).await;
}

#[test]
fn a_connection_outlives_the_runtime_that_opened_it() {
    let host = tokio::runtime::Runtime::new().expect("server runtime");
    let server = host.block_on(Server::start(Policy::Answer));
    let uri = server.uri("http");
    let transport = HttpTransport::h2c();

    let opener = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("opening runtime");
    let first = opener.block_on(call(&transport, request(&uri, "first", None)));
    assert_eq!(first.ok(), Some(200));
    drop(opener);

    let other = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("other runtime");
    let second = other.block_on(call(&transport, request(&uri, "second", None)));
    assert_eq!(second.ok(), Some(200));
    assert_eq!(
        server.connections(),
        1,
        "the call reused the first runtime's connection"
    );
}

/// A peer that accepts TCP connections and closes each at once, so every dial
/// fails at the HTTP/2 handshake. Returns its port and the accept count.
async fn hanging_up_peer() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counting = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            counting.fetch_add(1, Ordering::SeqCst);
            drop(tcp);
        }
    });
    (port, accepted)
}

// One thread polls every call up to its wait for the peer's slot before the
// dial can report back, so all of them queue behind the first dial.
#[tokio::test]
async fn a_failed_dial_is_shared_with_every_caller_queued_behind_it() {
    let (port, accepted) = hanging_up_peer().await;
    // The peer hangs up before any TLS handshake, so the dial itself fails:
    // over cleartext the h2 preface is only written, and a dial could succeed.
    let (_acceptor, client) = tls_pair();
    let uri = format!("https://localhost:{port}/test.v1.Echo/Call");
    let transport = HttpTransport::fleet(client);

    let results = burst(&transport, &uri, 20).await;
    for result in &results {
        let error = result.as_ref().expect_err("the peer hangs up");
        assert!(failed_to_connect(error), "{error:?}");
        assert_eq!(never_ran(error), None, "a TLS failure is not replayed");
    }
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        1,
        "the burst dialed once, not once per caller"
    );

    let later = call(&transport, request(&uri, "later", None)).await;
    assert!(later.is_err());
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        2,
        "a caller arriving after the failure dials afresh"
    );
}

#[tokio::test]
async fn a_refused_certificate_is_never_replayed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counting = Arc::clone(&accepted);
    let (acceptor, _trusting) = tls_pair();
    let (_other, distrusting) = tls_pair();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            counting.fetch_add(1, Ordering::SeqCst);
            drop(acceptor.accept(tcp).await);
        }
    });
    let uri = format!("https://localhost:{port}/test.v1.Echo/Call");

    let error = call(
        &HttpTransport::tls(distrusting),
        request(&uri, "untrusted", None),
    )
    .await
    .expect_err("the certificate is not trusted");

    assert!(failed_to_connect(&error), "{error:?}");
    assert_eq!(never_ran(&error), None);
    assert_eq!(accepted.load(Ordering::SeqCst), 1, "one dial");
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_transport_closes_its_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let uri = format!(
        "http://127.0.0.1:{}/test.v1.Echo/Call",
        listener.local_addr().expect("addr").port()
    );
    let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut connection = h2::server::handshake(tcp).await.expect("handshake");
        while let Some(Ok((_request, mut respond))) = connection.accept().await {
            let response = Response::builder().status(200).body(()).expect("response");
            drop(respond.send_response(response, true));
        }
        closed_tx.send(()).ok();
    });

    let transport = HttpTransport::h2c();
    assert_eq!(
        call(&transport, request(&uri, "owned", None)).await.ok(),
        Some(200)
    );
    drop(transport);
    tokio::time::timeout(Duration::from_secs(5), closed_rx)
        .await
        .expect("the connection closed long before the idle timeout")
        .expect("server task");
}

/// A TLS acceptor offering `h2` for `localhost` and `127.0.0.1` (see [`tls_pair_offering`]), and a client config trusting
/// it with no ALPN of its own (the transport sets it).
fn tls_pair() -> (tokio_rustls::TlsAcceptor, Arc<rustls::ClientConfig>) {
    tls_pair_offering(vec![b"h2".to_vec()])
}

/// As [`tls_pair`], with the server offering `alpn` (none when empty).
fn tls_pair_offering(alpn: Vec<Vec<u8>>) -> (tokio_rustls::TlsAcceptor, Arc<rustls::ClientConfig>) {
    let certified =
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
            .expect("cert");
    let cert = certified.cert.der().clone();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());

    let server = server_config(Arc::clone(&provider), cert.clone(), key, alpn);

    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).expect("root");
    let client = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    (tokio_rustls::TlsAcceptor::from(server), Arc::new(client))
}

/// A server config presenting `cert` under `key` and offering `alpn`.
fn server_config(
    provider: Arc<rustls::crypto::CryptoProvider>,
    cert: rustls::pki_types::CertificateDer<'static>,
    key: rustls::pki_types::PrivatePkcs8KeyDer<'static>,
    alpn: Vec<Vec<u8>>,
) -> Arc<rustls::ServerConfig> {
    let mut server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .expect("server config");
    server.alpn_protocols = alpn;
    Arc::new(server)
}

/// The address of the interface the default route leaves by: a destination an
/// anchored peer may be dialed at, unlike loopback.
fn routable_ip() -> std::net::IpAddr {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").expect("udp socket");
    probe
        .connect("192.0.2.1:9")
        .expect("a route to a public address");
    probe.local_addr().expect("local address").ip()
}

/// A TLS acceptor whose leaf names `ip` in an iPAddress SAN (and `dns` in a
/// DNS SAN), issued by a fresh CA; the CA's PEM is the anchor.
fn anchored_pair(ip: std::net::IpAddr, dns: &[&str]) -> (tokio_rustls::TlsAcceptor, String) {
    let mut names: Vec<_> = dns
        .iter()
        .map(|name| rcgen::SanType::DnsName((*name).try_into().expect("dns")))
        .collect();
    if names.is_empty() {
        names.push(rcgen::SanType::IpAddress(ip));
    }
    anchored_leaf(names)
}

/// As [`anchored_pair`], with a leaf whose subjectAltNames are `names`.
fn anchored_leaf(names: Vec<rcgen::SanType>) -> (tokio_rustls::TlsAcceptor, String) {
    let ca_key = rcgen::KeyPair::generate().expect("ca key");
    let mut ca = rcgen::CertificateParams::new(Vec::new()).expect("ca params");
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    let ca = ca.self_signed(&ca_key).expect("ca");
    let leaf_key = rcgen::KeyPair::generate().expect("leaf key");
    let mut leaf = rcgen::CertificateParams::new(Vec::new()).expect("leaf params");
    leaf.subject_alt_names = names;
    let leaf_cert = leaf.signed_by(&leaf_key, &ca, &ca_key).expect("leaf");
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let server = server_config(provider, leaf_cert.der().clone(), key, vec![b"h2".to_vec()]);
    (tokio_rustls::TlsAcceptor::from(server), ca.pem())
}

fn anchored_uri(ip: std::net::IpAddr, server: &Server) -> String {
    format!("https://{ip}:{}/test.v1.Echo/Call", server.addr.port())
}

fn refused_with(error: &ConnectError, code: &str, class: connectrpc::ErrorCode) {
    assert_eq!(error.code, class, "{error:?}");
    let info = api_bones::connect::error_info(error).expect("a typed refusal");
    assert_eq!((info.code.as_str(), info.emitter.as_str()), (code, "bones"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anchored_transport_serves_a_peer_its_anchor_vouches_for_and_shares_one_connection() {
    let ip = routable_ip();
    let (acceptor, pem) = anchored_pair(ip, &[]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    let results = burst(
        &HttpTransport::anchored(&anchor),
        &anchored_uri(ip, &server),
        20,
    )
    .await;
    all_ok(&server, &results);
    assert_eq!(server.connections(), 1);
}

/// Two anchored servers on one address, each under a CA of its own.
struct Generations {
    ip: std::net::IpAddr,
    old: Server,
    old_pem: String,
    new: Server,
    new_pem: String,
}

impl Generations {
    async fn start() -> Self {
        let ip = routable_ip();
        let (old_acceptor, old_pem) = anchored_pair(ip, &[]);
        let (new_acceptor, new_pem) = anchored_pair(ip, &[]);
        Self {
            ip,
            old: Server::start_on(&ip.to_string(), Policy::Answer, Some(old_acceptor)).await,
            old_pem,
            new: Server::start_on(&ip.to_string(), Policy::Answer, Some(new_acceptor)).await,
            new_pem,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anchor_holding_both_generations_serves_either_and_a_rotated_anchor_drops_the_old() {
    let Generations {
        ip,
        old,
        old_pem,
        new,
        new_pem,
    } = Generations::start().await;
    let overlap =
        ServerAnchor::from_pem(format!("{old_pem}{new_pem}").as_bytes()).expect("overlap");
    let transport = HttpTransport::anchored(&overlap);
    for server in [&old, &new] {
        let status = call(
            &transport,
            request(&anchored_uri(ip, server), "overlap", None),
        )
        .await;
        assert_eq!(status.expect("served"), 200);
    }
    let rotated =
        HttpTransport::anchored(&ServerAnchor::from_pem(new_pem.as_bytes()).expect("new"));
    let refused = call(&rotated, request(&anchored_uri(ip, &old), "rotated", None))
        .await
        .expect_err("the old CA is no longer trusted");
    refused_with(
        &refused,
        PEER_ANCHOR_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
    assert_eq!(
        call(&rotated, request(&anchored_uri(ip, &new), "rotated", None))
            .await
            .expect("served"),
        200
    );
}

/// A client identity whose leaf authenticates a client.
fn client_identity() -> ClientIdentity {
    client_identity_naming(&[])
}

/// [`client_identity`] whose leaf names the URIs `ids`.
fn client_identity_naming(ids: &[&str]) -> ClientIdentity {
    let key = rcgen::KeyPair::generate().expect("key");
    let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
    params.subject_alt_names = ids
        .iter()
        .map(|&id| rcgen::SanType::URI(id.try_into().expect("ia5")))
        .collect();
    let cert = params.self_signed(&key).expect("certificate");
    ClientIdentity::from_pem(cert.pem().as_bytes(), key.serialize_pem().as_bytes())
        .expect("identity")
}

/// One request to `server` presenting `identity` under the anchor `pem`.
async fn presented(
    pem: &str,
    identity: &ClientIdentity,
    ip: std::net::IpAddr,
    server: &Server,
) -> Result<u16, ConnectError> {
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    call(
        &HttpTransport::presenting(&anchor, identity),
        request(&anchored_uri(ip, server), "peer", None),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_presenting_any_one_expected_id_completes_the_handshake_and_no_other() {
    let ip = routable_ip();
    // The leaf names no host: the expected ID is what admits it.
    let id = "spiffe://prod/b".try_into().expect("ia5");
    let (acceptor, pem) = anchored_leaf(vec![rcgen::SanType::URI(id)]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;

    let among = client_identity()
        .expecting_peers(&["spiffe://prod/a", "spiffe://prod/b"])
        .expect("SPIFFE IDs");
    assert_eq!(
        presented(&pem, &among, ip, &server).await.expect("served"),
        200
    );

    let absent = client_identity()
        .expecting_peers(&["spiffe://prod/a", "spiffe://prod/c"])
        .expect("SPIFFE IDs");
    refused_with(
        &presented(&pem, &absent, ip, &server)
            .await
            .expect_err("not expected"),
        PEER_IDENTITY_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );

    presented(&pem, &client_identity(), ip, &server)
        .await
        .expect_err("with no expected ID the leaf must name the URL host");
}

/// A server presenting `spiffe://prod/b` under its own CA, and a transport
/// anchored on that CA that expects the peer to present `expected`; the URI is
/// the server's.
async fn peer_b_expected_as(expected: &str) -> (Server, HttpTransport, String) {
    let ip = routable_ip();
    let id = "spiffe://prod/b".try_into().expect("ia5");
    let (acceptor, pem) = anchored_leaf(vec![rcgen::SanType::URI(id)]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    let identity = client_identity()
        .expecting_peers(&[expected])
        .expect("SPIFFE IDs");
    let transport = HttpTransport::presenting(&anchor, &identity);
    let uri = anchored_uri(ip, &server);
    (server, transport, uri)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preconnect_opens_one_connection_and_sends_no_request_and_the_next_send_reuses_it() {
    let (server, transport, uri) = peer_b_expected_as("spiffe://prod/b").await;

    transport
        .preconnect(&uri.parse().expect("uri"))
        .await
        .expect("the pinned peer is dialed");
    // A request that was going to arrive has had time to.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.connections(), 1);
    assert!(
        server.headers().is_empty(),
        "preconnect wrote a request: {:?}",
        server.headers()
    );

    transport
        .preconnect(&uri.parse().expect("uri"))
        .await
        .expect("a peer with an open connection stays as it is");
    assert_eq!(
        call(&transport, request(&uri, "after", None))
            .await
            .expect("served"),
        200
    );
    assert_eq!(server.connections(), 1);
    assert_eq!(server.headers().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preconnect_to_a_peer_that_is_not_the_pinned_one_is_refused_as_a_send_would_be() {
    let (server, transport, uri) = peer_b_expected_as("spiffe://prod/other").await;

    let refusal = transport
        .preconnect(&uri.parse().expect("uri"))
        .await
        .expect_err("the peer is not the expected one");
    refused_with(
        &refusal,
        PEER_IDENTITY_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
    assert_eq!(server.headers().len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preconnect_refuses_a_uri_the_transport_does_not_serve_without_dialing() {
    let server = Server::start(Policy::Answer).await;
    let error = HttpTransport::h2c()
        .preconnect(&server.uri("https").parse().expect("uri"))
        .await
        .expect_err("a cleartext transport serves no https peer");
    assert_eq!(error.code, connectrpc::ErrorCode::InvalidArgument);
    assert_eq!(server.connections(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preconnect_to_a_peer_nobody_listens_at_fails_within_its_bound() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        listener.local_addr().expect("addr").port()
    };
    let (_acceptor, client) = tls_pair();
    let started = std::time::Instant::now();
    let error = HttpTransport::fleet(client)
        .preconnect(&format!("https://localhost:{port}/").parse().expect("uri"))
        .await
        .expect_err("nothing listens");
    assert_eq!(error.code, connectrpc::ErrorCode::Unavailable);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_carrying_a_presentation_is_sent_over_its_one_presenting_connection() {
    let ip = routable_ip();
    let (acceptor, pem) = anchored_pair(ip, &[]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    let presentation = ClientPresentation::new(&anchor, &client_identity());
    let carrying = |uri: &str| {
        let mut sent = request(uri, "carried", None);
        sent.extensions_mut().insert(presentation.clone());
        sent.headers_mut()
            .insert("authorization", http::HeaderValue::from_static("Bearer x"));
        sent
    };
    for transport in [
        HttpTransport::h2c(),
        HttpTransport::tls(api_bones::connect::client_tls_config()),
    ] {
        let status = call(&transport, carrying(&anchored_uri(ip, &server))).await;
        assert_eq!(status.expect("served"), 200);
    }
    assert_eq!(server.connections(), 1);
    assert!(
        server
            .headers()
            .iter()
            .all(|headers| !headers.contains_key("authorization"))
    );

    let clear = format!("http://{ip}:{}/test.v1.Echo/Call", server.addr.port());
    refused_with(
        &call(&HttpTransport::h2c(), carrying(&clear))
            .await
            .expect_err("never in the clear"),
        INSECURE_ANCHORED_PEER,
        connectrpc::ErrorCode::FailedPrecondition,
    );
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anchored_transport_refuses_a_request_presenting_another_anchor_or_identity() {
    let ip = routable_ip();
    let (acceptor, pem) = anchored_pair(ip, &[]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    let other = ServerAnchor::from_pem(anchored_pair(ip, &[]).1.as_bytes()).expect("anchor");
    let (own, another) = (client_identity(), client_identity());
    let carrying = |uri: &str, anchor: &ServerAnchor, identity: &ClientIdentity| {
        let mut sent = request(uri, "carried", None);
        sent.extensions_mut()
            .insert(ClientPresentation::new(anchor, identity));
        sent
    };
    let presenting = HttpTransport::presenting(&anchor, &own);
    let anchor_only = HttpTransport::anchored(&anchor);
    // TEST-NET-1 answers nobody: a refusal here was made before any connection.
    let unroutable = "https://192.0.2.1:9/test.v1.Echo/Call";
    for (transport, anchor, identity) in [
        (&presenting, &other, &another),
        (&presenting, &other, &own),
        (&presenting, &anchor, &another),
        (&anchor_only, &anchor, &own),
    ] {
        let error = call(transport, carrying(unroutable, anchor, identity))
            .await
            .expect_err("refused");
        assert_eq!(
            error.code,
            connectrpc::ErrorCode::FailedPrecondition,
            "{error:?}"
        );
    }
    let uri = anchored_uri(ip, &server);
    let status = call(&presenting, carrying(&uri, &anchor, &own)).await;
    assert_eq!(status.expect("served"), 200);
    assert_eq!(server.connections(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_identity_under_another_anchor_is_served_by_it_and_no_longer_by_the_old() {
    let Generations {
        ip,
        old,
        old_pem,
        new,
        new_pem,
    } = Generations::start().await;
    let identity = client_identity();

    assert_eq!(
        presented(&old_pem, &identity, ip, &old)
            .await
            .expect("served"),
        200
    );
    assert_eq!(
        presented(&new_pem, &identity, ip, &new)
            .await
            .expect("served"),
        200
    );
    refused_with(
        &presented(&new_pem, &identity, ip, &old)
            .await
            .expect_err("the old anchor is gone"),
        PEER_ANCHOR_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chain_the_anchor_does_not_vouch_for_is_refused_with_its_code() {
    let ip = routable_ip();
    let (acceptor, _served_by) = anchored_pair(ip, &[]);
    let (_unused, other_pem) = anchored_pair(ip, &[]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(other_pem.as_bytes()).expect("anchor");
    let error = call(
        &HttpTransport::anchored(&anchor),
        request(&anchored_uri(ip, &server), "x", None),
    )
    .await
    .expect_err("refused");
    refused_with(
        &error,
        PEER_ANCHOR_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
    assert_eq!(server.attempts("x").len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_leaf_naming_a_dns_host_does_not_serve_an_ip_url() {
    let ip = routable_ip();
    let (acceptor, pem) = anchored_pair(ip, &["peer.test"]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    let error = call(
        &HttpTransport::anchored(&anchor),
        request(&anchored_uri(ip, &server), "x", None),
    )
    .await
    .expect_err("refused");
    refused_with(
        &error,
        PEER_ANCHOR_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_loopback_destination_is_refused_before_any_connection_is_made() {
    let ip: std::net::IpAddr = "127.0.0.1".parse().expect("ip");
    let (acceptor, pem) = anchored_pair(ip, &[]);
    let server = Server::start_on("127.0.0.1", Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    let transport = HttpTransport::anchored(&anchor);
    for host in ["127.0.0.1", "localhost"] {
        let uri = format!("https://{host}:{}/test.v1.Echo/Call", server.addr.port());
        let error = call(&transport, request(&uri, "x", None))
            .await
            .expect_err("refused");
        refused_with(
            &error,
            PEER_DESTINATION_REFUSED,
            connectrpc::ErrorCode::FailedPrecondition,
        );
    }
    assert_eq!(server.connections(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anchored_transport_refuses_http_and_userinfo_before_any_socket() {
    let ip = routable_ip();
    let (acceptor, pem) = anchored_pair(ip, &[]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let transport =
        HttpTransport::anchored(&ServerAnchor::from_pem(pem.as_bytes()).expect("anchor"));
    for uri in [
        format!("http://{ip}:{}/test.v1.Echo/Call", server.addr.port()),
        format!(
            "https://user:secret@{ip}:{}/test.v1.Echo/Call",
            server.addr.port()
        ),
    ] {
        let error = call(&transport, request(&uri, "x", None))
            .await
            .expect_err("refused");
        refused_with(
            &error,
            INSECURE_ANCHORED_PEER,
            connectrpc::ErrorCode::FailedPrecondition,
        );
    }
    assert_eq!(server.connections(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anchor_with_no_live_certificate_is_unusable_at_dial_time() {
    let key = rcgen::KeyPair::generate().expect("key");
    let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    params.not_before = rcgen::date_time_ymd(2000, 1, 1);
    params.not_after = rcgen::date_time_ymd(2001, 1, 1);
    let expired = params.self_signed(&key).expect("expired");
    let anchor = ServerAnchor::from_pem(expired.pem().as_bytes()).expect("a well-formed anchor");
    let ip = routable_ip();
    let (acceptor, _pem) = anchored_pair(ip, &[]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let error = call(
        &HttpTransport::anchored(&anchor),
        request(&anchored_uri(ip, &server), "x", None),
    )
    .await
    .expect_err("refused");
    refused_with(
        &error,
        UNUSABLE_ANCHOR,
        connectrpc::ErrorCode::FailedPrecondition,
    );
}

const CREDENTIALS: [&str; 4] = [
    "authorization",
    "cookie",
    "brefwiz-relayed-credential",
    "x-csrf-token",
];

fn with_credentials(uri: &str, id: &str) -> Request<ClientBody> {
    let mut request = request(uri, id, None);
    for name in CREDENTIALS {
        request
            .headers_mut()
            .insert(name, http::HeaderValue::from_static("opaque-test-value"));
    }
    request
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anchored_transport_sends_a_foreign_peer_none_of_the_callers_credentials() {
    let ip = routable_ip();
    let (acceptor, pem) = anchored_pair(ip, &[]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    let status = call(
        &HttpTransport::anchored(&anchor),
        with_credentials(&anchored_uri(ip, &server), "creds"),
    )
    .await;
    assert_eq!(status.expect("served"), 200);
    let seen = server.headers();
    assert_eq!(seen.len(), 1);
    for name in CREDENTIALS {
        assert!(!seen[0].contains_key(name), "{name} reached the peer");
    }
    assert_eq!(seen[0].get("x-request-id").expect("kept"), "creds");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fleet_transport_still_carries_the_callers_credentials() {
    let (acceptor, client) = tls_pair();
    let server = Server::start_with(Policy::Answer, Some(acceptor)).await;
    // The certificate lists the loopback address, so the connection needs no name lookup.
    let uri = format!("https://127.0.0.1:{}/test.v1.Echo/Call", server.addr.port());
    let t = std::time::Instant::now();
    let status = call(
        &HttpTransport::fleet(client),
        with_credentials(&uri, "creds"),
    )
    .await;
    assert_eq!(
        status.unwrap_or_else(|e| panic!("after {:?}: {e:?}", t.elapsed())),
        200
    );
    let seen = server.headers();
    for name in CREDENTIALS {
        assert!(seen[0].contains_key(name), "{name} was stripped");
    }
}

// A fleet connection is replaced before it ends. The server below is the real
// one over real TLS; what the tests read is the listener's own accept counter,
// the certificate serial each handshake presented, and the transport's events.

/// The transport's events from every test of this binary, as `name=value`
/// text. Tests tell theirs apart by the peer's port.
static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct FieldText(String);

impl tracing::field::Visit for FieldText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

struct Recorder;

impl tracing::Subscriber for Recorder {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "api_bones_transport"
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = FieldText(String::new());
        event.record(&mut fields);
        EVENTS.lock().expect("events").push(fields.0);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

fn record_events() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        tracing::subscriber::set_global_default(Recorder).expect("no other subscriber");
    });
}

/// The events named `name` that concern the peer on `port`.
fn events_named(name: &str, port: u16) -> Vec<String> {
    let (wanted, peer) = (format!("event=\"{name}\""), format!(":{port} "));
    EVENTS
        .lock()
        .expect("events")
        .iter()
        .filter(|event| event.contains(&wanted) && event.contains(&peer))
        .cloned()
        .collect()
}

/// Polls `probe` until it answers, failing the test after ten seconds.
async fn eventually<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(found) = probe() {
            return found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A certificate authority and the leaves it issues.
struct Authority {
    cert: rcgen::Certificate,
    key: rcgen::KeyPair,
}

impl Authority {
    fn new() -> Self {
        let key = rcgen::KeyPair::generate().expect("ca key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("ca params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
        let cert = params.self_signed(&key).expect("ca");
        Self { cert, key }
    }

    /// A leaf naming `localhost`, with the given certificate serial.
    fn issue(&self, serial: u64) -> (rustls::pki_types::CertificateDer<'static>, rcgen::KeyPair) {
        let key = rcgen::KeyPair::generate().expect("leaf key");
        let mut params =
            rcgen::CertificateParams::new(vec!["localhost".to_owned()]).expect("leaf params");
        params.serial_number = Some(rcgen::SerialNumber::from(serial));
        let cert = params.signed_by(&key, &self.cert, &self.key).expect("leaf");
        (cert.der().clone(), key)
    }

    fn roots(&self) -> rustls::RootCertStore {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.cert.der().clone()).expect("root");
        roots
    }
}

/// The client certificate the next handshake presents; swapping it is an SVID
/// rotation.
#[derive(Debug)]
struct Rotating(Mutex<Arc<rustls::sign::CertifiedKey>>);

impl Rotating {
    fn certified(
        cert: rustls::pki_types::CertificateDer<'static>,
        key: &rcgen::KeyPair,
    ) -> Arc<rustls::sign::CertifiedKey> {
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()),
        );
        let signer = rustls::crypto::aws_lc_rs::sign::any_supported_type(&key).expect("signer");
        Arc::new(rustls::sign::CertifiedKey::new(vec![cert], signer))
    }

    fn rotate_to(&self, next: Arc<rustls::sign::CertifiedKey>) {
        *self.0.lock().expect("certificate") = next;
    }
}

impl rustls::client::ResolvesClientCert for Rotating {
    fn resolve(
        &self,
        _roots: &[&[u8]],
        _schemes: &[rustls::SignatureScheme],
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(Arc::clone(&self.0.lock().expect("certificate")))
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// The serial of a DER certificate, as a number.
fn serial_of(cert: &rustls::pki_types::CertificateDer<'_>) -> u64 {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert).expect("certificate");
    parsed
        .raw_serial()
        .iter()
        .fold(0, |serial, byte| (serial << 8) | u64::from(*byte))
}

/// A TLS server that behaves as `policy` says and notes the serial of each
/// client certificate it is shown. Its `stalled`th accepted connection (when
/// there is one) is accepted at TCP and then left silent, never handshaking.
async fn start_listening(
    policy: Policy,
    acceptor: tokio_rustls::TlsAcceptor,
    stalled: Option<usize>,
    serials: Arc<Mutex<Vec<u64>>>,
) -> Server {
    let (listener, addr, state) = bind_with_state("127.0.0.1", policy).await;
    accept_each(listener, &state, move |tcp, index, state| {
        if stalled == Some(index) {
            drop(tokio::spawn(async move {
                let _silent = tcp;
                std::future::pending::<()>().await;
            }));
            return;
        }
        let (acceptor, serials) = (acceptor.clone(), Arc::clone(&serials));
        drop(tokio::spawn(async move {
            let tls = state.handshake(&acceptor, tcp).await;
            let shown = tls
                .get_ref()
                .1
                .peer_certificates()
                .and_then(<[_]>::first)
                .map(serial_of);
            let full = tls.get_ref().1.handshake_kind() == Some(rustls::HandshakeKind::Full);
            state.full_handshakes.lock().expect("kinds").push(full);
            if let Some(serial) = shown {
                serials.lock().expect("serials").push(serial);
            }
            serve(tls, index, state).await;
        }));
    });
    Server { addr, state }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goaway_is_answered_by_a_successor_before_any_request_needs_it() {
    record_events();
    let (acceptor, client) = tls_pair();
    let server = Server::start_with(Policy::GoAwayAfter(1), Some(acceptor)).await;
    let uri = server.uri("https");
    let transport = HttpTransport::fleet(client);

    let t = std::time::Instant::now();
    let first = call(&transport, request(&uri, "first", None)).await;
    assert_eq!(
        first.unwrap_or_else(|e| panic!("after {:?}: {e:?}", t.elapsed())),
        200
    );

    let port = server.addr.port();
    let replaced = eventually("the successor to take over", || {
        events_named("connection_replaced", port).pop()
    })
    .await;
    assert!(replaced.contains("reason=\"drain\""), "{replaced}");
    assert_eq!(
        server.connections(),
        2,
        "the successor was dialed with no request in flight"
    );

    let next = call(&transport, request(&uri, "next", None)).await;
    assert_eq!(next.ok(), Some(200));
    assert_eq!(server.connections(), 2, "the request dialed nothing");
    assert_eq!(server.attempts("next").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_successor_handshake_presents_the_certificate_rotated_since_the_first() {
    record_events();
    let authority = Authority::new();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());

    let (server_cert, server_key) = authority.issue(1);
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(authority.roots()),
        Arc::clone(&provider),
    )
    .build()
    .expect("client verifier");
    let mut server_config = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![server_cert],
            rustls::pki_types::PrivatePkcs8KeyDer::from(server_key.serialize_der()).into(),
        )
        .expect("server config");
    server_config.alpn_protocols = vec![b"h2".to_vec()];

    let (before, before_key) = authority.issue(1001);
    let (after, after_key) = authority.issue(1002);
    let svid = Arc::new(Rotating(Mutex::new(Rotating::certified(
        before,
        &before_key,
    ))));
    let client = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(authority.roots())
        .with_client_cert_resolver(Arc::clone(&svid) as _);

    let serials = Arc::new(Mutex::new(Vec::new()));
    let server = start_listening(
        Policy::GoAwayAfter(2),
        tokio_rustls::TlsAcceptor::from(Arc::new(server_config)),
        None,
        Arc::clone(&serials),
    )
    .await;
    let uri = server.uri("https");
    let transport = HttpTransport::fleet(Arc::new(client));

    assert_eq!(
        call(&transport, request(&uri, "before", None)).await.ok(),
        Some(200)
    );
    svid.rotate_to(Rotating::certified(after, &after_key));
    assert_eq!(
        call(&transport, request(&uri, "drained", None)).await.ok(),
        Some(200),
        "the second request is the one the server answers with a GOAWAY"
    );

    let port = server.addr.port();
    eventually("the successor to take over", || {
        events_named("connection_replaced", port).pop()
    })
    .await;
    assert_eq!(
        *serials.lock().expect("serials"),
        [1001, 1002],
        "the successor presented the rotated certificate"
    );
    assert_eq!(
        *server.state.full_handshakes.lock().expect("kinds"),
        [true, true],
        "every fleet handshake is a full one, never a resumed ticket"
    );
    assert_eq!(
        call(&transport, request(&uri, "after", None)).await.ok(),
        Some(200)
    );
    assert_eq!(server.connections(), 2, "the request dialed nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_successor_that_stalls_is_logged_at_the_connect_bound_and_the_next_request_dials() {
    record_events();
    let (acceptor, client) = tls_pair();
    let server = start_listening(Policy::GoAwayAfter(1), acceptor, Some(1), Arc::default()).await;
    let uri = server.uri("https");
    let port = server.addr.port();
    let transport = HttpTransport::fleet(client);

    assert_eq!(
        call(&transport, request(&uri, "first", None)).await.ok(),
        Some(200)
    );
    let failed = eventually("the failed replacement to be logged", || {
        events_named("connection_replacement_failed", port).pop()
    })
    .await;
    assert!(failed.contains("reason=\"drain\""), "{failed}");
    assert!(failed.contains("within"), "{failed}");
    let bounded = events_named("connection_establishment_bound_exceeded", port);
    assert_eq!(bounded.len(), 1, "{bounded:?}");
    assert!(bounded[0].contains("bound_ms=250"), "{bounded:?}");
    assert_eq!(
        events_named("connection_replaced", port),
        Vec::<String>::new(),
        "a failed successor replaces nothing"
    );
    assert_eq!(server.connections(), 2, "one attempt, not retried");

    let started = tokio::time::Instant::now();
    let next = call(&transport, request(&uri, "next", None)).await;
    assert_eq!(next.ok(), Some(200));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the request dialed within the bound: {:?}",
        started.elapsed()
    );
    assert_eq!(server.connections(), 3, "the request dialed for itself");
}

const POLICY_PEER: &str = "spiffe://prod/svc/ledger";
const POLICY_CALLER: &str = "spiffe://prod/svc/ada";

/// A policy answering what a test states, recording what it was asked.
#[derive(Default)]
struct Stated {
    accepted: Vec<&'static str>,
    accepted_refusal: Option<Refusal>,
    chain_refusal: Option<Refusal>,
    owns: Mutex<Vec<Option<String>>>,
}

impl Stated {
    fn accepting(accepted: &[&'static str]) -> Self {
        Self {
            accepted: accepted.to_vec(),
            ..Self::default()
        }
    }
}

impl PeerPolicy for Stated {
    fn accepted(&self, own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        self.owns.lock().expect("owns").push(own.map(str::to_owned));
        match self.accepted_refusal {
            Some(refusal) => Err(refusal),
            None => Ok(self.accepted.iter().map(|&id| id.to_owned()).collect()),
        }
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        self.chain_refusal.map_or(Ok(()), Err)
    }
}

/// A server whose leaf names both `ip` and [`POLICY_PEER`], and its anchor.
async fn policy_server(ip: std::net::IpAddr) -> (Server, ServerAnchor) {
    let id = POLICY_PEER.try_into().expect("ia5");
    let (acceptor, pem) =
        anchored_leaf(vec![rcgen::SanType::IpAddress(ip), rcgen::SanType::URI(id)]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    (server, anchor)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_is_asked_once_per_connection_and_shares_it_with_no_other_transport() {
    let ip = routable_ip();
    let (server, anchor) = policy_server(ip).await;
    let uri = anchored_uri(ip, &server);
    let policy = Arc::new(Stated::accepting(&[POLICY_PEER]));
    let policed = HttpTransport::anchored_with(&anchor, policy.clone());

    for (transport, id) in [(&policed, "first"), (&policed.clone(), "second")] {
        let status = call(transport, request(&uri, id, None)).await;
        assert_eq!(status.expect("served"), 200);
    }
    assert_eq!(server.connections(), 1);
    assert_eq!(*policy.owns.lock().expect("owns"), [None]);

    let unpoliced = HttpTransport::anchored(&anchor);
    let status = call(&unpoliced, request(&uri, "third", None)).await;
    assert_eq!(status.expect("served"), 200);
    assert_eq!(server.connections(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_refusal_fails_the_call_before_it_is_sent() {
    use connectrpc::ErrorCode::{FailedPrecondition, Unavailable};

    let ip = routable_ip();
    let (server, anchor) = policy_server(ip).await;
    let uri = anchored_uri(ip, &server);
    for (policy, code, class) in [
        (
            Stated::accepting(&["spiffe://prod/svc/other"]),
            PEER_IDENTITY_REFUSED,
            Unavailable,
        ),
        // The leaf names the URL host: an empty set does not fall back to it.
        (Stated::accepting(&[]), PEER_IDENTITY_REFUSED, Unavailable),
        (
            Stated {
                accepted_refusal: Some(Refusal::UnusablePeerIdentity),
                ..Stated::default()
            },
            UNUSABLE_PEER_IDENTITY,
            FailedPrecondition,
        ),
        (
            Stated {
                chain_refusal: Some(Refusal::UnusableAnchor),
                ..Stated::accepting(&[POLICY_PEER])
            },
            UNUSABLE_ANCHOR,
            FailedPrecondition,
        ),
    ] {
        let transport = HttpTransport::anchored_with(&anchor, Arc::new(policy));
        let error = call(&transport, request(&uri, "refused", None))
            .await
            .expect_err("refused");
        refused_with(&error, code, class);
    }
    assert_eq!(server.attempts("refused"), [] as [Option<String>; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_cannot_admit_another_anchor_or_a_forbidden_destination() {
    let ip = routable_ip();
    let (server, _) = policy_server(ip).await;
    let (_, stranger) = policy_server(ip).await;
    let policy = Arc::new(Stated::accepting(&[POLICY_PEER]));
    let transport = HttpTransport::anchored_with(&stranger, policy.clone());

    let error = call(
        &transport,
        request(&anchored_uri(ip, &server), "unanchored", None),
    )
    .await
    .expect_err("refused");
    refused_with(
        &error,
        PEER_ANCHOR_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );

    let loopback = "https://127.0.0.1:9/test.v1.Echo/Call";
    let error = call(&transport, request(loopback, "forbidden", None))
        .await
        .expect_err("refused");
    refused_with(
        &error,
        PEER_DESTINATION_REFUSED,
        connectrpc::ErrorCode::FailedPrecondition,
    );

    assert!(policy.owns.lock().expect("owns").is_empty());
    assert_eq!(server.attempts("unanchored"), [] as [Option<String>; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_presenting_policy_is_asked_for_the_id_of_the_presented_leaf() {
    let ip = routable_ip();
    let (server, anchor) = policy_server(ip).await;
    let identity = client_identity_naming(&[POLICY_CALLER]);
    let policy = Arc::new(Stated::accepting(&[POLICY_PEER]));
    let uri = anchored_uri(ip, &server);

    let transport = HttpTransport::presenting_with(&anchor, &identity, policy.clone());
    let status = call(&transport, request(&uri, "presented", None)).await;
    assert_eq!(status.expect("served"), 200);
    assert_eq!(
        *policy.owns.lock().expect("owns"),
        [Some(POLICY_CALLER.to_owned())]
    );

    // The IDs the identity expects are required as well as the policy's.
    let expecting = identity
        .expecting_peers(&["spiffe://prod/svc/other"])
        .expect("SPIFFE IDs");
    let transport = HttpTransport::presenting_with(&anchor, &expecting, policy);
    let error = call(&transport, request(&uri, "expected", None))
        .await
        .expect_err("refused");
    refused_with(
        &error,
        PEER_IDENTITY_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
    assert_eq!(server.attempts("expected"), [] as [Option<String>; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policed_presentation_is_sent_only_where_its_policy_is_enforced() {
    let ip = routable_ip();
    let (server, anchor) = policy_server(ip).await;
    let identity = client_identity();
    let uri = anchored_uri(ip, &server);
    let presenting = |accepted: &[&'static str]| {
        ClientPresentation::new(&anchor, &identity).policed(Arc::new(Stated::accepting(accepted)))
    };
    let sent = |tag, presentation: ClientPresentation| {
        let mut sent = request(&uri, tag, None);
        sent.extensions_mut().insert(presentation);
        sent
    };

    let admitted = presenting(&[POLICY_PEER]);
    let status = call(&HttpTransport::h2c(), sent("admitted", admitted.clone())).await;
    assert_eq!(status.expect("served"), 200);

    let refused = presenting(&["spiffe://prod/svc/other"]);
    let error = call(&HttpTransport::h2c(), sent("refused", refused))
        .await
        .expect_err("refused");
    refused_with(
        &error,
        PEER_IDENTITY_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );

    let unenforced = HttpTransport::presenting(&anchor, &identity);
    let error = call(&unenforced, sent("unenforced", admitted))
        .await
        .expect_err("refused");
    assert_eq!(error.code, connectrpc::ErrorCode::FailedPrecondition);
    let policy = Arc::new(Stated::accepting(&[POLICY_PEER]));
    let held = ClientPresentation::new(&anchor, &identity).policed(policy.clone());
    let enforcing = HttpTransport::presenting_with(&anchor, &identity, policy);
    let status = call(&enforcing, sent("enforced", held.clone())).await;
    assert_eq!(status.expect("served"), 200);

    // A policy of the same answers is still not the presentation's.
    let alike = Arc::new(Stated::accepting(&[POLICY_PEER]));
    let different = HttpTransport::presenting_with(&anchor, &identity, alike);
    let error = call(&different, sent("different", held))
        .await
        .expect_err("refused");
    assert_eq!(error.code, connectrpc::ErrorCode::FailedPrecondition);

    for tag in ["refused", "unenforced", "different"] {
        assert_eq!(server.attempts(tag), [] as [Option<String>; 0]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policed_presentations_expected_ids_and_policy_each_refuse_alone() {
    let ip = routable_ip();
    let (server, anchor) = policy_server(ip).await;
    let identity = client_identity();
    let uri = anchored_uri(ip, &server);
    let other = "spiffe://prod/svc/other";

    for (tag, expected, accepted, served) in [
        ("both", POLICY_PEER, POLICY_PEER, true),
        ("not-expected", other, POLICY_PEER, false),
        ("not-accepted", POLICY_PEER, other, false),
    ] {
        let expecting = identity
            .clone()
            .expecting_peers(&[expected])
            .expect("SPIFFE IDs");
        let presentation = ClientPresentation::new(&anchor, &expecting)
            .policed(Arc::new(Stated::accepting(&[accepted])));
        let mut sent = request(&uri, tag, None);
        sent.extensions_mut().insert(presentation);
        let outcome = call(&HttpTransport::h2c(), sent).await;
        if served {
            assert_eq!(outcome.expect("served"), 200);
        } else {
            refused_with(
                &outcome.expect_err("refused"),
                PEER_IDENTITY_REFUSED,
                connectrpc::ErrorCode::Unavailable,
            );
            assert_eq!(server.attempts(tag), [] as [Option<String>; 0]);
        }
    }
}

const PINNED_PEER: &str = "spiffe://prod/svc/pinned";

/// A server whose leaf is [`PINNED_PEER`], and its anchor.
async fn pinned_server(ip: std::net::IpAddr) -> (Server, ServerAnchor) {
    let id = PINNED_PEER.try_into().expect("ia5");
    let (acceptor, pem) = anchored_leaf(vec![rcgen::SanType::URI(id)]);
    let server = Server::start_on(&ip.to_string(), Policy::Answer, Some(acceptor)).await;
    let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
    (server, anchor)
}

/// A request holding every identifying header, as client defaults or a send
/// closure put them there, pinned to `peer` by a pin carrying `carried`.
fn pinned_request(
    uri: &str,
    peer: &str,
    carried: Option<&'static str>,
    presented: Option<&ClientPresentation>,
) -> Request<ClientBody> {
    let ids = Arc::new(BTreeSet::from([peer.to_owned()]));
    let pin = match carried {
        Some(value) => PeerPin::carrying(ids, http::HeaderValue::from_static(value)),
        None => PeerPin::new(ids),
    }
    .expect("usable");
    forging_request(uri, pin, presented)
}

/// A request holding a forged value of every identifying header, pinned by
/// `pin`.
fn forging_request(
    uri: &str,
    pin: PeerPin,
    presented: Option<&ClientPresentation>,
) -> Request<ClientBody> {
    let mut sent = request(uri, "pinned", None);
    for name in [
        "authorization",
        "brefwiz-relayed-credential",
        "cookie",
        "x-csrf-token",
    ] {
        sent.headers_mut()
            .insert(name, http::HeaderValue::from_static("fake-from-request"));
    }
    sent.extensions_mut().insert(pin);
    if let Some(presented) = presented {
        sent.extensions_mut().insert(presented.clone());
    }
    sent
}

/// The identifying headers of the one request `server` saw.
fn identifying_seen(server: &Server) -> Vec<(&'static str, String)> {
    let seen = server.headers();
    assert_eq!(seen.len(), 1);
    identifying(&seen[0])
}

fn identifying(headers: &http::HeaderMap) -> Vec<(&'static str, String)> {
    [
        "authorization",
        "brefwiz-relayed-credential",
        "cookie",
        "x-csrf-token",
    ]
    .into_iter()
    .flat_map(|name| {
        headers
            .get_all(name)
            .iter()
            .map(move |value| (name, value.to_str().expect("text").to_owned()))
    })
    .collect()
}

/// A pin to `peer` relaying `relayed` beside `own`.
fn relaying_pin(peer: &str, own: &'static str, relayed: &'static str) -> PeerPin {
    let ids = Arc::new(BTreeSet::from([peer.to_owned()]));
    let value = http::HeaderValue::from_static;
    PeerPin::relaying(ids, value(own), value(relayed)).expect("usable")
}

/// What a server sees of a pin relaying `relayed` beside `own`.
fn relayed_as(own: &str, relayed: &str) -> [(&'static str, String); 2] {
    [
        ("authorization", own.to_owned()),
        ("brefwiz-relayed-credential", relayed.to_owned()),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relaying_pin_sends_both_credentials_to_its_peer_on_one_connection() {
    let ip = routable_ip();
    let (server, anchor) = pinned_server(ip).await;
    let identity = client_identity();
    let presented = ClientPresentation::new(&anchor, &identity);
    let transport = HttpTransport::presenting(&anchor, &identity);
    let session = anchored_uri(ip, &server);
    let public = format!(
        "https://{ip}:{}/public/test.v1.Echo/Call",
        server.addr.port()
    );
    for (uri, own, relayed) in [
        (&session, "Bearer fake-own-a", "fake-relayed-a"),
        (&session, "Bearer fake-own-b", "fake-relayed-b"),
        (&public, "Bearer fake-own-c", "fake-relayed-c"),
    ] {
        let pin = relaying_pin(PINNED_PEER, own, relayed);
        let sent = forging_request(uri, pin, Some(&presented));
        assert_eq!(call(&transport, sent).await.expect("served"), 200);
    }
    assert_eq!(server.connections(), 1);
    let seen: Vec<_> = server.headers().iter().map(identifying).collect();
    assert_eq!(
        seen,
        [
            relayed_as("Bearer fake-own-a", "fake-relayed-a").to_vec(),
            relayed_as("Bearer fake-own-b", "fake-relayed-b").to_vec(),
            Vec::new(),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_handshake_sends_nothing_of_a_relaying_pin() {
    let ip = routable_ip();
    let (server, anchor) = pinned_server(ip).await;
    let identity = client_identity();
    let presented = ClientPresentation::new(&anchor, &identity);
    let pin = relaying_pin("spiffe://prod/svc/other", "Bearer fake-own", "fake-relayed");
    let sent = forging_request(&anchored_uri(ip, &server), pin, Some(&presented));
    let error = call(&HttpTransport::presenting(&anchor, &identity), sent)
        .await
        .expect_err("refused");
    refused_with(
        &error,
        PEER_IDENTITY_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
    assert_eq!(server.headers(), [] as [http::HeaderMap; 0]);
}

/// Sends one pinned request from a presented identity to a new pinned server,
/// and answers the server and what the request came to.
async fn sent_pinned(
    uri: impl FnOnce(std::net::IpAddr, &Server) -> String,
    peer: &str,
    carried: Option<&'static str>,
) -> (Server, Result<u16, ConnectError>) {
    let ip = routable_ip();
    let (server, anchor) = pinned_server(ip).await;
    let identity = client_identity();
    let presented = ClientPresentation::new(&anchor, &identity);
    let sent = pinned_request(&uri(ip, &server), peer, carried, Some(&presented));
    let status = call(&HttpTransport::presenting(&anchor, &identity), sent).await;
    (server, status)
}

/// A client default and a header set by hand are alike to the transport: a
/// header of the request.
#[tokio::test(flavor = "multi_thread")]
async fn a_pin_carrying_nothing_sends_no_identifying_header_of_the_request() {
    let (server, status) = sent_pinned(anchored_uri, PINNED_PEER, None).await;
    assert_eq!(status.expect("served"), 200);
    assert_eq!(identifying_seen(&server), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_carrying_pin_sends_its_value_in_place_of_every_identifying_header() {
    let carried = Some("Bearer fake-carried");
    let (server, status) = sent_pinned(anchored_uri, PINNED_PEER, carried).await;
    assert_eq!(status.expect("served"), 200);
    assert_eq!(
        identifying_seen(&server),
        [("authorization", "Bearer fake-carried".to_owned())]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pinned_request_on_the_public_lane_sends_no_identifying_header() {
    let public = |ip: std::net::IpAddr, server: &Server| {
        format!(
            "https://{ip}:{}/public/test.v1.Echo/Call",
            server.addr.port()
        )
    };
    let carried = Some("Bearer fake-carried");
    let (server, status) = sent_pinned(public, PINNED_PEER, carried).await;
    assert_eq!(status.expect("served"), 200);
    assert_eq!(identifying_seen(&server), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_handshake_sends_nothing_of_a_carrying_pin() {
    let carried = Some("Bearer fake-carried");
    let (server, status) = sent_pinned(anchored_uri, "spiffe://prod/svc/other", carried).await;
    let error = status.expect_err("refused");
    refused_with(
        &error,
        PEER_IDENTITY_REFUSED,
        connectrpc::ErrorCode::Unavailable,
    );
    assert_eq!(server.headers(), [] as [http::HeaderMap; 0]);
}

/// The transport's own identity expects a peer the pin does not name, while
/// the presented one expects none.
#[tokio::test(flavor = "multi_thread")]
async fn an_anchored_transport_expecting_other_peers_than_the_pin_refuses_the_request() {
    let ip = routable_ip();
    let (server, anchor) = pinned_server(ip).await;
    let identity = client_identity();
    let expecting = identity
        .clone()
        .expecting_peers(&["spiffe://prod/svc/other"])
        .expect("usable");
    let presented = ClientPresentation::new(&anchor, &identity);
    let sent = pinned_request(
        &anchored_uri(ip, &server),
        PINNED_PEER,
        Some("Bearer fake-carried"),
        Some(&presented),
    );
    let error = call(&HttpTransport::presenting(&anchor, &expecting), sent)
        .await
        .expect_err("refused");
    refused_with(
        &error,
        PEER_SET_CONFLICT,
        connectrpc::ErrorCode::InvalidArgument,
    );
    assert_eq!(server.connections(), 0);
}

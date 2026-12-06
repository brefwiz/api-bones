// SPDX-License-Identifier: MIT
//! One HTTP/2 connection driven through `h2::client` directly.
//!
//! Streams are opened behind a serialized gate: one [`SendRequest`] behind an
//! async mutex, and a request holds the mutex from waiting for readiness
//! through `send_request`. At most one stream is pending-open inside h2; every
//! other request waits in this crate's code, never handed to h2, so moving it
//! to a fresh connection is not a replay.
//!
//! A supervisor task per connection sends keepalive PINGs and, by the
//! connection's [`Lifecycle`], either closes it after [`POOL_IDLE_TIMEOUT`]
//! without a request, or keeps it until the pool replaces it: a pinned
//! connection announces its retirement when the server sends a GOAWAY or the
//! connection reaches [`CONNECTION_AGE_CAP`], and the pool swaps in a
//! successor before the connection is closed.

use std::future::Future as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use connectrpc::client::ClientBody;
use h2::client::{Builder, Connection, ResponseFuture, SendRequest};
use h2::{Ping, PingPong, Reason, SendStream};
use http::header::{CONNECTION, HeaderMap, HeaderName, TRANSFER_ENCODING, UPGRADE};
use http::request::Parts;
use http::{Request, Response, Uri};
use http_body::Body as _;
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, Notify, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::body::{self, ResponseBody};
use crate::classify::{Origin, TransportError};
use crate::connector::{Dial, Io};
use crate::socket::Socket;
use crate::{
    CONNECTION_AGE_CAP, KEEPALIVE_INTERVAL, KEEPALIVE_TIMEOUT, POOL_IDLE_TIMEOUT, WireStage,
    driver, peer,
};

/// Connection-level flow-control window, the size hyper's client uses.
const CONNECTION_WINDOW: u32 = 5 * 1024 * 1024;
/// Per-stream flow-control window, the size hyper's client uses.
const STREAM_WINDOW: u32 = 2 * 1024 * 1024;
/// Bytes h2 buffers per stream before the body pump waits, the size hyper's
/// client uses.
const SEND_BUFFER: usize = 400 * 1024;
/// Streams h2 allows before the server's SETTINGS arrive, as hyper's client.
const INITIAL_SEND_STREAMS: usize = 100;

const KEEP_ALIVE: HeaderName = HeaderName::from_static("keep-alive");
const PROXY_CONNECTION: HeaderName = HeaderName::from_static("proxy-connection");

/// How a connection ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lifecycle {
    /// Closed after [`POOL_IDLE_TIMEOUT`] without a request; the next request
    /// opens its replacement.
    IdleClose,
    /// Never closed for want of use. Replaced, before it is closed, when the
    /// server announces its end or it reaches [`CONNECTION_AGE_CAP`].
    Pinned,
}

/// Why a pinned connection is to be replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Retire {
    /// The server sent a GOAWAY: it takes no new stream.
    Drain,
    /// The connection reached [`CONNECTION_AGE_CAP`].
    AgeCap,
}

impl Retire {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Drain => "drain",
            Self::AgeCap => "age_cap",
        }
    }
}

/// Where a connection stands in being replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Open,
    /// The connection is to be replaced; the pool has not finished doing so.
    Retiring(Retire),
    /// The pool finished replacing it: a successor serves, or the attempt
    /// failed and the next request dials.
    Replaced,
    /// The connection ended without being retired.
    Gone,
}

/// An open connection to one peer.
pub(crate) struct Conn {
    peer: String,
    opened: Instant,
    lifecycle: Lifecycle,
    send: AsyncMutex<Option<SendRequest<Bytes>>>,
    /// A second handle on a pinned connection, polled whenever h2 drives the
    /// connection, so a GOAWAY is seen when it arrives and not when the next
    /// request meets it. Dropped with `send`, so it never keeps a closed
    /// connection alive.
    probe: Mutex<Option<SendRequest<Bytes>>>,
    closed: AtomicBool,
    phase: watch::Sender<Phase>,
    activity: Mutex<Activity>,
    /// Wakes the idle watcher when the connection is flagged closed or its
    /// last request ends.
    changed: Notify,
    /// What the connection's socket has done; empty for a stream no dial of
    /// this crate's connector opened.
    socket: OnceLock<Socket>,
}

struct Activity {
    in_flight: usize,
    idle_since: Option<Instant>,
}

/// Holds a connection's in-flight count up while a request or its response
/// body lives.
pub(crate) struct InFlight(Arc<Conn>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Conn {
    fn new(send: SendRequest<Bytes>, peer: String, lifecycle: Lifecycle) -> Arc<Self> {
        let probe = (lifecycle == Lifecycle::Pinned).then(|| send.clone());
        Arc::new(Self {
            peer,
            opened: Instant::now(),
            lifecycle,
            send: AsyncMutex::new(Some(send)),
            probe: Mutex::new(probe),
            closed: AtomicBool::new(false),
            phase: watch::channel(Phase::Open).0,
            activity: Mutex::new(Activity {
                in_flight: 0,
                idle_since: Some(Instant::now()),
            }),
            changed: Notify::new(),
            socket: OnceLock::new(),
        })
    }

    /// Connects to the peer `uri` names on `runtime`, so the connection
    /// outlives the runtime of the caller that opened it.
    pub(crate) async fn dial(
        dial: &Arc<dyn Dial>,
        uri: &Uri,
        runtime: &Handle,
        lifecycle: Lifecycle,
        socket: Socket,
    ) -> Result<Arc<Self>, TransportError> {
        let (dial, uri) = (Arc::clone(dial), uri.clone());
        let (hand_over, received) = oneshot::channel();
        drop(runtime.spawn(async move {
            let dialed = start(dial.as_ref(), &uri, lifecycle, socket).await;
            // The caller was cancelled while the dial ran: nobody will use
            // the connection, so it closes at once rather than idling out.
            if let Err(Ok(orphan)) = hand_over.send(dialed) {
                orphan.close();
            }
        }));
        received
            .await
            .map_err(|_dropped| TransportError::connect("the dial task ended without a result"))?
    }

    /// Whether the connection was already open at `instant`.
    pub(crate) fn open_since_before(&self, instant: Instant) -> bool {
        self.opened < instant
    }

    /// How long the connection has been open.
    pub(crate) fn age(&self) -> Duration {
        self.opened.elapsed()
    }

    /// Whether the pool must not hand this connection to a new request.
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// The peer, as the connection's events name it.
    pub(crate) fn peer(&self) -> &str {
        &self.peer
    }

    /// Whether the pool may hand this connection to a new request: it is not
    /// closed and its server has not announced its end. A connection that
    /// reached its age cap stays routable until its successor is ready.
    pub(crate) fn routable(&self) -> bool {
        !self.is_closed() && *self.phase.borrow() != Phase::Retiring(Retire::Drain)
    }

    /// Whether the server ended this connection and the pool has not finished
    /// replacing it, so a request should wait for the successor, not dial.
    pub(crate) fn awaits_successor(&self) -> bool {
        *self.phase.borrow() == Phase::Retiring(Retire::Drain)
    }

    /// Waits for the pool to finish replacing the connection, at most `bound`.
    pub(crate) async fn successor(&self, bound: Duration) {
        let mut phase = self.phase.subscribe();
        drop(tokio::time::timeout(bound, phase.wait_for(|phase| *phase == Phase::Replaced)).await);
    }

    /// Waits until the connection is to be replaced, and says why. `None` when
    /// it ended without being retired.
    pub(crate) async fn retiring(&self) -> Option<Retire> {
        let mut phase = self.phase.subscribe();
        let reached = phase
            .wait_for(|phase| *phase != Phase::Open)
            .await
            .ok()
            .map(|phase| *phase);
        match reached {
            Some(Phase::Retiring(reason)) => Some(reason),
            _ => None,
        }
    }

    /// Records that the pool finished replacing the connection.
    pub(crate) fn replaced(&self) {
        self.phase.send_if_modified(|phase| {
            let retiring = matches!(phase, Phase::Retiring(_));
            if retiring {
                *phase = Phase::Replaced;
            }
            retiring
        });
    }

    /// Marks the connection to be replaced, once. A server's announcement
    /// outranks the age cap: it makes a connection that was still serving one
    /// that takes no new request.
    fn retire(&self, reason: Retire) {
        let marked = self.phase.send_if_modified(|phase| {
            let marks = match *phase {
                Phase::Open => true,
                Phase::Retiring(Retire::AgeCap) => reason == Retire::Drain,
                Phase::Retiring(Retire::Drain) | Phase::Replaced | Phase::Gone => false,
            };
            if marks {
                *phase = Phase::Retiring(reason);
            }
            marks
        });
        if marked {
            tracing::debug!(
                target: "api_bones_transport",
                event = "connection_retiring",
                peer = %self.peer,
                reason = reason.as_str(),
            );
        }
    }

    /// Records that the connection ended; a retirement under way carries on.
    fn gone(&self) {
        self.phase.send_if_modified(|phase| {
            let open = *phase == Phase::Open;
            if open {
                *phase = Phase::Gone;
            }
            open
        });
    }

    /// Polls the probe handle, which fails once the server sent a GOAWAY.
    fn watch_for_goaway(&self, cx: &mut Context<'_>) {
        let mut probe = self.probe.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(handle) = probe.as_mut() else {
            return;
        };
        let goaway = match handle.poll_ready(cx) {
            Poll::Ready(Err(error)) => remote_goaway(&error),
            _ => None,
        };
        if let Some(reason) = goaway {
            *probe = None;
            drop(probe);
            self.goaway(reason);
        }
    }

    /// Acts on a GOAWAY from the server. `NO_ERROR` is a drain: the connection
    /// is replaced before it ends. Any other code is the server refusing the
    /// connection, not rotating it, so no successor is dialed ahead of a
    /// request: the connection closes and the next request dials for itself
    /// under the connect bound.
    fn goaway(&self, reason: Reason) {
        if reason == Reason::NO_ERROR {
            self.retire(Retire::Drain);
        } else if !self.closed.swap(true, Ordering::SeqCst) {
            self.changed.notify_one();
            self.gone();
            tracing::warn!(
                target: "api_bones_transport",
                event = "connection_refused_by_goaway",
                peer = %self.peer,
                reason = %reason,
                replacement = "suppressed",
            );
        }
    }

    /// Flags the connection so that no new request is routed to it. Requests
    /// in flight finish; the connection closes once they have.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.changed.notify_one();
    }

    /// The record of what the connection's socket has done.
    pub(crate) fn socket(&self) -> Socket {
        self.socket.get().cloned().unwrap_or_default()
    }

    /// Sends `parts` and `body` on a new stream of this connection. `written`
    /// turns true once the request has ended.
    pub(crate) async fn send(
        self: &Arc<Self>,
        mut parts: Parts,
        body: ClientBody,
        written: &Arc<AtomicBool>,
    ) -> Result<Response<ResponseBody>, TransportError> {
        strip_connection_headers(&mut parts.headers);
        let end_of_stream = body.is_end_stream();
        let socket = self.socket();
        let (reply, stream, flight) = self
            .open(Request::from_parts(parts, ()), end_of_stream)
            .await
            .map_err(|failure| {
                let h2 = std::error::Error::source(&failure)
                    .and_then(|source| source.downcast_ref::<h2::Error>());
                let facts = socket.stream_failure(WireStage::BeforeRequestWrite, h2);
                failure.with_wire(facts)
            })?;
        written.store(end_of_stream, Ordering::SeqCst);
        if !end_of_stream {
            let written = Arc::clone(written);
            drop(driver::handle().spawn(async move {
                if body::pump(body, stream).await {
                    written.store(true, Ordering::SeqCst);
                }
            }));
        }
        let response = reply.await.map_err(|error| {
            let stage = if written.load(Ordering::SeqCst) {
                WireStage::AfterRequestWrite
            } else {
                WireStage::BeforeRequestWrite
            };
            let facts = socket.stream_failure(stage, Some(&error));
            TransportError::request(Origin::OwnStream, error).with_wire(facts)
        })?;
        Ok(response.map(|received| ResponseBody::new(received, flight, socket)))
    }

    /// Waits for the right to open a stream and opens it. An error is the
    /// gate's: no stream was opened.
    async fn open(
        self: &Arc<Self>,
        request: Request<()>,
        end_of_stream: bool,
    ) -> Result<(ResponseFuture, SendStream<Bytes>, InFlight), TransportError> {
        let mut gate = self.send.lock().await;
        let Some(sender) = gate.as_mut() else {
            return Err(TransportError::closed());
        };
        let flight = self.begin();
        // Any readiness error (the connection failed, or its stream ids ran
        // out) leaves this connection unusable, and no stream exists yet.
        if let Err(error) = std::future::poll_fn(|cx| sender.poll_ready(cx)).await {
            if self.lifecycle == Lifecycle::Pinned {
                if let Some(reason) = remote_goaway(&error) {
                    self.goaway(reason);
                }
            }
            self.close();
            return Err(TransportError::request(Origin::Ready, error));
        }
        match sender.send_request(request, end_of_stream) {
            Ok((reply, stream)) => {
                // A stream the peer's stream limit left pending-open has one
                // waker slot, shared by the readiness wait and the body
                // pump's capacity wait; whichever parks last evicts the
                // other, which then never wakes. Waiting here, under the
                // gate and before the pump exists, leaves the slot to the
                // pump. The stream exists and may reach the peer, so this
                // result never classifies the request: its outcome comes
                // only from its own reply. A failure only flags the
                // connection closed for new requests.
                if std::future::poll_fn(|cx| sender.poll_ready(cx))
                    .await
                    .is_err()
                {
                    self.close();
                }
                Ok((reply, stream, flight))
            }
            Err(error) => {
                let error = TransportError::request(Origin::Gate, error);
                if error.never_ran().is_some() {
                    self.close();
                }
                Err(error)
            }
        }
    }

    fn activity(&self) -> MutexGuard<'_, Activity> {
        // The guarded counters are updated in single statements, so a panic
        // while holding the lock cannot leave them inconsistent.
        self.activity.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(self: &Arc<Self>) -> InFlight {
        let mut activity = self.activity();
        activity.in_flight += 1;
        activity.idle_since = None;
        InFlight(Arc::clone(self))
    }

    fn end(&self) {
        let mut activity = self.activity();
        activity.in_flight -= 1;
        if activity.in_flight == 0 {
            activity.idle_since = Some(Instant::now());
            drop(activity);
            self.changed.notify_one();
        }
    }

    /// How long until the connection is due to close for want of use; `None`
    /// for a connection that is never closed for it.
    fn idle_remaining(&self) -> Option<Duration> {
        if self.lifecycle == Lifecycle::Pinned {
            return None;
        }
        Some(
            self.activity()
                .idle_since
                .map_or(POOL_IDLE_TIMEOUT, |since| {
                    POOL_IDLE_TIMEOUT.saturating_sub(since.elapsed())
                }),
        )
    }

    /// Whether no request uses the connection and it was flagged closed, or
    /// (unless pinned) has been unused for [`POOL_IDLE_TIMEOUT`].
    fn due(&self) -> bool {
        let activity = self.activity();
        activity.in_flight == 0
            && (self.is_closed()
                || (self.lifecycle == Lifecycle::IdleClose
                    && activity
                        .idle_since
                        .is_some_and(|since| since.elapsed() >= POOL_IDLE_TIMEOUT)))
    }

    /// Closes the connection when it is [due](Self::due). Checked without the
    /// gate first, so the watcher never queues on it ahead of requests; then
    /// again under the gate, so no request is between its readiness wait and
    /// its stream.
    async fn close_if_idle(&self) -> bool {
        if !self.due() {
            return false;
        }
        let mut gate = self.send.lock().await;
        if !self.due() {
            return false;
        }
        self.closed.store(true, Ordering::SeqCst);
        // Dropping the last handle lets h2 send GOAWAY and end.
        *self.probe.lock().unwrap_or_else(PoisonError::into_inner) = None;
        *gate = None;
        true
    }
}

/// The code of a GOAWAY the server sent, when `error` is one.
fn remote_goaway(error: &h2::Error) -> Option<Reason> {
    (error.is_go_away() && error.is_remote()).then(|| error.reason().unwrap_or(Reason::NO_ERROR))
}

fn builder() -> Builder {
    let mut builder = Builder::new();
    builder
        .initial_window_size(STREAM_WINDOW)
        .initial_connection_window_size(CONNECTION_WINDOW)
        .initial_max_send_streams(INITIAL_SEND_STREAMS)
        .max_send_buffer_size(SEND_BUFFER)
        .enable_push(false);
    builder
}

/// Hop-by-hop headers h2 forbids on a request.
fn strip_connection_headers(headers: &mut HeaderMap) {
    for name in [
        CONNECTION,
        KEEP_ALIVE,
        PROXY_CONNECTION,
        TRANSFER_ENCODING,
        UPGRADE,
    ] {
        headers.remove(name);
    }
}

/// Runs on the runtime that drives connections.
async fn start(
    dial: &dyn Dial,
    uri: &Uri,
    lifecycle: Lifecycle,
    socket: Socket,
) -> Result<Arc<Conn>, TransportError> {
    let failed = |failure: TransportError| {
        let cause = std::error::Error::source(&failure);
        match cause.and_then(|cause| socket.dial_failure(cause)) {
            Some(facts) => failure.with_wire(facts),
            None => failure,
        }
    };
    let io = dial
        .connect(uri, &socket)
        .await
        .map_err(|error| failed(TransportError::connect(error)))?;
    let (conn, _supervisor) = adopt(io, peer::name(uri), lifecycle)
        .await
        .map_err(failed)?;
    // Set once, on a connection no caller has seen yet.
    let _ = conn.socket.set(socket);
    Ok(conn)
}

/// Drives `connection`, and after each poll looks for a GOAWAY the server
/// sent meanwhile, including one that ended the connection.
async fn drive(connection: Connection<Io, Bytes>, conn: Arc<Conn>) -> Result<(), h2::Error> {
    let mut connection = std::pin::pin!(connection);
    std::future::poll_fn(|cx| {
        let polled = connection.as_mut().poll(cx);
        conn.watch_for_goaway(cx);
        polled
    })
    .await
}

/// Performs the h2 handshake over `io` and starts the tasks that drive and
/// supervise the connection on the current runtime. The returned handle ends
/// when the connection has closed.
async fn adopt(
    io: Io,
    peer: String,
    lifecycle: Lifecycle,
) -> Result<(Arc<Conn>, JoinHandle<()>), TransportError> {
    let (send, mut connection) = builder()
        .handshake::<Io, Bytes>(io)
        .await
        .map_err(TransportError::connect)?;
    let pings = connection
        .ping_pong()
        .ok_or_else(|| TransportError::connect("h2 withheld the keepalive handle"))?;
    let conn = Conn::new(send, peer, lifecycle);
    let driven = tokio::spawn(drive(connection, Arc::clone(&conn)));
    let supervisor = tokio::spawn(supervise(Arc::clone(&conn), pings, driven));
    tracing::info!(
        target: "api_bones_transport",
        event = "connection_opened",
        peer = %conn.peer,
    );
    Ok((conn, supervisor))
}

enum Ended {
    Connection(Result<Result<(), h2::Error>, tokio::task::JoinError>),
    Keepalive(Keepalive),
    Closed,
}

enum Keepalive {
    Unanswered,
    Failed(h2::Error),
}

/// Keeps `conn` alive and ends it: PINGs the peer every
/// [`KEEPALIVE_INTERVAL`] and closes the connection when one goes unanswered
/// for [`KEEPALIVE_TIMEOUT`], closes it after [`POOL_IDLE_TIMEOUT`] without a
/// request (unless pinned), retires a pinned connection at
/// [`CONNECTION_AGE_CAP`], and returns once the connection task has ended.
async fn supervise(
    conn: Arc<Conn>,
    mut pings: PingPong,
    mut driven: JoinHandle<Result<(), h2::Error>>,
) {
    let ended = {
        let keepalive = keepalive(&mut pings);
        let lifecycle = lifecycle(&conn);
        tokio::pin!(keepalive, lifecycle);
        tokio::select! {
            result = &mut driven => Ended::Connection(result),
            failure = &mut keepalive => Ended::Keepalive(failure),
            () = &mut lifecycle => Ended::Closed,
        }
    };
    conn.close();
    conn.gone();
    let finished = matches!(ended, Ended::Connection(_));
    match ended {
        Ended::Connection(Ok(Ok(()))) | Ended::Closed => {}
        Ended::Connection(Ok(Err(error))) => {
            tracing::debug!(target: "api_bones_transport", peer = %conn.peer, error = %error, "connection_error");
        }
        Ended::Connection(Err(error)) => {
            tracing::debug!(target: "api_bones_transport", peer = %conn.peer, error = %error, "connection_task_failed");
        }
        Ended::Keepalive(failure) => {
            let error = match &failure {
                Keepalive::Unanswered => None,
                Keepalive::Failed(error) => Some(error),
            };
            tracing::warn!(
                target: "api_bones_transport",
                event = "keepalive_failed",
                peer = %conn.peer,
                unanswered = error.is_none(),
                error = ?error,
            );
            // Dropping the connection resets every stream with an I/O error:
            // none of them classifies as never-ran.
            driven.abort();
        }
    }
    if !finished {
        // Closed by the lifecycle: the last handle is gone and h2 is saying
        // GOAWAY. After a keepalive failure the task was aborted and ends at
        // once.
        drop(driven.await);
    }
    tracing::info!(
        target: "api_bones_transport",
        event = "connection_closed",
        peer = %conn.peer,
        open_ms = u64::try_from(conn.opened.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
}

async fn keepalive(pings: &mut PingPong) -> Keepalive {
    loop {
        tokio::time::sleep(KEEPALIVE_INTERVAL).await;
        match tokio::time::timeout(KEEPALIVE_TIMEOUT, pings.ping(Ping::opaque())).await {
            Ok(Ok(_pong)) => {}
            Ok(Err(error)) => return Keepalive::Failed(error),
            Err(_elapsed) => return Keepalive::Unanswered,
        }
    }
}

/// Retires a pinned connection at its age cap, and returns once the
/// connection has been closed: for want of use unless pinned, or because the
/// pool flagged it after replacing it.
async fn lifecycle(conn: &Conn) {
    let age = tokio::time::sleep(CONNECTION_AGE_CAP);
    tokio::pin!(age);
    let mut capped = conn.lifecycle != Lifecycle::Pinned;
    loop {
        tokio::select! {
            () = unused_for(conn) => {}
            () = conn.changed.notified() => {}
            () = &mut age, if !capped => {
                capped = true;
                conn.retire(Retire::AgeCap);
            }
        }
        if conn.close_if_idle().await {
            return;
        }
    }
}

/// Returns once the connection has been unused for [`POOL_IDLE_TIMEOUT`];
/// never for a connection that is not closed for it.
async fn unused_for(conn: &Conn) {
    match conn.idle_remaining() {
        Some(remaining) => tokio::time::sleep(remaining).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::NeverRan;
    use crate::connector::erase;
    use connectrpc::client::full_body;
    use http_body_util::BodyExt as _;
    use tokio::io::{DuplexStream, duplex};

    async fn answer(io: DuplexStream) {
        let mut server = h2::server::handshake(io).await.expect("server handshake");
        while let Some(Ok((_request, mut respond))) = server.accept().await {
            drop(respond.send_response(Response::new(()), true));
        }
    }

    fn call() -> (Parts, ClientBody) {
        Request::post("http://test/svc/Method")
            .body(full_body(Bytes::new()))
            .expect("request")
            .into_parts()
    }

    async fn use_once(conn: &Arc<Conn>) {
        let (parts, body) = call();
        let response = conn.send(parts, body, &Arc::default()).await.expect("sent");
        response.into_body().collect().await.expect("response body");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_closes_after_the_idle_timeout_since_its_last_request() {
        let (client_io, server_io) = duplex(1 << 20);
        tokio::spawn(answer(server_io));
        let (conn, supervisor) = adopt(erase(client_io), "test".to_owned(), Lifecycle::IdleClose)
            .await
            .expect("adopt");
        let started = Instant::now();

        tokio::time::sleep(POOL_IDLE_TIMEOUT * 2 / 3).await;
        assert!(!conn.is_closed());
        use_once(&conn).await;
        tokio::time::sleep(POOL_IDLE_TIMEOUT * 2 / 3).await;
        assert!(!conn.is_closed(), "the request restarted the idle clock");

        supervisor.await.expect("supervisor");
        assert!(conn.is_closed());
        assert!(started.elapsed() >= POOL_IDLE_TIMEOUT * 2 / 3 + POOL_IDLE_TIMEOUT);

        let (parts, body) = call();
        let refused = conn
            .send(parts, body, &Arc::default())
            .await
            .map(|_| ())
            .expect_err("closed");
        assert_eq!(refused.never_ran(), Some(NeverRan::Unsent));
    }

    #[tokio::test]
    async fn a_response_body_dropped_before_its_end_fills_its_recorder() {
        let (client_io, server_io) = duplex(1 << 20);
        tokio::spawn(async move {
            let mut server = h2::server::handshake(server_io)
                .await
                .expect("server handshake");
            let mut open = Vec::new();
            while let Some(Ok((_request, mut respond))) = server.accept().await {
                open.push(respond.send_response(Response::new(()), false));
            }
        });
        let (conn, _supervisor) = adopt(erase(client_io), "test".to_owned(), Lifecycle::IdleClose)
            .await
            .expect("adopt");
        let recorder = crate::WireRecorder::default();
        let (parts, body) = call();
        let mut response = conn.send(parts, body, &Arc::default()).await.expect("sent");
        response.body_mut().record_in(recorder.clone());
        assert_eq!(recorder.take(), None);

        drop(response);
        let facts = recorder.take().expect("facts");
        assert_eq!(facts.stage, WireStage::AfterResponseHead);
        assert_eq!(facts.error_code, crate::WireErrorCode::Canceled);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_keepalive_ping_closes_the_connection_and_fails_its_streams() {
        let (client_io, _silent_peer) = duplex(1 << 20);
        let (conn, supervisor) = adopt(erase(client_io), "test".to_owned(), Lifecycle::IdleClose)
            .await
            .expect("adopt");
        let started = Instant::now();
        let in_flight = {
            let conn = Arc::clone(&conn);
            tokio::spawn(async move {
                let (parts, body) = call();
                conn.send(parts, body, &Arc::default()).await.map(|_| ())
            })
        };

        supervisor.await.expect("supervisor");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= KEEPALIVE_INTERVAL + KEEPALIVE_TIMEOUT,
            "{elapsed:?}"
        );
        assert!(
            elapsed < POOL_IDLE_TIMEOUT,
            "closed by the keepalive, not by idling"
        );
        assert!(conn.is_closed());

        let failed = in_flight.await.expect("task").expect_err("stream reset");
        assert_eq!(
            failed.never_ran(),
            None,
            "a keepalive timeout may have run it"
        );
    }
}

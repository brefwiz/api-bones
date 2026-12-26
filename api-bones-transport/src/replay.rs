// SPDX-License-Identifier: MIT
//! Sending a request, and sending it once more when it provably never ran or
//! was refused for want of the session's CSRF token. A request has one replay,
//! whichever of the two takes it.
//!
//! The replay holds when the failure classifies under [`never_ran`] (see
//! [`crate::classify`]: the verdict is taken where the failure arose; a TCP
//! connect refused or timed out is such a case, a TLS or peer-identity failure
//! is not), the
//! request body is a buffer (its size hint is exact, as connectrpc's unary
//! and server-streaming bodies are), and time is left before the caller's
//! deadline. The replay goes to a fresh connection, with the timeout header
//! rewritten to the time remaining. Its failure goes back to the caller
//! whatever it is: a request is replayed at most once.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use connectrpc::ConnectError;
use connectrpc::client::{ClientBody, full_body};
use http::request::Parts;
use http::{Request, Response};
use http_body::Body as _;
use http_body_util::BodyExt as _;

use crate::body::ResponseBody;
use crate::classify::{NeverRan, TransportError, failed_to_connect, never_ran};
use crate::conn::Conn;
use crate::cookies::Visit;
use crate::deadline::{self, Budget};
use crate::peer;
use crate::pool::Pool;
use crate::socket::Probe;
use crate::wire::Carried;

/// A failed attempt, and the connection it ran on when it got that far.
struct Failure {
    error: TransportError,
    conn: Option<Arc<Conn>>,
}

async fn attempt(
    pool: &Pool,
    parts: Parts,
    body: ClientBody,
    probe: &Probe,
) -> Result<Response<ResponseBody>, Failure> {
    let started = tokio::time::Instant::now();
    let conn = pool
        .acquire(&parts.uri, probe)
        .await
        .map_err(|error| Failure { error, conn: None })?;
    let reused = conn.open_since_before(started);
    let written = Arc::new(AtomicBool::new(false));
    probe.sending(conn.socket(), &written, reused);
    match conn.send(parts, body, &written).await {
        Ok(mut response) => {
            if reused {
                response.body_mut().reused();
            }
            Ok(response)
        }
        Err(error) => Err(Failure {
            error: if reused { error.reused() } else { error },
            conn: Some(Arc::clone(&conn)),
        }),
    }
}

/// Sends `request` through the pool, as the session of `visit` when it has
/// one, replaying it once when the transport can prove the peer never ran it,
/// or when the session's backend refused it and handed over a new CSRF token.
pub(crate) async fn send(
    pool: Arc<Pool>,
    request: Request<ClientBody>,
    mut visit: Option<Visit>,
    probe: Probe,
) -> Result<Response<ResponseBody>, ConnectError> {
    let deadline = Budget::of(request.headers(), Instant::now());
    let (parts, body) = request.into_parts();
    let peer = Peer::of(&parts);

    if body.size_hint().exact().is_none() {
        // A streaming body is consumed as it is sent and cannot be sent
        // again, so its request is never replayed.
        let response = attempt(&pool, stated(parts, &mut visit), body, &probe)
            .await
            .map_err(|failure| {
                failed(&peer, &failure.error, 1, Replay::StreamingBody);
                into_connect_error(failure.error)
            })?;
        keep(visit.as_ref(), &response);
        return Ok(response);
    }

    let bytes = body.collect().await?.to_bytes();
    let first = stated(parts.clone(), &mut visit);
    let parts = match attempt(&pool, first, full_body(bytes.clone()), &probe).await {
        Ok(response) => {
            if !keep(visit.as_ref(), &response) {
                return Ok(response);
            }
            let Some(parts) = replay_parts(parts, deadline) else {
                return Ok(response);
            };
            tracing::info!(
                target: "api_bones_transport",
                event = "retry",
                peer = %peer.0,
                never_ran = "none",
                csrf_refused = true,
            );
            parts
        }
        Err(failure) => {
            let Some(reason) = failure.error.never_ran() else {
                failed(&peer, &failure.error, 1, Replay::MayHaveRun);
                return Err(into_connect_error(failure.error));
            };
            let Some(parts) = replay_parts(parts, deadline) else {
                failed(&peer, &failure.error, 1, Replay::NoTimeLeft(reason));
                return Err(into_connect_error(failure.error));
            };
            failed(&peer, &failure.error, 1, Replay::Replaying(reason));
            if let Some(conn) = &failure.conn {
                // The replay must not meet the connection that just failed it.
                conn.close();
            }
            tracing::info!(
                target: "api_bones_transport",
                event = "retry",
                peer = %peer.0,
                never_ran = reason.as_str(),
            );
            parts
        }
    };
    let response = attempt(&pool, stated(parts, &mut visit), full_body(bytes), &probe)
        .await
        .map_err(|failure| {
            failed(&peer, &failure.error, 2, Replay::AttemptsSpent);
            into_connect_error(failure.error)
        })?;
    keep(visit.as_ref(), &response);
    Ok(response)
}

/// The head of one send, stating what the session of `visit` sends.
fn stated(mut parts: Parts, visit: &mut Option<Visit>) -> Parts {
    if let Some(visit) = visit {
        visit.state(&mut parts.headers);
    }
    parts
}

/// Keeps what `response` sets in the session of `visit`, and answers whether
/// it asks for the request to be replayed with the session's new CSRF token.
fn keep(visit: Option<&Visit>, response: &Response<ResponseBody>) -> bool {
    visit.is_some_and(|visit| visit.keep(response.status(), response.headers()))
}

/// The request head for the replay, with its timeout header stating the
/// time remaining, or `None` when none remains.
fn replay_parts(mut parts: Parts, deadline: Option<Budget>) -> Option<Parts> {
    let Some(deadline) = deadline else {
        return Some(parts);
    };
    let remaining = deadline.remaining(Instant::now())?;
    deadline::rewrite(&mut parts.headers, remaining).then_some(parts)
}

/// The same wrapping as connectrpc's own `HttpClient`, so the transport error
/// stays in the `source()` chain for [`failed_to_connect`] and [`never_ran`].
pub(crate) fn into_connect_error(error: TransportError) -> ConnectError {
    if let Some(refusal) = error.refusal() {
        let Some(facts) = error.wire().cloned() else {
            return refusal;
        };
        return Carried::attach(refusal, facts);
    }
    ConnectError::unavailable_from_transport("HTTP request failed", error)
}

/// The peer a request goes to, as its events name it.
struct Peer(String);

impl Peer {
    fn of(parts: &Parts) -> Self {
        Self(peer::name(&parts.uri))
    }
}

/// What the transport does with a failed request.
#[derive(Clone, Copy)]
enum Replay {
    /// Replayed once: the request never ran.
    Replaying(NeverRan),
    /// Not replayed: the request never ran, but no time was left.
    NoTimeLeft(NeverRan),
    /// Not replayed: nothing proves the request did not run.
    MayHaveRun,
    /// Not replayed: the request body is a stream.
    StreamingBody,
    /// Not replayed: this was the replay.
    AttemptsSpent,
}

impl Replay {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Replaying(_) => "replaying",
            Self::NoTimeLeft(_) => "no_time_left",
            Self::MayHaveRun => "may_have_run",
            Self::StreamingBody => "streaming_body",
            Self::AttemptsSpent => "attempts_spent",
        }
    }
}

fn failed(peer: &Peer, error: &TransportError, attempt: u8, replay: Replay) {
    let classified = match replay {
        Replay::Replaying(reason) | Replay::NoTimeLeft(reason) => Some(reason),
        Replay::MayHaveRun | Replay::StreamingBody | Replay::AttemptsSpent => never_ran(error),
    };
    tracing::warn!(
        target: "api_bones_transport",
        event = "request_failed",
        peer = %peer.0,
        attempt,
        never_ran = classified.map_or("none", NeverRan::as_str),
        failed_to_connect = failed_to_connect(error),
        replay = replay.as_str(),
        error = ?error,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conn::Lifecycle;
    use crate::connector::{BoxFuture, Connector, Dial, Io};
    use crate::socket::Socket;
    use crate::{CookieJar, HttpTransport};
    use bytes::Bytes;
    use connectrpc::ErrorCode;
    use connectrpc::client::ClientTransport as _;
    use http_body::{Frame, SizeHint};
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use std::time::Duration;

    fn parts(timeout_ms: Option<&'static str>) -> Parts {
        let mut builder = Request::builder().uri("http://peer:80/svc/Method");
        if let Some(value) = timeout_ms {
            builder = builder.header("connect-timeout-ms", value);
        }
        builder.body(()).expect("request").into_parts().0
    }

    #[test]
    fn a_request_without_a_deadline_replays_unchanged() {
        let replay = replay_parts(parts(None), None).expect("replayable");
        assert!(replay.headers.is_empty());
    }

    #[test]
    fn a_replay_states_less_time_than_the_first_send() {
        let head = parts(Some("60000"));
        let deadline = Budget::of(&head.headers, Instant::now());
        std::thread::sleep(Duration::from_millis(5));
        let replay = replay_parts(head, deadline).expect("time is left");
        let stated: u64 = replay.headers["connect-timeout-ms"]
            .to_str()
            .expect("ascii")
            .parse()
            .expect("number");
        assert!(stated < 60_000);
    }

    #[test]
    fn no_replay_once_the_deadline_passed() {
        let head = parts(Some("1"));
        let deadline = Budget::of(&head.headers, Instant::now());
        std::thread::sleep(Duration::from_millis(5));
        assert!(replay_parts(head, deadline).is_none());
    }

    #[test]
    fn an_io_failure_is_not_a_reason_to_replay() {
        let io = std::io::Error::other("connection reset");
        let wrapped = ConnectError::unavailable_from_transport("HTTP request failed", io);
        assert!(never_ran(&wrapped).is_none());
    }

    #[test]
    fn a_full_body_has_an_exact_size_and_a_stream_does_not() {
        assert!(
            full_body(Bytes::from_static(b"x"))
                .size_hint()
                .exact()
                .is_some()
        );
        let stream = http_body_util::StreamBody::new(futures_util::stream::iter(Vec::<
            Result<http_body::Frame<Bytes>, ConnectError>,
        >::new()));
        assert!(stream.size_hint().exact().is_none());
    }

    /// How a [`Detour`] fails a dial.
    #[derive(Clone, Copy)]
    enum Unmade {
        /// The real connector, sent to a port nobody listens at.
        Refused,
        /// The failure the connector states when its TCP bound elapses, which
        /// no loopback peer can be made to cause.
        TimedOut,
    }

    /// The real connector, failing its first `failures` dials.
    struct Detour {
        connector: Connector,
        how: Unmade,
        dead: http::Uri,
        failures: usize,
        /// How long a failing dial takes.
        held: Duration,
        dials: Arc<AtomicUsize>,
    }

    impl Dial for Detour {
        fn connect<'a>(
            &'a self,
            uri: &'a http::Uri,
            socket: &'a Socket,
        ) -> BoxFuture<'a, Result<Io, ConnectError>> {
            Box::pin(async move {
                if self.dials.fetch_add(1, Ordering::SeqCst) >= self.failures {
                    return Dial::connect(&self.connector, uri, socket).await;
                }
                tokio::time::sleep(self.held).await;
                match self.how {
                    Unmade::Refused => Dial::connect(&self.connector, &self.dead, socket).await,
                    Unmade::TimedOut => {
                        socket.dialing();
                        socket.connecting(([127, 0, 0, 1], 9).into());
                        let elapsed =
                            tokio::time::timeout(Duration::ZERO, std::future::pending::<()>())
                                .await
                                .expect_err("pending never completes");
                        Err(ConnectError::unavailable("TCP connect did not complete")
                            .with_source(elapsed))
                    }
                }
            })
        }
    }

    /// An h2c peer answering 200, counting the requests it took.
    async fn answering_peer() -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let uri = format!(
            "http://{}/svc/Method",
            listener.local_addr().expect("address")
        );
        let taken = Arc::new(AtomicUsize::new(0));
        let counting = Arc::clone(&taken);
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let counting = Arc::clone(&counting);
                tokio::spawn(async move {
                    let Ok(mut connection) = h2::server::handshake(tcp).await else {
                        return;
                    };
                    while let Some(Ok((_request, mut respond))) = connection.accept().await {
                        counting.fetch_add(1, Ordering::SeqCst);
                        drop(respond.send_response(Response::new(()), true));
                    }
                });
            }
        });
        (uri, taken)
    }

    /// Sends one request through a pool whose first `failures` dials fail.
    async fn detoured(
        how: Unmade,
        failures: usize,
        held: Duration,
        timeout_ms: u64,
    ) -> (Result<(), ConnectError>, usize, usize) {
        let dead = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            format!("http://{}/", listener.local_addr().expect("address"))
        };
        let (uri, taken) = answering_peer().await;
        let dials = Arc::new(AtomicUsize::new(0));
        let dial = Detour {
            connector: Connector::new(None, Duration::from_secs(5), Duration::from_secs(5)),
            how,
            dead: dead.parse().expect("uri"),
            failures,
            held,
            dials: Arc::clone(&dials),
        };
        let pool = Arc::new(Pool::new(dial, Lifecycle::IdleClose));
        let request = Request::post(uri)
            .header("connect-timeout-ms", timeout_ms)
            .body(full_body(Bytes::from_static(b"{}")))
            .expect("request");
        let outcome = send(pool, request, None, Probe::default()).await.map(drop);
        (
            outcome,
            dials.load(Ordering::SeqCst),
            taken.load(Ordering::SeqCst),
        )
    }

    #[tokio::test]
    async fn an_unmade_tcp_connect_is_replayed_once() {
        for how in [Unmade::Refused, Unmade::TimedOut] {
            let (outcome, dials, taken) = detoured(how, 1, Duration::ZERO, 10_000).await;
            outcome.expect("the replay reaches the peer");
            assert_eq!((dials, taken), (2, 1));
        }
    }

    #[tokio::test]
    async fn a_second_unmade_tcp_connect_reaches_the_caller() {
        for how in [Unmade::Refused, Unmade::TimedOut] {
            let (outcome, dials, taken) = detoured(how, 2, Duration::ZERO, 10_000).await;
            let error = outcome.expect_err("both dials fail");
            assert_eq!(error.code, ErrorCode::Unavailable);
            assert!(failed_to_connect(&error), "{error:?}");
            assert_eq!((dials, taken), (2, 0));
        }
    }

    #[tokio::test]
    async fn an_unmade_tcp_connect_is_not_replayed_past_the_deadline() {
        let (outcome, dials, taken) =
            detoured(Unmade::Refused, 1, Duration::from_millis(60), 20).await;
        outcome.expect_err("no time is left");
        assert_eq!((dials, taken), (1, 0));
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_read_is_unavailable() {
        /// A body that states its size and fails when read.
        struct Broken;

        impl http_body::Body for Broken {
            type Data = Bytes;
            type Error = ConnectError;

            fn poll_frame(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<Option<Result<Frame<Bytes>, ConnectError>>> {
                Poll::Ready(Some(Err(ConnectError::unavailable("broken"))))
            }

            fn size_hint(&self) -> SizeHint {
                SizeHint::with_exact(1)
            }
        }

        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        server.set_nonblocking(true).expect("nonblocking");
        let origin = format!("http://{}", server.local_addr().expect("address"));
        let request = Request::post(format!("{origin}/svc/Method"))
            .extension(CookieJar::new(&origin).expect("origin"))
            .body(Broken.boxed())
            .expect("request");

        let outcome = HttpTransport::h2c().send(request).await;
        let error = outcome.map(drop).expect_err("unreadable");

        assert_eq!(error.code, ErrorCode::Unavailable);
        let unreached = server.accept().expect_err("no connection");
        assert_eq!(unreached.kind(), std::io::ErrorKind::WouldBlock);
    }
}

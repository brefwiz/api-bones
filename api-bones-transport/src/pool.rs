// SPDX-License-Identifier: MIT
//! One connection per peer, opened once however many requests ask at once.
//!
//! A pinned pool (the fleet's) also keeps the connection current: when the
//! server announces the end of a connection or the connection reaches its age
//! cap, a task per peer dials the successor off the request path and swaps it
//! in before the old connection is closed.

use std::collections::HashMap;
use std::error::Error as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use http::Uri;
use tokio::runtime::Handle;
use tokio::sync::Mutex as AsyncMutex;

use connectrpc::ConnectError;

use crate::FLEET_CONNECT_BOUND;
use crate::classify::TransportError;
use crate::conn::{Conn, Lifecycle};
use crate::connector::Dial;
use crate::socket::{Dialing, Probe, Socket};
use crate::{WireFacts, driver, peer};

/// How long a successor may take to open: the connector's establishment bound
/// and the HTTP/2 handshake after it. A successor that takes longer failed.
const SUCCESSOR_DIAL_BOUND: Duration = FLEET_CONNECT_BOUND.saturating_mul(2);

/// How long a request waits for the successor of a connection its server
/// ended: the successor's own bound, and the time to put it in place. A
/// request that waited this long dials for itself.
const SUCCESSOR_WAIT: Duration = SUCCESSOR_DIAL_BOUND.saturating_add(FLEET_CONNECT_BOUND);

/// How long a successor must have been open before its retirement is answered
/// with another background dial. A peer that ends every connection right after
/// its handshake would otherwise be redialed at handshake speed with no request
/// asking, each dial a full handshake. Rotation of a healthy connection comes
/// long after this floor, which leaves it untouched; a connection retired
/// sooner is left to the next request, which dials for itself.
const MIN_SUCCESSOR_LIFE: Duration = Duration::from_secs(30);

impl Slot {
    /// Shows `socket` to the requests queued behind its dial.
    fn dials(&self, socket: Option<Socket>) {
        // A single assignment, so a poisoned state is whole.
        *self.dialing.lock().unwrap_or_else(PoisonError::into_inner) = socket;
    }
}

/// A peer's connection, and the failure of the dial that last failed.
#[derive(Default)]
struct Slot {
    /// Counts failed dials. A caller reads it before waiting for `state`, so
    /// it can tell a failure that happened while it waited from an older one.
    epoch: AtomicU64,
    state: AsyncMutex<SlotState>,
    /// The socket of the dial a request holds `state` across.
    dialing: Dialing,
}

#[derive(Default)]
struct SlotState {
    conn: Option<Arc<Conn>>,
    /// The epoch, message, refusal and socket facts of the last failed dial.
    failed: Option<(u64, String, Option<ConnectError>, Option<WireFacts>)>,
}

impl Drop for Slot {
    /// A connection does not outlive the slot that holds it: when its pool is
    /// gone, a successor that was still dialing ends here.
    fn drop(&mut self) {
        if let Some(conn) = self.state.get_mut().conn.take() {
            conn.close();
        }
    }
}

/// The connections of a transport, by peer (scheme, host and port).
pub(crate) struct Pool {
    dial: Arc<dyn Dial>,
    lifecycle: Lifecycle,
    /// The runtime that drives the connections and their replacement.
    runtime: Handle,
    peers: Mutex<HashMap<String, Arc<Slot>>>,
}

impl Pool {
    /// A pool whose connections the process driver runtime drives.
    pub(crate) fn new(dial: impl Dial + 'static, lifecycle: Lifecycle) -> Self {
        Self::on(driver::handle().clone(), dial, lifecycle)
    }

    /// A pool whose connections `runtime` drives.
    pub(crate) fn on(runtime: Handle, dial: impl Dial + 'static, lifecycle: Lifecycle) -> Self {
        Self {
            dial: Arc::new(dial),
            lifecycle,
            runtime,
            peers: Mutex::default(),
        }
    }

    /// The open connection to the peer `uri` names. A burst of callers to a
    /// peer with no connection waits on one connect: the peer's slot is held
    /// across it, and when that connect fails every caller that queued before
    /// it failed gets its failure instead of dialing in turn. A connection
    /// flagged closed (it received a GOAWAY, failed its keepalive, idled out,
    /// or a replay moved off it) is replaced.
    ///
    /// On a pinned pool, a connection whose server announced its end is
    /// already being replaced: the caller waits, for a bounded time, for the
    /// successor instead of dialing.
    pub(crate) async fn acquire(
        &self,
        uri: &Uri,
        probe: &Probe,
    ) -> Result<Arc<Conn>, TransportError> {
        let slot = {
            // The map only gains entries, so a panic while holding the lock
            // cannot leave it half-written.
            let mut peers = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(peers.entry(key(uri)).or_default())
        };
        let ticket = slot.epoch.load(Ordering::SeqCst);
        probe.queued(&slot.dialing);
        let mut waited = false;
        loop {
            let mut state = slot.state.lock().await;
            if let Some(conn) = state.conn.as_ref() {
                if conn.routable() {
                    return Ok(Arc::clone(conn));
                }
                if !waited && conn.awaits_successor() {
                    let conn = Arc::clone(conn);
                    drop(state);
                    waited = true;
                    conn.successor(SUCCESSOR_WAIT).await;
                    continue;
                }
            }
            if let Some((_, message, refusal, wire)) =
                state.failed.as_ref().filter(|(epoch, ..)| *epoch > ticket)
            {
                let shared = match refusal {
                    Some(refusal) => TransportError::connect(refusal.clone()),
                    None => TransportError::connect(message.clone()),
                };
                return Err(match wire {
                    Some(facts) => shared.with_wire(facts.clone()),
                    None => shared,
                });
            }
            let socket = Socket::default();
            probe.dialing(&socket);
            slot.dials(Some(socket.clone()));
            // Not cleared by a guard: a dropped caller's own probe is read
            // after its future is gone, and the next dialer replaces this.
            let dialed = Conn::dial(&self.dial, uri, &self.runtime, self.lifecycle, socket).await;
            slot.dials(None);
            return match dialed {
                Ok(conn) => {
                    state.conn = Some(Arc::clone(&conn));
                    if self.lifecycle == Lifecycle::Pinned {
                        self.keep_current(&slot, uri, &conn);
                    }
                    Ok(conn)
                }
                Err(error) => {
                    let epoch = slot.epoch.fetch_add(1, Ordering::SeqCst) + 1;
                    state.failed =
                        Some((epoch, cause(&error), error.refusal(), error.wire().cloned()));
                    Err(error)
                }
            };
        }
    }

    /// Starts the task that replaces `conn`, and each successor after it,
    /// when its server ends it or it reaches its age cap.
    fn keep_current(&self, slot: &Arc<Slot>, uri: &Uri, conn: &Arc<Conn>) {
        drop(self.runtime.spawn(replace(
            Arc::downgrade(slot),
            Arc::clone(&self.dial),
            self.runtime.clone(),
            uri.clone(),
            Arc::clone(conn),
        )));
    }
}

/// What a failed dial says, without the wrapper every error carries.
fn cause(error: &TransportError) -> String {
    error
        .source()
        .map_or_else(|| error.to_string(), ToString::to_string)
}

/// Replaces `conn` once it is to be retired, then its successor, and so on,
/// until a connection ends without being retired, a successor fails to dial,
/// or the pool is gone.
///
/// The successor is dialed with no lock held, so a request that finds the
/// connection still usable (it only reached its age cap) goes on using it.
/// This task is the only one that dials for a connection that is being
/// retired, which is what makes the successor single-flight; a request whose
/// connection the server ended waits on it. A successor that fails is logged
/// and not retried: the next request dials for itself. So is a successor
/// retired within [`MIN_SUCCESSOR_LIFE`] of opening.
async fn replace(
    slot: Weak<Slot>,
    dial: Arc<dyn Dial>,
    runtime: Handle,
    uri: Uri,
    first: Arc<Conn>,
) {
    let mut conn = first;
    let mut is_successor = false;
    while let Some(reason) = conn.retiring().await {
        if slot.strong_count() == 0 {
            conn.close();
            conn.replaced();
            return;
        }
        if is_successor && conn.age() < MIN_SUCCESSOR_LIFE {
            tracing::warn!(
                target: "api_bones_transport",
                event = "connection_replacement_suppressed",
                peer = %conn.peer(),
                reason = reason.as_str(),
                open_ms = u64::try_from(conn.age().as_millis()).unwrap_or(u64::MAX),
                replacement = "suppressed",
            );
            conn.close();
            conn.replaced();
            return;
        }
        let successor = tokio::time::timeout(
            SUCCESSOR_DIAL_BOUND,
            Conn::dial(&dial, &uri, &runtime, Lifecycle::Pinned, Socket::default()),
        )
        .await
        .unwrap_or_else(|_elapsed| {
            Err(TransportError::connect(
                "the successor did not open within its bound",
            ))
        });
        let installed = match successor {
            Ok(next) => install(&slot, &conn, next).await,
            Err(error) => {
                tracing::warn!(
                    target: "api_bones_transport",
                    event = "connection_replacement_failed",
                    peer = %conn.peer(),
                    reason = reason.as_str(),
                    error = %cause(&error),
                );
                None
            }
        };
        conn.close();
        let Some(next) = installed else {
            conn.replaced();
            return;
        };
        tracing::info!(
            target: "api_bones_transport",
            event = "connection_replaced",
            peer = %conn.peer(),
            reason = reason.as_str(),
        );
        conn.replaced();
        conn = next;
        is_successor = true;
    }
}

/// Puts `next` in place of `old` in the peer's slot. `next` is closed, and
/// `None` returned, when the pool is gone or a request already dialed a
/// connection of its own.
async fn install(slot: &Weak<Slot>, old: &Arc<Conn>, next: Arc<Conn>) -> Option<Arc<Conn>> {
    let Some(slot) = slot.upgrade() else {
        next.close();
        return None;
    };
    let mut state = slot.state.lock().await;
    if state
        .conn
        .as_ref()
        .is_some_and(|held| Arc::ptr_eq(held, old))
    {
        state.conn = Some(Arc::clone(&next));
        Some(next)
    } else {
        next.close();
        None
    }
}

impl Drop for Pool {
    /// Connections do not outlive the transport that owns them: each is
    /// flagged closed, finishes the requests it has, and ends. No request
    /// holds the pool while it is dropped, so no slot is locked.
    fn drop(&mut self) {
        let peers = self.peers.get_mut().unwrap_or_else(PoisonError::into_inner);
        for slot in peers.values() {
            let pooled = slot
                .state
                .try_lock()
                .ok()
                .and_then(|state| state.conn.clone());
            if let Some(conn) = pooled {
                conn.close();
            }
        }
    }
}

fn key(uri: &Uri) -> String {
    format!("{}://{}", uri.scheme_str().unwrap_or(""), peer::name(uri))
}

#[cfg(test)]
mod tests {

    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use bytes::Bytes;
    use connectrpc::client::full_body;
    use futures_util::future::join_all;
    use http::Response;
    use http_body_util::BodyExt as _;
    use tokio::io::{DuplexStream, duplex};
    use tokio::sync::Notify;
    use tokio::time::{Instant, sleep, timeout};

    use super::*;
    use crate::capture::Capture;
    use crate::connector::{BoxFuture, Io, erase};
    use crate::{CONNECTION_AGE_CAP, POOL_IDLE_TIMEOUT};

    /// What the fake peer counts and how it behaves on the next dial.
    #[derive(Default)]
    struct Peer {
        dials: AtomicUsize,
        closed: AtomicUsize,
        refuse: AtomicBool,
        /// Every later connection is ended by its server right after the
        /// handshake.
        drain_on_open: AtomicBool,
        /// A drain ends the connection with an error-coded GOAWAY.
        error_goaway: AtomicBool,
        delay: Mutex<Duration>,
        drains: Mutex<Vec<Arc<Notify>>>,
    }

    impl Peer {
        fn dials(&self) -> usize {
            self.dials.load(Ordering::SeqCst)
        }

        /// Connections whose server side ended.
        fn closed(&self) -> usize {
            self.closed.load(Ordering::SeqCst)
        }

        /// Makes the server of the `index`th connection announce its end.
        fn drain(&self, index: usize) {
            self.drains.lock().expect("drains")[index].notify_one();
        }

        /// Makes every later dial take `delay` before it answers.
        fn dial_takes(&self, delay: Duration) {
            *self.delay.lock().expect("delay") = delay;
        }

        fn refuse_dials(&self, refuse: bool) {
            self.refuse.store(refuse, Ordering::SeqCst);
        }

        fn drain_on_open(&self, drain: bool) {
            self.drain_on_open.store(drain, Ordering::SeqCst);
        }

        fn error_goaway(&self, error: bool) {
            self.error_goaway.store(error, Ordering::SeqCst);
        }
    }

    /// Dials the fake peer: an in-memory pipe with a real HTTP/2 server on the
    /// other end.
    struct Fake(Arc<Peer>);

    impl Dial for Fake {
        fn connect<'a>(
            &'a self,
            _uri: &'a Uri,
            _socket: &'a Socket,
        ) -> BoxFuture<'a, Result<Io, ConnectError>> {
            Box::pin(async move {
                self.0.dials.fetch_add(1, Ordering::SeqCst);
                let delay = *self.0.delay.lock().expect("delay");
                sleep(delay).await;
                if self.0.refuse.load(Ordering::SeqCst) {
                    return Err(ConnectError::unavailable("the peer refused the connection"));
                }
                let (client, server) = duplex(1 << 20);
                let drain = Arc::new(Notify::new());
                self.0
                    .drains
                    .lock()
                    .expect("drains")
                    .push(Arc::clone(&drain));
                drop(tokio::spawn(serve(server, drain, Arc::clone(&self.0))));
                Ok(erase(client))
            })
        }
    }

    /// Answers every request with 200 until `drain` fires, then ends the
    /// connection the way a draining server does.
    async fn serve(io: DuplexStream, drain: Arc<Notify>, peer: Arc<Peer>) {
        if let Ok(mut server) = h2::server::handshake(io).await {
            let mut draining = peer.drain_on_open.load(Ordering::SeqCst);
            if draining {
                server.graceful_shutdown();
            }
            loop {
                tokio::select! {
                    () = drain.notified(), if !draining => {
                        if peer.error_goaway.load(Ordering::SeqCst) {
                            server.abrupt_shutdown(h2::Reason::ENHANCE_YOUR_CALM);
                        } else {
                            server.graceful_shutdown();
                        }
                        draining = true;
                    }
                    next = server.accept() => match next {
                        Some(Ok((_request, mut respond))) => {
                            drop(respond.send_response(Response::new(()), true));
                        }
                        _ => break,
                    },
                }
            }
        }
        peer.closed.fetch_add(1, Ordering::SeqCst);
    }

    fn uri() -> Uri {
        "http://peer:80/svc/Method".parse().expect("uri")
    }

    fn pool(peer: &Arc<Peer>, lifecycle: Lifecycle) -> Pool {
        Pool::on(Handle::current(), Fake(Arc::clone(peer)), lifecycle)
    }

    /// A pinned pool whose first connection has reached its age cap while the
    /// successor's slow dial is still in flight.
    async fn at_age_cap_with_slow_successor() -> (Arc<Peer>, Pool, Arc<Conn>) {
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;

        peer.dial_takes(Duration::from_millis(100));
        sleep(CONNECTION_AGE_CAP + Duration::from_millis(10)).await;
        (peer, pool, first)
    }

    /// One request, as the transport makes it: the connection the pool hands
    /// out, a stream on it, and the whole response.
    async fn request(pool: &Pool) -> Arc<Conn> {
        let conn = pool
            .acquire(&uri(), &Probe::default())
            .await
            .expect("acquire");
        let (parts, body) = http::Request::post("http://peer/svc/Method")
            .body(full_body(Bytes::new()))
            .expect("request")
            .into_parts();
        let response = conn.send(parts, body, &Arc::default()).await.expect("sent");
        response.into_body().collect().await.expect("response body");
        conn
    }

    type Events = Arc<Mutex<Vec<String>>>;

    fn capture() -> (Events, tracing::subscriber::DefaultGuard) {
        let events = Events::default();
        let guard = tracing::subscriber::set_default(Capture(Arc::clone(&events)));
        (events, guard)
    }

    /// The events named `name`, as `field=value` text.
    fn named(events: &Events, name: &str) -> Vec<String> {
        let wanted = format!("event=\"{name}\"");
        events
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.contains(&wanted))
            .cloned()
            .collect()
    }

    /// Fails when an event named `name` was logged.
    fn assert_none(events: &Events, name: &str) {
        assert_eq!(named(events, name), Vec::<String>::new(), "{name} logged");
    }

    #[test]
    fn peers_differ_by_scheme_host_and_port() {
        let key = |uri: &str| super::key(&uri.parse().expect("uri"));
        assert_eq!(key("http://a:80/x"), key("http://a:80/y"));
        assert_ne!(key("http://a:80/x"), key("https://a:80/x"));
        assert_ne!(key("http://a:80/x"), key("http://a:81/x"));
        assert_ne!(key("http://a:80/x"), key("http://b:80/x"));
        assert_eq!(key("http://u:p@a:80/x"), key("http://a:80/x"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_drain_is_answered_by_a_successor_dialed_off_the_request_path() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;
        assert_eq!(peer.dials(), 1);

        peer.drain(0);
        sleep(Duration::from_millis(50)).await;
        assert_eq!(peer.dials(), 2, "the successor was dialed with no request");
        assert!(first.is_closed());

        let next = request(&pool).await;
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(peer.dials(), 2, "the request dialed nothing");

        sleep(Duration::from_secs(1)).await;
        assert_eq!(peer.closed(), 1, "the drained connection ended");
        let replaced = named(&events, "connection_replaced");
        assert_eq!(replaced.len(), 1, "{replaced:?}");
        assert!(replaced[0].contains("reason=\"drain\""), "{replaced:?}");
        assert!(replaced[0].contains("peer=peer:80"), "{replaced:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_fleet_connection_idle_for_two_minutes_is_kept_and_serves_without_a_dial() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;

        sleep(Duration::from_secs(120)).await;
        let again = request(&pool).await;

        assert!(Arc::ptr_eq(&first, &again), "the same connection served");
        assert_eq!(peer.dials(), 1);
        assert_none(&events, "connection_replaced");
    }

    #[tokio::test(start_paused = true)]
    async fn a_fleet_connection_idle_past_its_age_cap_is_replaced_before_the_next_request() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;

        let cap = CONNECTION_AGE_CAP.as_secs();
        sleep(Duration::from_secs(cap - 1)).await;
        assert_eq!(peer.dials(), 1, "nothing is replaced before the cap");
        assert!(!first.is_closed());

        sleep(Duration::from_secs(2)).await;
        assert_eq!(peer.dials(), 2, "the successor was dialed at the cap");

        sleep(Duration::from_secs(400 - cap - 1)).await;
        let next = request(&pool).await;
        assert!(!Arc::ptr_eq(&first, &next));
        assert!(first.is_closed());
        assert_eq!(peer.dials(), 2, "the request dialed nothing");
        let replaced = named(&events, "connection_replaced");
        assert_eq!(replaced.len(), 1, "{replaced:?}");
        assert!(replaced[0].contains("reason=\"age_cap\""), "{replaced:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_at_its_age_cap_serves_until_its_successor_is_ready() {
        let (peer, pool, first) = at_age_cap_with_slow_successor().await;
        assert_eq!(peer.dials(), 2, "the successor is in flight");
        let during = request(&pool).await;
        assert!(Arc::ptr_eq(&first, &during), "the old connection served");
        assert_eq!(peer.dials(), 2, "the request did not dial");

        sleep(Duration::from_millis(200)).await;
        let after = request(&pool).await;
        assert!(!Arc::ptr_eq(&first, &after));
        assert_eq!(peer.dials(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_drain_during_the_age_cap_replacement_makes_requests_wait_for_the_successor() {
        let (peer, pool, first) = at_age_cap_with_slow_successor().await;
        peer.drain(0);
        sleep(Duration::from_millis(10)).await;

        let next = request(&pool).await;
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(peer.dials(), 2, "one successor served both reasons");
    }

    #[tokio::test(start_paused = true)]
    async fn twenty_requests_during_a_drain_wait_for_one_successor() {
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;

        peer.dial_takes(Duration::from_millis(100));
        peer.drain(0);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(peer.dials(), 2, "the successor is in flight");

        let served = timeout(
            Duration::from_secs(5),
            join_all((0..20).map(|_| request(&pool))),
        )
        .await
        .expect("the requests waited for the successor and completed");
        assert_eq!(peer.dials(), 2, "one successor, no dial by a request");
        assert!(!Arc::ptr_eq(&first, &served[0]));
        assert!(served.iter().all(|conn| Arc::ptr_eq(conn, &served[0])));
    }

    #[tokio::test(start_paused = true)]
    async fn a_successor_that_does_not_open_within_its_bound_fails_and_the_waiting_request_dials() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;

        peer.dial_takes(Duration::from_secs(5));
        peer.drain(0);
        sleep(Duration::from_millis(10)).await;
        let started = Instant::now();
        let next = request(&pool).await;

        let waited = started.elapsed();
        assert!(waited >= SUCCESSOR_DIAL_BOUND, "{waited:?}");
        assert!(
            waited < SUCCESSOR_DIAL_BOUND + Duration::from_secs(6),
            "{waited:?}"
        );
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(peer.dials(), 3, "the request dialed after the failure");
        let failed = named(&events, "connection_replacement_failed");
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("within its bound"), "{failed:?}");

        sleep(Duration::from_secs(10)).await;
        assert_eq!(
            peer.closed(),
            2,
            "the drained connection and the abandoned successor ended"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_successor_is_logged_and_the_next_request_dials_for_itself() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;

        peer.refuse_dials(true);
        peer.drain(0);
        sleep(Duration::from_millis(50)).await;
        assert_eq!(peer.dials(), 2, "one attempt, no retry");
        sleep(Duration::from_secs(60)).await;
        assert_eq!(peer.dials(), 2, "no backoff retry either");
        let failed = named(&events, "connection_replacement_failed");
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("peer=peer:80"), "{failed:?}");
        assert!(failed[0].contains("reason=\"drain\""), "{failed:?}");
        assert!(failed[0].contains("refused"), "{failed:?}");
        assert_none(&events, "connection_replaced");

        peer.refuse_dials(false);
        let next = request(&pool).await;
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(peer.dials(), 3, "the request dialed for itself");
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_drains_every_connection_at_once_is_not_redialed_in_the_background() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let _first = request(&pool).await;

        peer.drain_on_open(true);
        peer.drain(0);
        sleep(Duration::from_secs(120)).await;
        assert_eq!(
            peer.dials(),
            2,
            "one successor, then no background dial however long no request comes"
        );
        let suppressed = named(&events, "connection_replacement_suppressed");
        assert_eq!(suppressed.len(), 1, "{suppressed:?}");
        assert!(suppressed[0].contains("peer=peer:80"), "{suppressed:?}");
        assert!(suppressed[0].contains("reason=\"drain\""), "{suppressed:?}");
        assert!(suppressed[0].contains("suppressed"), "{suppressed:?}");

        peer.drain_on_open(false);
        let next = request(&pool).await;
        assert!(!next.is_closed());
        assert_eq!(peer.dials(), 3, "the request dialed for itself");
    }

    #[tokio::test(start_paused = true)]
    async fn a_successor_that_lived_past_the_floor_is_replaced_in_turn() {
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let _first = request(&pool).await;

        peer.drain(0);
        sleep(MIN_SUCCESSOR_LIFE + Duration::from_secs(1)).await;
        assert_eq!(peer.dials(), 2);
        peer.drain(1);
        sleep(Duration::from_millis(50)).await;
        assert_eq!(peer.dials(), 3, "a long-lived successor is replaced ahead");
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_coded_goaway_triggers_no_background_dial() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let first = request(&pool).await;

        peer.error_goaway(true);
        peer.drain(0);
        sleep(Duration::from_secs(60)).await;
        assert_eq!(peer.dials(), 1, "no successor was dialed ahead");
        assert!(first.is_closed());
        assert_none(&events, "connection_replaced");
        let refused = named(&events, "connection_refused_by_goaway");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("peer=peer:80"), "{refused:?}");
        assert!(refused[0].contains("suppressed"), "{refused:?}");

        peer.error_goaway(false);
        let next = request(&pool).await;
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(peer.dials(), 2, "the request dialed for itself");
    }

    #[tokio::test(start_paused = true)]
    async fn a_non_fleet_connection_closes_when_unused_and_is_not_replaced_ahead() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::IdleClose);
        let first = request(&pool).await;

        sleep(POOL_IDLE_TIMEOUT + Duration::from_secs(1)).await;
        assert!(first.is_closed(), "closed after the idle timeout");
        let next = request(&pool).await;
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(peer.dials(), 2, "the request opened the next connection");

        peer.drain(1);
        sleep(Duration::from_secs(1)).await;
        assert_eq!(
            peer.dials(),
            2,
            "a drain is not answered ahead of a request"
        );
        assert_none(&events, "connection_replaced");
    }

    #[tokio::test(start_paused = true)]
    async fn a_successor_still_dialing_when_the_pool_is_dropped_is_closed() {
        let (events, _guard) = capture();
        let peer = Arc::new(Peer::default());
        let pool = pool(&peer, Lifecycle::Pinned);
        let _first = request(&pool).await;

        peer.dial_takes(Duration::from_millis(100));
        peer.drain(0);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(peer.dials(), 2, "the successor is in flight");
        drop(pool);
        sleep(Duration::from_secs(1)).await;

        assert_eq!(peer.closed(), 2, "neither connection outlived the pool");
        assert_none(&events, "connection_replaced");
    }
}

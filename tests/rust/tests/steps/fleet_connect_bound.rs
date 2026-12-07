// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_fleet_connect_bound.feature`.

use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

use api_bones_transport::{FLEET_CONNECT_BOUND, HttpTransport, failed_to_connect};
use buffa_types::google::protobuf::{Empty, EmptyView};
use connectrpc::ConnectError;
use connectrpc::client::{CallOptions, ClientConfig, call_unary};
use connectrpc::{ConnectRpcService, Router, Server, Spec, StreamType};
use cucumber::{given, then, when};
use serde_json::Value;
use tokio::sync::watch;

use crate::world::FleetConnectBoundWorld;

use super::tracing_fields::{Fields, TelemetryFields as EventFields};

/// Every event the transport emits, with its name and fields.
static EVENTS: LazyLock<Mutex<Vec<EventFields>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn events() -> MutexGuard<'static, Vec<EventFields>> {
    EVENTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Carries the number of events recorded so far; a Given step that waits for
/// an event is woken by each one.
static RECORDED: LazyLock<watch::Sender<usize>> = LazyLock::new(|| watch::channel(0).0);

/// How long the client has to log an event the Given steps wait for.
const EVENT_WAIT: Duration = Duration::from_secs(5);

struct EventLayer;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EventLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "api_bones_transport" {
            let mut fields = Fields(EventFields::new());
            event.record(&mut fields);
            fields
                .0
                .insert("level".into(), event.metadata().level().to_string().into());
            let recorded = {
                let mut all = events();
                all.push(fields.0);
                all.len()
            };
            RECORDED.send_replace(recorded);
        }
    }
}

fn capture_events() {
    use tracing_subscriber::prelude::*;
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(EventLayer))
            .expect("transport tracing subscriber");
    });
}

/// The peer as the transport names it in an event: scheme, userinfo and path
/// removed.
fn redacted_peer(world: &FleetConnectBoundWorld) -> String {
    format!("127.0.0.1:{}", world.port)
}

/// The events the scenario's peer is named in, recorded since the scenario
/// marked its start.
fn peer_events(world: &FleetConnectBoundWorld) -> Vec<EventFields> {
    let peer = redacted_peer(world);
    events()
        .iter()
        .skip(world.events_from)
        .filter(|e| e.get("peer").and_then(Value::as_str) == Some(peer.as_str()))
        .cloned()
        .collect()
}

/// The events naming `event` among [`peer_events`].
fn events_named(event: &str, world: &FleetConnectBoundWorld) -> Vec<EventFields> {
    peer_events(world)
        .into_iter()
        .filter(|e| e.get("event").and_then(Value::as_str) == Some(event))
        .collect()
}

/// Waits until the client has logged `event` for the scenario's peer.
async fn wait_for_event(event: &str, world: &FleetConnectBoundWorld) {
    let mut recorded = RECORDED.subscribe();
    tokio::time::timeout(
        EVENT_WAIT,
        recorded.wait_for(|_| !events_named(event, world).is_empty()),
    )
    .await
    .unwrap_or_else(|_| panic!("the client logged no {event} event for the peer"))
    .expect("the event recorder is gone");
}

#[given("a fleet peer that accepts connections and never answers")]
async fn given_silent_peer(world: &mut FleetConnectBoundWorld) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    world.port = listener.local_addr().expect("addr").port();
    // Sockets are held open and never written to, so the TLS handshake hangs.
    world.peer = Some(tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
        drop(held);
    }));
}

#[given("a fleet peer that refuses connections")]
async fn given_refusing_peer(world: &mut FleetConnectBoundWorld) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    world.port = listener.local_addr().expect("addr").port();
    drop(listener);
}

#[given("a fleet peer that answers every call with a failure")]
async fn given_failing_peer(world: &mut FleetConnectBoundWorld) {
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    world.port = bound.local_addr().expect("addr").port();
    world.plaintext = true;
    // No service is registered, so the peer answers the request with an error
    // after the connection is established.
    world.peer = Some(tokio::spawn(async move {
        let _ = bound
            .serve_with_service(ConnectRpcService::new(Router::new()))
            .await;
    }));
}

#[given("the peer is addressed by a URL carrying credentials and a path")]
fn given_decorated_url(world: &mut FleetConnectBoundWorld) {
    world.decorated = true;
}

/// The address the workload dials the peer at.
fn peer_address(world: &FleetConnectBoundWorld) -> String {
    if world.decorated {
        format!("alice:hunter2@127.0.0.1:{}/private/path", world.port)
    } else {
        format!("127.0.0.1:{}", world.port)
    }
}

fn peer_url(world: &FleetConnectBoundWorld, scheme: &str) -> ClientConfig {
    ClientConfig::new(
        format!("{scheme}://{}", peer_address(world))
            .parse()
            .expect("uri"),
    )
}

/// One unary call over `client`.
async fn ping(transport: &HttpTransport, config: &ClientConfig) -> Result<(), ConnectError> {
    call_unary::<_, Empty, EmptyView>(
        transport,
        config,
        Spec::client("/probe.v1.Probe/Ping", StreamType::Unary),
        Empty::default(),
        CallOptions::default(),
    )
    .await
    .map(|_| ())
}

#[when("the workload calls it over a fleet client")]
async fn when_call(world: &mut FleetConnectBoundWorld) {
    capture_events();
    let _ = connectrpc::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (client, scheme) = if world.plaintext {
        (HttpTransport::h2c(), "http")
    } else {
        (
            HttpTransport::fleet(api_bones::connect::client_tls_config()),
            "https",
        )
    };
    let config = peer_url(world, scheme);
    world.events_from = events().len();
    let started = Instant::now();
    let result = ping(&client, &config).await;
    world.elapsed = Some(started.elapsed());
    let Err(failure) = result else {
        panic!("the call must fail");
    };
    world.failure = Some(failure);
}

#[given("a fleet peer that ends its first connection with a GOAWAY after its first call")]
async fn given_draining_peer(world: &mut FleetConnectBoundWorld) {
    start_goaway_peer(world, h2::Reason::NO_ERROR).await;
}

#[given(
    "a fleet peer that ends its first connection with an error-coded GOAWAY after its first call"
)]
async fn given_refusing_goaway_peer(world: &mut FleetConnectBoundWorld) {
    start_goaway_peer(world, h2::Reason::INTERNAL_ERROR).await;
}

async fn start_goaway_peer(world: &mut FleetConnectBoundWorld, reason: h2::Reason) {
    let peer = crate::world::spawn_goaway_peer(reason).await;
    world.port = peer.port;
    world.peer_trust = Some(peer.trust);
    world.peer_accepts = Some(peer.accepted);
    world.peer = Some(peer.task);
}

/// How many connections the scenario's peer has accepted.
fn accepts_so_far(world: &FleetConnectBoundWorld) -> usize {
    world
        .peer_accepts
        .as_ref()
        .expect("no peer")
        .count
        .load(Ordering::SeqCst)
}

#[given("the workload has called it once over a fleet http transport")]
async fn given_called_once(world: &mut FleetConnectBoundWorld) {
    capture_events();
    let trust = world
        .peer_trust
        .clone()
        .expect("no peer with a certificate");
    let transport = HttpTransport::fleet(trust);
    world.events_from = events().len();
    world.accepts_at_first = accepts_so_far(world);
    let first = ping(&transport, &peer_url(world, "https")).await;
    assert!(first.is_ok(), "the first call is not answered: {first:?}");
    world.kept_transport = Some(transport);
}

#[given("the peer has accepted a successor connection with no call in flight")]
async fn given_successor_accepted(world: &mut FleetConnectBoundWorld) {
    let accepts = world.peer_accepts.as_ref().expect("no peer");
    tokio::time::timeout(EVENT_WAIT, accepts.second.notified())
        .await
        .expect("the client dialed no successor");
}

#[given("the client has logged that it replaced the connection")]
async fn given_replacement_logged(world: &mut FleetConnectBoundWorld) {
    wait_for_event("connection_replaced", world).await;
}

#[given("the client has logged that the peer refused its connection with a GOAWAY")]
async fn given_refusal_logged(world: &mut FleetConnectBoundWorld) {
    wait_for_event("connection_refused_by_goaway", world).await;
}

#[when("the workload calls it again over the same fleet http transport")]
async fn when_called_again(world: &mut FleetConnectBoundWorld) {
    let transport = world
        .kept_transport
        .clone()
        .expect("no transport has called yet");
    let config = peer_url(world, "https");
    world.accepts_at_call = accepts_so_far(world);
    world.call_outcome = Some(ping(&transport, &config).await);
}

/// Every Then about the second call starts from its having been answered.
fn assert_answered(world: &FleetConnectBoundWorld) {
    let outcome = world.call_outcome.as_ref().expect("no call made");
    assert!(outcome.is_ok(), "the call was not answered: {outcome:?}");
}

#[then("the call succeeds")]
fn then_answered(world: &mut FleetConnectBoundWorld) {
    assert_answered(world);
}

#[then("the peer accepted no connection while the call ran")]
fn then_no_connection_accepted(world: &mut FleetConnectBoundWorld) {
    assert_answered(world);
    assert_eq!(
        accepts_so_far(world) - world.accepts_at_call,
        0,
        "the call dialed a connection of its own"
    );
}

#[then("the peer accepted one connection while the call ran")]
fn then_one_connection_accepted(world: &mut FleetConnectBoundWorld) {
    assert_answered(world);
    assert_eq!(
        accepts_so_far(world) - world.accepts_at_call,
        1,
        "the call did not dial exactly one connection"
    );
}

#[then("the peer accepted no successor connection ahead of the call")]
fn then_no_successor_ahead(world: &mut FleetConnectBoundWorld) {
    assert_answered(world);
    assert_eq!(
        world.accepts_at_call - world.accepts_at_first,
        1,
        "a connection beyond the first call's was dialed before the second call"
    );
}

#[then("a connection_replaced event names the peer with reason drain")]
fn then_replaced_event(world: &mut FleetConnectBoundWorld) {
    assert_answered(world);
    let found = events_named("connection_replaced", world);
    assert_eq!(found.len(), 1, "expected one replaced event: {found:?}");
    assert_eq!(found[0]["peer"], redacted_peer(world), "{:?}", found[0]);
    assert_eq!(found[0]["reason"], "drain", "{:?}", found[0]);
}

#[then(
    "a connection_refused_by_goaway event names the peer and says the replacement was suppressed"
)]
fn then_refused_event(world: &mut FleetConnectBoundWorld) {
    assert_answered(world);
    let found = events_named("connection_refused_by_goaway", world);
    assert_eq!(found.len(), 1, "expected one refused event: {found:?}");
    assert_eq!(found[0]["peer"], redacted_peer(world), "{:?}", found[0]);
    assert_eq!(found[0]["level"], "WARN", "{:?}", found[0]);
    assert_eq!(found[0]["replacement"], "suppressed", "{:?}", found[0]);
}

#[then("the connection was established once for each call")]
fn then_established_twice(world: &mut FleetConnectBoundWorld) {
    assert_answered(world);
    let found = events_named("connection_established", world);
    assert_eq!(found.len(), 2, "expected two established events: {found:?}");
}

#[then("the call fails within one second")]
fn then_within_budget(world: &mut FleetConnectBoundWorld) {
    let elapsed = world.elapsed.expect("no call made");
    assert!(
        elapsed < Duration::from_secs(1),
        "call took {elapsed:?}, over the one second budget"
    );
}

#[then("the failure is reported as a failure to connect")]
fn then_connect_failure(world: &mut FleetConnectBoundWorld) {
    let failure = world.failure.as_ref().expect("no failure");
    let connecting = failed_to_connect(failure);
    assert!(connecting, "not a connect failure: {failure:?}");
}

#[then("the failure message names no peer address")]
fn then_no_address(world: &mut FleetConnectBoundWorld) {
    let failure = world.failure.as_ref().expect("no failure");
    let message = failure.message.as_deref().unwrap_or_default();
    assert!(
        !message.contains("127.0.0.1") && !message.contains(&world.port.to_string()),
        "the failure message names the peer: {message:?}"
    );
}

#[then("the failure is not reported as a failure to connect")]
fn then_not_connect_failure(world: &mut FleetConnectBoundWorld) {
    let failure = world.failure.as_ref().expect("no failure");
    let connecting = failed_to_connect(failure);
    assert!(!connecting, "wrongly a connect failure: {failure:?}");
}

fn failure_message(world: &FleetConnectBoundWorld) -> String {
    source_chain(world.failure.as_ref().expect("no failure"))
}

/// Every link of the failure's `source()` chain, outermost first: the
/// transport names the bound and its phases on the connect error it wraps.
pub(crate) fn source_chain(failure: &(dyn std::error::Error + 'static)) -> String {
    let mut links = Vec::new();
    let mut current = Some(failure);
    while let Some(link) = current {
        links.push(link.to_string());
        current = link.source();
    }
    links.join(": ")
}

#[then("the failure names the dns and tcp phases by their cost")]
fn then_names_finished_phases(world: &mut FleetConnectBoundWorld) {
    let message = failure_message(world);
    assert!(
        message.contains("dns ") && message.contains("tcp ") && message.contains("ms, "),
        "finished phases not named: {message}"
    );
    assert!(
        !message.contains("dns running") && !message.contains("tcp running"),
        "a finished phase reported as running: {message}"
    );
}

#[then("the failure names the tls phase as still running")]
fn then_names_running_phase(world: &mut FleetConnectBoundWorld) {
    let message = failure_message(world);
    assert!(
        message.contains("tls running for "),
        "running phase not named: {message}"
    );
}

#[then("the failure names when the establishment was first run and the driver's load")]
fn then_names_scheduling(world: &mut FleetConnectBoundWorld) {
    let message = failure_message(world);
    assert!(
        message.contains("first polled after ") && message.contains(" tasks alive, queue depth "),
        "scheduling report not named: {message}"
    );
}

#[then("the bound-exceeded event carries the scheduling report the failure carries")]
fn then_bound_event_scheduling(world: &mut FleetConnectBoundWorld) {
    let found = events_named("connection_establishment_bound_exceeded", world);
    assert_eq!(found.len(), 1, "expected one bound event: {found:?}");
    let scheduling = found[0]["scheduling"].as_str().expect("scheduling");
    let failure = failure_message(world);
    assert!(failure.contains(scheduling), "{failure} vs {:?}", found[0]);
}

#[then("the bound-exceeded event is a warning naming the peer, the bound and the phases")]
fn then_bound_event(world: &mut FleetConnectBoundWorld) {
    let found = events_named("connection_establishment_bound_exceeded", world);
    assert_eq!(found.len(), 1, "expected one bound event: {found:?}");
    let event = &found[0];
    assert_eq!(event["level"], "WARN", "{event:?}");
    assert_eq!(
        u128::from(event["bound_ms"].as_u64().expect("bound_ms")),
        FLEET_CONNECT_BOUND.as_millis(),
        "{event:?}"
    );
    let phases = event["phases"].as_str().expect("phases");
    assert!(phases.contains("tls running for "), "{event:?}");
    let failure = failure_message(world);
    assert!(failure.contains(phases), "{failure} vs {event:?}");
}

#[then("the established event is a debug event naming the peer and the phases")]
fn then_established_event(world: &mut FleetConnectBoundWorld) {
    let found = events_named("connection_established", world);
    assert_eq!(found.len(), 1, "expected one established event: {found:?}");
    let event = &found[0];
    assert_eq!(event["level"], "DEBUG", "{event:?}");
    let phases = event["phases"].as_str().expect("phases");
    assert!(
        phases.contains("dns ") && phases.contains("tcp "),
        "{event:?}"
    );
}

#[then("no event carries the credentials or the path")]
fn then_events_redacted(world: &mut FleetConnectBoundWorld) {
    let seen = peer_events(world);
    assert!(
        !seen.is_empty(),
        "no event named the peer {}",
        redacted_peer(world)
    );
    for event in seen {
        for (name, value) in &event {
            let text = value.to_string();
            for leaked in ["alice", "hunter2", "private"] {
                assert!(
                    !text.contains(leaked),
                    "{leaked} leaked in {name}: {event:?}"
                );
            }
        }
    }
}

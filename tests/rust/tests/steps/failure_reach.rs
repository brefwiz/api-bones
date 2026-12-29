// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_failure_reach.feature`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::Duration;

use api_bones::Reach;
use api_bones_transport::{HttpTransport, reach_of};
use buffa_types::google::protobuf::{Empty, EmptyView};
use connectrpc::client::{CallOptions, ClientConfig, call_unary};
use connectrpc::rustls::{ClientConfig as TlsConfig, RootCertStore, ServerConfig};
use connectrpc::{ConnectRpcService, Router, Server, Spec, StreamType};
use cucumber::{given, then, when};
use serde_json::Value;

use crate::world::FailureReachWorld;

use super::tracing_fields::{Fields, TelemetryFields};

/// Every event the transport emits.
static EVENTS: Mutex<Vec<TelemetryFields>> = Mutex::new(Vec::new());

struct EventLayer;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EventLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "api_bones_transport" {
            let mut fields = Fields(TelemetryFields::new());
            event.record(&mut fields);
            EVENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(fields.0);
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

#[given("a peer that refuses connections")]
async fn given_refusing_peer(world: &mut FailureReachWorld) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    world.port = listener.local_addr().expect("addr").port();
    drop(listener);
}

#[given("a peer that resets the connection once it has the request")]
async fn given_resetting_peer(world: &mut FailureReachWorld) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    world.port = listener.local_addr().expect("addr").port();
    world.peer = Some(crate::world::spawn_resetting_peer(listener));
}

#[given("a peer that answers every call with an error")]
async fn given_failing_peer(world: &mut FailureReachWorld) {
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    world.port = bound.local_addr().expect("addr").port();
    // No service is registered, so the peer answers with a coded error.
    world.peer = Some(tokio::spawn(async move {
        bound
            .serve_with_service(ConnectRpcService::new(Router::new()))
            .await
            .expect("failing peer stopped serving");
    }));
}

/// Fills the accept queue of a listener that never accepts, so the kernel
/// drops every later SYN and a connect to it runs out its bound.
#[given("a peer whose TCP connect times out")]
async fn given_unanswering_peer(world: &mut FailureReachWorld) {
    let socket = tokio::net::TcpSocket::new_v4().expect("socket");
    socket
        .bind("127.0.0.1:0".parse().expect("address"))
        .expect("bind");
    let listener = socket.listen(1).expect("listen");
    let address = listener.local_addr().expect("addr");
    world.port = address.port();
    world.listener = Some(listener);
    while let Ok(connected) = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::net::TcpStream::connect(address),
    )
    .await
    {
        world.held.push(connected.expect("queued connection"));
        assert!(world.held.len() < 1024, "the accept queue never filled");
    }
}

#[given("a peer presenting a certificate the workload does not trust")]
async fn given_untrusted_peer(world: &mut FailureReachWorld) {
    let _ = connectrpc::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).expect("cert");
    let key =
        connectrpc::rustls::pki_types::PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der());
    let mut server = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![certified.cert.der().clone()], key.into())
        .expect("server config");
    server.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    // The workload trusts another certificate, not the one presented.
    let other = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).expect("cert");
    let mut roots = RootCertStore::empty();
    roots.add(other.cert.der().clone()).expect("root");
    world.trust = Some(Arc::new(
        TlsConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    world.port = listener.local_addr().expect("addr").port();
    let accepted = Arc::clone(&world.accepted);
    world.peer = Some(tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            accepted.fetch_add(1, Ordering::SeqCst);
            drop(acceptor.accept(tcp).await);
        }
    }));
}

#[when("the workload makes a fleet call to it through the SDK transport")]
async fn when_transport_call(world: &mut FailureReachWorld) {
    capture_events();
    let (transport, scheme) = match world.trust.clone() {
        Some(trust) => (HttpTransport::tls(trust), "https"),
        None => (HttpTransport::h2c(), "http"),
    };
    let config = ClientConfig::new(
        format!("{scheme}://127.0.0.1:{}", world.port)
            .parse()
            .expect("uri"),
    );
    world.events_from = EVENTS.lock().unwrap_or_else(PoisonError::into_inner).len();
    let result = call_unary::<_, Empty, EmptyView>(
        &transport,
        &config,
        Spec::client("/probe.v1.Probe/Ping", StreamType::Unary),
        Empty::default(),
        CallOptions::default(),
    )
    .await;
    let Err(failure) = result else {
        panic!("the call must fail");
    };
    world.reach = Some(reach_of(&failure));
}

/// The attempt number, never-ran reason and replay decision of each failed
/// send to the scenario's peer.
fn failed_sends(world: &FailureReachWorld) -> Vec<(u64, String, String)> {
    let peer = format!("127.0.0.1:{}", world.port);
    let text = |event: &TelemetryFields, name: &str| {
        event
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .skip(world.events_from)
        .filter(|e| text(e, "event") == "request_failed" && text(e, "peer") == peer)
        .map(|e| {
            let attempt = e.get("attempt").and_then(Value::as_u64).expect("attempt");
            (attempt, text(e, "never_ran"), text(e, "replay"))
        })
        .collect()
}

#[then("the transport replays the call once")]
fn then_replayed_once(world: &mut FailureReachWorld) {
    let sent = |attempt, replay: &str| (attempt, "unsent".to_owned(), replay.to_owned());
    assert_eq!(
        failed_sends(world),
        [sent(1, "replaying"), sent(2, "attempts_spent")]
    );
}

#[then("the transport does not replay the call")]
fn then_not_replayed(world: &mut FailureReachWorld) {
    assert_eq!(
        failed_sends(world),
        [(1, "none".to_owned(), "may_have_run".to_owned())]
    );
}

#[then("the peer was dialed once")]
fn then_dialed_once(world: &mut FailureReachWorld) {
    assert_eq!(world.accepted.load(Ordering::SeqCst), 1);
}

#[when("the workload classifies the failure of a fleet call to it")]
async fn when_call(world: &mut FailureReachWorld) {
    let config = ClientConfig::new(
        format!("http://127.0.0.1:{}", world.port)
            .parse()
            .expect("uri"),
    );
    let result = call_unary::<_, Empty, EmptyView>(
        &HttpTransport::h2c(),
        &config,
        Spec::client("/probe.v1.Probe/Ping", StreamType::Unary),
        Empty::default(),
        CallOptions::default(),
    )
    .await;
    let Err(failure) = result else {
        panic!("the call must fail");
    };
    world.reach = Some(reach_of(&failure));
}

#[then(expr = "the failure reach is {string}")]
fn then_reach(world: &mut FailureReachWorld, expected: String) {
    assert_eq!(world.reach.expect("no call made").as_str(), expected);
}

#[then("the failure is replayable")]
fn then_replayable(world: &mut FailureReachWorld) {
    assert!(Reach::is_replayable(world.reach.expect("no call made")));
}

#[then("the failure is not replayable")]
fn then_not_replayable(world: &mut FailureReachWorld) {
    assert!(!Reach::is_replayable(world.reach.expect("no call made")));
}

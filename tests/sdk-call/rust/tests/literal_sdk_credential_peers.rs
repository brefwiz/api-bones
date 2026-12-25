// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_credential_peers.feature` through the literal Rust
//! steps: the Layer 2 session client over a credential object that names its
//! peers, against servers that count connections and requests. Every
//! certificate is made when its scenario runs.

#[path = "support/mtls.rs"]
mod mtls;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use api_bones_sdk::Error;
use api_bones_sdk::call::CallEnv;
use api_bones_test_service_l2::{PinnedCredential, SessionClient};
use api_bones_transport::ClientPresentation;
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, given, then, when};
use http::HeaderMap;
use mtls::{Authority, Network};
use rcgen::ExtendedKeyUsagePurpose;

/// The credential headers of one request.
#[derive(Clone)]
struct Sent {
    authorization: Option<String>,
    relayed: Option<String>,
}

/// What reached one server.
#[derive(Default)]
struct Log {
    connections: AtomicUsize,
    requests: Mutex<Vec<Sent>>,
}

impl Log {
    fn requests<T>(&self, read: impl FnOnce(&[Sent]) -> T) -> T {
        read(&self.requests.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

type Server = mtls::Server<Arc<Log>>;

#[derive(Default, World)]
struct PeersWorld {
    network: Network<Arc<Log>>,
    /// The client identity every session of the scenario presents.
    presentation: Option<ClientPresentation>,
    held: BTreeMap<String, PinnedCredential>,
    /// The session the last credential opened.
    session: Option<SessionClient>,
    /// What the last `WhoAmI` through the SDK was answered.
    answer: Option<Result<String, Error>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(PeersWorld, refusals);

impl std::fmt::Debug for PeersWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeersWorld")
            .field("answer", &self.answer)
            .finish_non_exhaustive()
    }
}

impl PeersWorld {
    /// Gives the scenario's sessions a certificate of `authority`.
    fn admit(&mut self, authority: &str, trust: &str, peers: &[&str]) {
        let (leaf, key) = self.network.authority(authority).leaf(
            "caller",
            Vec::new(),
            ExtendedKeyUsagePurpose::ClientAuth,
        );
        let presentation = ClientPresentation::from_pem(
            self.network.authority(trust).cert.pem().as_bytes(),
            leaf.pem().as_bytes(),
            key.serialize_pem().into_bytes(),
            peers,
        )
        .expect("a usable client identity");
        self.presentation = Some(presentation);
    }

    async fn serve(&mut self, name: String, issuer: &str, id: Option<&str>) {
        let log: Arc<Log> = Arc::default();
        let (counted, seen) = (Arc::clone(&log), Arc::clone(&log));
        let server = Server::serve(
            &name,
            self.network.authority(issuer),
            self.network.authority("callers"),
            id,
            log,
            move || {
                counted.connections.fetch_add(1, Ordering::SeqCst);
            },
            move |_leaf| {
                let log = Arc::clone(&seen);
                move |headers: &HeaderMap| {
                    // Every value of a header, so a repeated one never
                    // compares equal to one.
                    let every = |name: &str| {
                        let values: Vec<_> = headers
                            .get_all(name)
                            .iter()
                            .filter_map(|value| value.to_str().ok())
                            .collect();
                        (!values.is_empty()).then(|| values.join(", "))
                    };
                    log.requests
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(Sent {
                            authorization: every("authorization"),
                            relayed: every("brefwiz-relayed-credential"),
                        });
                }
            },
        )
        .await;
        self.network.servers.insert(name, server);
    }

    /// Holds the pinned credential object of `subject`, as a session client
    /// hands it out.
    fn hold(&mut self, subject: String, org: String, peers: Vec<String>) {
        let maker = SessionClient::new("http://127.0.0.1:9", CallEnv::anonymous())
            .expect("the client opens");
        let held = maker.hold_pinned_credential(subject.clone(), org, peers);
        let own = subject.split('+').next().unwrap_or_default().to_owned();
        self.held.insert(own, held);
    }

    fn held(&self, subject: &str) -> &PinnedCredential {
        self.held
            .get(subject)
            .unwrap_or_else(|| panic!("the caller holds no credential of {subject:?}"))
    }

    /// Asks over the open session and keeps the answer.
    async fn ask(&mut self) {
        let session = self.session.as_ref().expect("a session is open");
        self.answer = Some(session.who_am_i().await);
    }
}

#[given(expr = "the peer authorities {string} and {string}")]
fn the_authorities(world: &mut PeersWorld, first: String, second: String) {
    for name in [first, second] {
        let authority = Authority::new(&name);
        world.network.authorities.insert(name, authority);
    }
}

#[given(expr = "the peer session holds a certificate of {string} and trusts {string}")]
fn holds_a_certificate(world: &mut PeersWorld, authority: String, trust: String) {
    world.admit(&authority, &trust, &[]);
}

#[given(
    expr = "the peer session holds a certificate of {string}, trusts {string} and expects {string}"
)]
fn holds_a_certificate_expecting(
    world: &mut PeersWorld,
    authority: String,
    trust: String,
    peer: String,
) {
    world.admit(&authority, &trust, &[&peer]);
}

#[given("the peer session holds no certificate")]
fn holds_no_certificate(world: &mut PeersWorld) {
    world.presentation = None;
}

#[given(expr = "the peer server {string} of {string} identified as {string}")]
async fn the_identified_server(world: &mut PeersWorld, name: String, issuer: String, id: String) {
    world.serve(name, &issuer, Some(&id)).await;
}

#[given(expr = "the peer server {string} of {string} named by its address alone")]
async fn the_address_server(world: &mut PeersWorld, name: String, issuer: String) {
    world.serve(name, &issuer, None).await;
}

#[given(expr = "the pinned credential of {string} in {string} names {string}")]
fn names_a_peer(world: &mut PeersWorld, subject: String, org: String, peer: String) {
    world.hold(subject, org, vec![peer]);
}

#[given(expr = "the pinned credential of {string} in {string} names no SPIFFE ID")]
fn names_no_peer(world: &mut PeersWorld, subject: String, org: String) {
    world.hold(subject, org, Vec::new());
}

#[given(
    expr = "the pinned credential of {string} in {string} names {string} and relays the credential of {string}"
)]
fn names_a_peer_relaying(
    world: &mut PeersWorld,
    subject: String,
    org: String,
    peer: String,
    other: String,
) {
    world.hold(format!("{subject}+{other}"), org, vec![peer]);
}

#[given(
    expr = "the pinned credential of {string} in {string} names {string} and relays the credential of {string} with no authorization of its own"
)]
fn names_a_peer_relaying_alone(
    world: &mut PeersWorld,
    subject: String,
    org: String,
    peer: String,
    other: String,
) {
    world.hold(format!("+{other}"), org, vec![peer]);
    let held = world.held.remove("").expect("just held");
    world.held.insert(subject, held);
}

#[when(
    expr = "a session over the pinned credential of {string} asks {string} who the caller is through the SDK"
)]
async fn asks(world: &mut PeersWorld, subject: String, server: String) {
    let base = format!("https://{}", world.network.server(&server).authority);
    let env = CallEnv::new(world.held(&subject).clone());
    let env = if let Some(presentation) = world.presentation.clone() {
        env.presenting(presentation)
    } else {
        env
    };
    match SessionClient::new(&base, env) {
        Err(error) => world.answer = Some(Err(error)),
        Ok(client) => {
            world.answer = Some(SessionClient::who_am_i(&client).await);
            world.session = Some(client);
        }
    }
}

#[when(expr = "the pinned credential of {string} is repinned to {string}")]
fn repins(world: &mut PeersWorld, subject: String, peer: String) {
    world.held(&subject).repin(vec![peer]);
}

#[when(expr = "the session over the pinned credential of {string} asks again through the SDK")]
async fn asks_again(world: &mut PeersWorld, subject: String) {
    assert!(world.held.contains_key(&subject), "{subject} holds none");
    world.ask().await;
}

#[then(expr = "the pinned session is answered by {string}")]
fn is_answered(world: &mut PeersWorld, server: String) {
    match &world.answer {
        Some(Ok(session)) => assert_eq!(session, &server),
        other => panic!("the session was not answered: {other:?}"),
    }
}

#[then(expr = "the pinned session is refused with {string}")]
fn is_refused_with(world: &mut PeersWorld, code: String) {
    match &world.answer {
        Some(Err(error)) => assert_eq!(error.code, code, "{error:?}"),
        other => panic!("the session was not refused: {other:?}"),
    }
}

#[then(regex = r#"^the peer server "([^"]*)" saw (\d+) requests?$"#)]
fn saw_requests(world: &mut PeersWorld, server: String, count: usize) {
    assert_eq!(
        world.network.server(&server).log.requests(<[_]>::len),
        count
    );
}

#[then(expr = "the peer server {string} accepted {int} connection(s)")]
fn accepted(world: &mut PeersWorld, server: String, count: usize) {
    let log = &world.network.server(&server).log;
    assert_eq!(log.connections.load(Ordering::SeqCst), count);
}

#[then(
    expr = "the peer server {string} saw the bearer of {string} in {string} on its last request"
)]
fn saw_the_bearer(world: &mut PeersWorld, server: String, subject: String, org: String) {
    let last = world
        .network
        .server(&server)
        .log
        .requests(|requests| requests.last().cloned())
        .and_then(|sent| sent.authorization);
    assert_eq!(last, Some(format!("Bearer bones:{subject}:{org}:0")));
}

#[then(
    expr = "the peer server {string} saw the relayed credential of {string} in {string} on its last request"
)]
fn saw_the_relayed(world: &mut PeersWorld, server: String, other: String, org: String) {
    let last = world
        .network
        .server(&server)
        .log
        .requests(|requests| requests.last().cloned())
        .and_then(|sent| sent.relayed);
    assert_eq!(last, Some(format!("bones:{other}:{org}:0")));
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_credential_peers.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<PeersWorld>(features)
    .await;
}

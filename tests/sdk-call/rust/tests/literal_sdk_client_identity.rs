// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_client_identity.feature` through the literal Rust
//! steps: the Layer 2 session client over an env that presents the caller's
//! certificate, against servers that require one. Every certificate is
//! made when its scenario runs.

#[path = "support/mtls.rs"]
mod mtls;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_sdk::Error;
use api_bones_sdk::call::CallEnv;
use api_bones_test_service_l2::SessionClient;
use api_bones_transport::ClientPresentation;
use brefwiz_cucumber_steps::TwoPass;
use connectrpc::ConnectError;
use cucumber::{World, given, then, when};
use http::HeaderMap;
use mtls::{Authority, Network};
use rcgen::{ExtendedKeyUsagePurpose, KeyPair};

/// What one request reached a server with.
struct Seen {
    leaf: Vec<u8>,
    credential_header: bool,
}

/// What a server counted: its TCP connections and the requests on them.
#[derive(Default)]
struct Log {
    connections: AtomicUsize,
    requests: Mutex<Vec<Seen>>,
}

type Server = mtls::Server<Arc<Log>>;

impl Server {
    fn seen<T>(&self, read: impl FnOnce(&[Seen]) -> T) -> T {
        read(
            &self
                .log
                .requests
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

/// One session of a caller: what presents their certificate, or why there is
/// none.
struct Caller {
    session: Result<ClientPresentation, ConnectError>,
    leaf: Vec<u8>,
    trust: String,
    key: String,
}

#[derive(Default, World)]
struct IdentityWorld {
    network: Network<Arc<Log>>,
    callers: BTreeMap<String, Caller>,
    /// What the last `WhoAmI` through the SDK was answered.
    answer: Option<Result<String, Error>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(IdentityWorld, refusals);

impl std::fmt::Debug for IdentityWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityWorld").finish_non_exhaustive()
    }
}

/// What the caller makes of one session.
struct Holds<'a> {
    authority: &'a str,
    trust: Option<&'a str>,
    peers: &'a [&'a str],
    own_key: bool,
}

impl IdentityWorld {
    fn caller(&self, name: &str) -> &Caller {
        self.callers
            .get(name)
            .unwrap_or_else(|| panic!("{name} holds no certificate"))
    }

    /// Opens a session of `name` over a new certificate, as `holds` says.
    fn admit(&mut self, name: &str, holds: &Holds<'_>) {
        let (leaf, key) = self.network.authority(holds.authority).leaf(
            name,
            Vec::new(),
            ExtendedKeyUsagePurpose::ClientAuth,
        );
        let trust = holds.trust.map_or_else(String::new, |trust| {
            self.network.authority(trust).cert.pem()
        });
        let key = if holds.own_key {
            key.serialize_pem()
        } else {
            KeyPair::generate().expect("another key").serialize_pem()
        };
        let session = ClientPresentation::from_pem(
            trust.as_bytes(),
            leaf.pem().as_bytes(),
            key.clone().into_bytes(),
            holds.peers,
        );
        let caller = Caller {
            session,
            leaf: leaf.der().to_vec(),
            trust: holds.trust.unwrap_or_default().to_owned(),
            key,
        };
        self.callers.insert(name.to_owned(), caller);
    }

    async fn serve(&mut self, name: String, issuer: &str, callers: &str, id: Option<&str>) {
        let counted: Arc<Log> = Arc::default();
        let accepting = Arc::clone(&counted);
        let log = Arc::clone(&counted);
        let server = Server::serve(
            &name,
            self.network.authority(issuer),
            self.network.authority(callers),
            id,
            counted,
            move || {
                accepting.connections.fetch_add(1, Ordering::SeqCst);
            },
            move |leaf| {
                let log = Arc::clone(&log);
                move |headers: &HeaderMap| {
                    log.requests
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(Seen {
                            leaf: leaf.clone(),
                            credential_header: headers.contains_key(http::header::AUTHORIZATION)
                                || headers.contains_key(http::header::COOKIE),
                        });
                }
            },
        )
        .await;
        self.network.servers.insert(name, server);
    }
}

#[given(expr = "the authorities {string}, {string} and {string}")]
async fn the_authorities(world: &mut IdentityWorld, first: String, second: String, third: String) {
    for name in [first, second, third] {
        let authority = Authority::new(&name);
        world.network.authorities.insert(name, authority);
    }
}

#[given(expr = "the server {string} of {string} requires a client certificate of {string}")]
async fn the_server(world: &mut IdentityWorld, name: String, issuer: String, callers: String) {
    world.serve(name, &issuer, &callers, None).await;
}

#[given(
    expr = "the server {string} of {string} identified as {string} requires a client certificate of {string}"
)]
async fn the_identified_server(
    world: &mut IdentityWorld,
    name: String,
    issuer: String,
    id: String,
    callers: String,
) {
    world.serve(name, &issuer, &callers, Some(&id)).await;
}

#[given(expr = "the caller {string} holds a certificate of {string} and trusts {string}")]
#[given(
    expr = "the caller {string} holds a certificate of {string}, trusts {string} and expects an empty set of SPIFFE IDs"
)]
async fn holds(world: &mut IdentityWorld, name: String, authority: String, trust: String) {
    world.admit(
        &name,
        &Holds {
            authority: &authority,
            trust: Some(&trust),
            peers: &[],
            own_key: true,
        },
    );
}

#[given(
    expr = "the caller {string} holds a certificate of {string}, trusts {string} and expects {string}"
)]
async fn holds_expecting(
    world: &mut IdentityWorld,
    name: String,
    authority: String,
    trust: String,
    peer: String,
) {
    world.admit(
        &name,
        &Holds {
            authority: &authority,
            trust: Some(&trust),
            peers: &[&peer],
            own_key: true,
        },
    );
}

#[given(
    expr = "the caller {string} holds a certificate of {string}, trusts {string} and expects {string} or {string}"
)]
async fn holds_expecting_either(
    world: &mut IdentityWorld,
    name: String,
    authority: String,
    trust: String,
    first: String,
    second: String,
) {
    world.admit(
        &name,
        &Holds {
            authority: &authority,
            trust: Some(&trust),
            peers: &[&first, &second],
            own_key: true,
        },
    );
}

#[given(
    expr = "the caller {string} holds a certificate of {string} with the key of another and trusts {string}"
)]
async fn holds_another_key(
    world: &mut IdentityWorld,
    name: String,
    authority: String,
    trust: String,
) {
    world.admit(
        &name,
        &Holds {
            authority: &authority,
            trust: Some(&trust),
            peers: &[],
            own_key: false,
        },
    );
}

#[given(expr = "the caller {string} holds a certificate of {string} and trusts no authority")]
async fn holds_trusting_none(world: &mut IdentityWorld, name: String, authority: String) {
    world.admit(
        &name,
        &Holds {
            authority: &authority,
            trust: None,
            peers: &[],
            own_key: true,
        },
    );
}

/// An env presenting `presentation` whose source also offers credential
/// headers, which a call presenting a certificate never sends.
fn offering_credentials(presentation: ClientPresentation) -> CallEnv {
    CallEnv::new(|_: CredentialAsk| async {
        Ok(Credential {
            identity: Identity {
                subject: "someone".to_owned(),
                ..Identity::default()
            },
            headers: vec![
                ("authorization".to_owned(), b"Bearer of-someone".to_vec()),
                ("cookie".to_owned(), b"bw_session=of-someone".to_vec()),
            ],
        })
    })
    .presenting(presentation)
}

#[when(expr = "{string} asks {string} who they are through the SDK")]
async fn asks(world: &mut IdentityWorld, caller: String, server: String) {
    ask(world, "https", &caller, &server).await;
}

#[when(expr = "{string} asks {string} over plain HTTP who they are through the SDK")]
async fn asks_in_the_clear(world: &mut IdentityWorld, caller: String, server: String) {
    ask(world, "http", &caller, &server).await;
}

/// `caller` asks `server` over `scheme` who they are, and the world keeps the
/// answer.
async fn ask(world: &mut IdentityWorld, scheme: &str, caller: &str, server: &str) {
    let base = format!("{scheme}://{}", world.network.server(server).authority);
    let answer = match world.caller(caller).session.clone() {
        Err(error) => Err(error.into()),
        Ok(presentation) => match SessionClient::new(&base, offering_credentials(presentation)) {
            Err(error) => Err(error),
            Ok(client) => client.who_am_i().await,
        },
    };
    world.answer = Some(answer);
}

#[when(expr = "{string} opens a new session with a new certificate of {string}")]
async fn rotates(world: &mut IdentityWorld, name: String, authority: String) {
    let trust = world.caller(&name).trust.clone();
    world.admit(
        &name,
        &Holds {
            authority: &authority,
            trust: Some(&trust),
            peers: &[],
            own_key: true,
        },
    );
}

#[then(expr = "{string} is answered by {string}")]
async fn is_answered(world: &mut IdentityWorld, caller: String, server: String) {
    match &world.answer {
        Some(Ok(session)) => assert_eq!(session, &server),
        other => panic!("{caller} was not answered: {other:?}"),
    }
}

#[then(expr = "{string} is refused with {string}")]
async fn is_refused_with(world: &mut IdentityWorld, caller: String, code: String) {
    match &world.answer {
        Some(Err(error)) => assert_eq!(error.code, code, "{error:?}"),
        other => panic!("{caller} was not refused: {other:?}"),
    }
}

#[then(expr = "{string} is refused as invalid_argument")]
async fn is_refused_as_invalid(world: &mut IdentityWorld, caller: String) {
    match &world.answer {
        Some(Err(error)) => assert_eq!(error.connect_code.as_wire(), "invalid_argument"),
        other => panic!("{caller} was not refused: {other:?}"),
    }
}

#[then(expr = "the refusal given to {string} quotes no PEM text")]
async fn quotes_no_pem(world: &mut IdentityWorld, name: String) {
    let Some(Err(error)) = &world.answer else {
        panic!("{name} was not refused: {:?}", world.answer);
    };
    let said = format!("{error:?}");
    assert!(!said.contains("-----BEGIN"), "{said}");
    for line in world
        .caller(&name)
        .key
        .lines()
        .filter(|line| !line.starts_with('-'))
    {
        assert!(!said.contains(line), "the refusal quotes the key");
    }
}

#[then(expr = "the server {string} saw the certificate of {string} on its last request")]
async fn saw_the_certificate(world: &mut IdentityWorld, server: String, caller: String) {
    let last = world
        .network
        .server(&server)
        .seen(|seen| seen.last().map(|request| request.leaf.clone()));
    assert_eq!(last.as_ref(), Some(&world.caller(&caller).leaf));
}

#[then(expr = "the server {string} saw no authorization or cookie header")]
async fn saw_no_credential_header(world: &mut IdentityWorld, server: String) {
    world.network.server(&server).seen(|seen| {
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|request| !request.credential_header));
    });
}

#[then(expr = "the server {string} saw {int} requests")]
async fn saw_requests(world: &mut IdentityWorld, server: String, count: usize) {
    assert_eq!(world.network.server(&server).seen(<[Seen]>::len), count);
}

#[then(expr = "the server {string} accepted {int} connection(s)")]
async fn accepted_connections(world: &mut IdentityWorld, server: String, count: usize) {
    let log = &world.network.server(&server).log;
    assert_eq!(log.connections.load(Ordering::SeqCst), count);
}

#[then(expr = "the server {string} saw {int} different certificates")]
async fn saw_certificates(world: &mut IdentityWorld, server: String, count: usize) {
    let leaves = world.network.server(&server).seen(|seen| {
        seen.iter()
            .map(|request| request.leaf.clone())
            .collect::<BTreeSet<_>>()
    });
    assert_eq!(leaves.len(), count);
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_client_identity.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<IdentityWorld>(features)
    .await;
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_client_identity.feature` through the literal Rust
//! steps: the Layer 2 session client over an env that presents the caller's
//! certificate, against servers that require one. Every certificate is
//! made when its scenario runs.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_sdk::Error;
use api_bones_sdk::call::CallEnv;
use api_bones_sdk_call_fixture::mutual::serve_named;
use api_bones_test_service_l2::SessionClient;
use api_bones_transport::ClientPresentation;
use brefwiz_cucumber_steps::TwoPass;
use connectrpc::ConnectError;
use connectrpc::rustls::crypto::aws_lc_rs::default_provider;
use connectrpc::rustls::pki_types::PrivatePkcs8KeyDer;
use connectrpc::rustls::server::WebPkiClientVerifier;
use connectrpc::rustls::{RootCertStore, ServerConfig};
use cucumber::{World, given, then, when};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose, SanType,
};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// A certificate authority of one scenario.
struct Authority {
    cert: Certificate,
    key: KeyPair,
}

impl Authority {
    fn new(name: &str) -> Self {
        let key = KeyPair::generate().expect("an authority key");
        let mut params = CertificateParams::new(Vec::new()).expect("authority params");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        params.distinguished_name.push(DnType::CommonName, name);
        let cert = params.self_signed(&key).expect("an authority");
        Self { cert, key }
    }

    /// A leaf of `usage` named `names`, and its key.
    fn leaf(
        &self,
        common_name: &str,
        names: Vec<SanType>,
        usage: ExtendedKeyUsagePurpose,
    ) -> (Certificate, KeyPair) {
        let key = KeyPair::generate().expect("a leaf key");
        let mut params = CertificateParams::new(Vec::new()).expect("leaf params");
        params
            .distinguished_name
            .push(DnType::CommonName, common_name);
        params.subject_alt_names = names;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![usage];
        let cert = params
            .signed_by(&key, &self.cert, &self.key)
            .expect("a leaf");
        (cert, key)
    }
}

/// What one request reached a server with.
struct Seen {
    leaf: Vec<u8>,
    credential_header: bool,
}

/// A server that requires a client certificate.
struct Server {
    authority: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    fn seen<T>(&self, read: impl FnOnce(&[Seen]) -> T) -> T {
        read(&self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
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
    authorities: BTreeMap<String, Authority>,
    servers: BTreeMap<String, Server>,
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

/// The address of the interface the default route leaves by: a certificate is
/// presented only to a destination that may be dialed, which loopback is not.
fn routable_ip() -> IpAddr {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").expect("a udp socket");
    probe
        .connect("192.0.2.1:9")
        .expect("a route to a public address");
    probe.local_addr().expect("a local address").ip()
}

/// What the caller makes of one session.
struct Holds<'a> {
    authority: &'a str,
    trust: Option<&'a str>,
    peers: &'a [&'a str],
    own_key: bool,
}

impl IdentityWorld {
    fn authority(&self, name: &str) -> &Authority {
        self.authorities
            .get(name)
            .unwrap_or_else(|| panic!("the contract names no authority {name:?}"))
    }

    fn server(&self, name: &str) -> &Server {
        self.servers
            .get(name)
            .unwrap_or_else(|| panic!("the contract names no server {name:?}"))
    }

    fn caller(&self, name: &str) -> &Caller {
        self.callers
            .get(name)
            .unwrap_or_else(|| panic!("{name} holds no certificate"))
    }

    /// Opens a session of `name` over a new certificate, as `holds` says.
    fn admit(&mut self, name: &str, holds: &Holds<'_>) {
        let (leaf, key) = self.authority(holds.authority).leaf(
            name,
            Vec::new(),
            ExtendedKeyUsagePurpose::ClientAuth,
        );
        let trust = holds
            .trust
            .map_or_else(String::new, |trust| self.authority(trust).cert.pem());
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
        let ip = routable_ip();
        let mut names = vec![SanType::IpAddress(ip)];
        if let Some(id) = id {
            names.push(SanType::URI(id.try_into().expect("an IA5 identity")));
        }
        let (leaf, key) =
            self.authority(issuer)
                .leaf(&name, names, ExtendedKeyUsagePurpose::ServerAuth);
        let mut roots = RootCertStore::empty();
        roots
            .add(self.authority(callers).cert.der().clone())
            .expect("a root");
        let provider = Arc::new(default_provider());
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
                .build()
                .expect("a client verifier");
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("protocol versions")
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![leaf.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .expect("a server config");
        config.alpn_protocols = vec![b"h2".to_vec()];
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind((ip, 0)).await.expect("binds");
        let authority = listener.local_addr().expect("an address").to_string();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let log = Arc::clone(&seen);
        let served = name.clone();
        let task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let (log, served) = (Arc::clone(&log), served.clone());
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let leaf = tls
                        .get_ref()
                        .1
                        .peer_certificates()
                        .and_then(<[_]>::first)
                        .map(|leaf| leaf.to_vec())
                        .expect("a handshake with a client certificate");
                    serve_named(tls, served, move |headers| {
                        log.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(Seen {
                                leaf: leaf.clone(),
                                credential_header: headers
                                    .contains_key(http::header::AUTHORIZATION)
                                    || headers.contains_key(http::header::COOKIE),
                            });
                    })
                    .await;
                });
            }
        });
        self.servers.insert(
            name,
            Server {
                authority,
                seen,
                task,
            },
        );
    }
}

#[given(expr = "the authorities {string}, {string} and {string}")]
async fn the_authorities(world: &mut IdentityWorld, first: String, second: String, third: String) {
    for name in [first, second, third] {
        let authority = Authority::new(&name);
        world.authorities.insert(name, authority);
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
    let base = format!("{scheme}://{}", world.server(server).authority);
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
        .server(&server)
        .seen(|seen| seen.last().map(|request| request.leaf.clone()));
    assert_eq!(last.as_ref(), Some(&world.caller(&caller).leaf));
}

#[then(expr = "the server {string} saw no authorization or cookie header")]
async fn saw_no_credential_header(world: &mut IdentityWorld, server: String) {
    world.server(&server).seen(|seen| {
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|request| !request.credential_header));
    });
}

#[then(expr = "the server {string} saw {int} requests")]
async fn saw_requests(world: &mut IdentityWorld, server: String, count: usize) {
    assert_eq!(world.server(&server).seen(<[Seen]>::len), count);
}

#[then(expr = "the server {string} saw {int} different certificates")]
async fn saw_certificates(world: &mut IdentityWorld, server: String, count: usize) {
    let leaves = world.server(&server).seen(|seen| {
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

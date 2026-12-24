// SPDX-License-Identifier: MIT
//! The ambient dial against a TLS peer in this process, over an in-process
//! SVID watch.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};

use api_bones::connect::error_info;
use bytes::Bytes;
use connectrpc::client::{ClientTransport as _, full_body};
use connectrpc::rustls::crypto::aws_lc_rs::default_provider;
use connectrpc::rustls::pki_types::PrivateKeyDer;
use connectrpc::rustls::server::WebPkiClientVerifier;
use connectrpc::rustls::{RootCertStore, ServerConfig};
use http::Uri;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, Ia5String, IsCa, KeyPair, KeyUsagePurpose,
    PKCS_ECDSA_P256_SHA256, PKCS_ECDSA_P384_SHA384, SanType, SignatureAlgorithm,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use super::*;
use crate::connector::{BoxFuture, Dial, Io};
use crate::socket::Socket;
use crate::{FLEET_CONNECT_BOUND, HttpTransport};

const OWN: &str = "spiffe://prod/svc/caller";
const NEXT: &str = "spiffe://prod/svc/caller-rotated";
const PEER: &str = "spiffe://prod/svc/origin";
const BOUND: Duration = Duration::from_secs(10);

/// A certificate authority generated for one test.
struct Pki {
    ca: Certificate,
    key: KeyPair,
}

impl Pki {
    fn new(algorithm: &'static SignatureAlgorithm) -> Self {
        let key = KeyPair::generate_for(algorithm).expect("ca key");
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let ca = params.self_signed(&key).expect("ca");
        Self { ca, key }
    }

    fn leaf(&self, uris: &[&str], is_ca: IsCa) -> (Certificate, KeyPair) {
        let key = KeyPair::generate().expect("leaf key");
        let mut params = CertificateParams::default();
        params.subject_alt_names = uris
            .iter()
            .map(|&uri| SanType::URI(Ia5String::try_from(uri).expect("ia5")))
            .collect();
        params.is_ca = is_ca;
        let leaf = params.signed_by(&key, &self.ca, &self.key).expect("leaf");
        (leaf, key)
    }

    fn svid(&self, id: &str) -> ValidatedSvid {
        let (leaf, key) = self.leaf(&[id], IsCa::NoCa);
        ValidatedSvid::from_pem(&leaf.pem(), &key.serialize_pem(), &self.ca.pem()).expect("svid")
    }
}

/// Admits every peer or none, and records the caller's own ID of each ask.
struct Recording {
    admit: bool,
    asked: Mutex<Vec<Option<String>>>,
}

impl Recording {
    fn answering(admit: bool) -> Arc<Self> {
        Arc::new(Self {
            admit,
            asked: Mutex::default(),
        })
    }

    fn asked(&self) -> Vec<Option<String>> {
        self.asked.lock().expect("asked").clone()
    }
}

impl PeerPolicy for Recording {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(BTreeSet::new())
    }

    fn admits(&self, own: Option<&str>, _presented: &str) -> Result<bool, Refusal> {
        self.asked
            .lock()
            .expect("asked")
            .push(own.map(str::to_owned));
        Ok(self.admit)
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        Ok(())
    }
}

/// The address of the interface the default route leaves by: a destination a
/// workload may be dialed at, unlike loopback.
fn routable_ip() -> IpAddr {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").expect("udp socket");
    probe
        .connect("192.0.2.1:9")
        .expect("a route to a public address");
    probe.local_addr().expect("local address").ip()
}

/// A peer for one connection, requiring a client certificate of `clients` and
/// answering with the leaf the client presented.
async fn serve(leaf: (Certificate, KeyPair), clients: &Pki) -> (Uri, JoinHandle<Option<Vec<u8>>>) {
    let (uri, listener, acceptor) = listening(leaf, clients).await;
    let served = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let stream = acceptor.accept(tcp).await.ok()?;
        let presented = stream.get_ref().1.peer_certificates()?;
        presented.first().map(|leaf| leaf.to_vec())
    });
    (uri, served)
}

/// A peer for one connection, answering each request on it and counting them.
async fn answering(leaf: (Certificate, KeyPair), clients: &Pki) -> (Uri, Arc<AtomicUsize>) {
    let (uri, listener, acceptor) = listening(leaf, clients).await;
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&requests);
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let stream = acceptor.accept(tcp).await.expect("tls");
        let mut connection = h2::server::handshake(stream).await.expect("h2");
        while let Some(Ok((_, mut respond))) = connection.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            respond
                .send_response(http::Response::new(()), true)
                .expect("response");
        }
    });
    (uri, requests)
}

/// A listener at a routable address, and the TLS it accepts with.
async fn listening(leaf: (Certificate, KeyPair), clients: &Pki) -> (Uri, TcpListener, TlsAcceptor) {
    let provider = Arc::new(default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(clients.ca.der().clone()).expect("client root");
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .expect("client verifier");
    let (certificate, key) = leaf;
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![certificate.der().clone()], key)
        .expect("server certificate");
    config.alpn_protocols = vec![b"h2".to_vec()];
    let ip = routable_ip();
    let listener = TcpListener::bind((ip, 0)).await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let uri = format!("https://{}", std::net::SocketAddr::new(ip, port));
    let acceptor = TlsAcceptor::from(Arc::new(config));
    (uri.parse().expect("uri"), listener, acceptor)
}

fn holding(watcher: &Arc<SvidWatcher>) -> Source {
    Source {
        socket: String::new(),
        watcher: OnceCell::new_with(Some(Arc::clone(watcher))),
        anchored: Mutex::default(),
        synced: Some(Instant::now()),
    }
}

fn watching(svid: ValidatedSvid) -> Source {
    holding(&Arc::new(SvidWatcher::from_static(svid)))
}

fn connector(source: Source, policy: Arc<dyn PeerPolicy>) -> Connector {
    let dialer = Dialer {
        source: Arc::new(source),
        policy,
        dialed: Arc::default(),
    };
    Connector::ambient(dialer, BOUND, BOUND)
}

fn code(error: &ConnectError) -> String {
    error_info(error).expect("a typed refusal").code.clone()
}

/// The refusal code of a dial from `source` to a peer serving `leaf`.
async fn refused(
    source: Source,
    admit: bool,
    leaf: (Certificate, KeyPair),
    clients: &Pki,
) -> String {
    let (uri, _served) = serve(leaf, clients).await;
    let connector = connector(source, Recording::answering(admit));
    let Err(error) = connector.connect(&uri).await else {
        panic!("the peer was accepted");
    };
    code(&error)
}

#[tokio::test]
async fn an_admitted_peer_is_connected_and_the_policy_is_told_the_svid_id() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let svid = pki.svid(OWN);
    let presented = svid.leaf_der.clone();
    let (uri, served) = serve(pki.leaf(&[PEER], IsCa::NoCa), &pki).await;
    let policy = Recording::answering(true);
    let connector = connector(watching(svid), policy.clone());
    // Held until the peer has read the handshake.
    let stream = connector.connect(&uri).await;
    assert!(stream.is_ok());
    assert_eq!(served.await.expect("served"), Some(presented));
    assert_eq!(policy.asked(), [Some(OWN.to_owned())]);
}

#[tokio::test]
async fn a_peer_the_policy_or_the_leaf_rule_refuses_is_not_connected() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    for (admit, uris) in [
        (false, vec![PEER]),
        (true, vec![PEER, "spiffe://prod/svc/other"]),
        (true, vec![]),
    ] {
        let leaf = pki.leaf(&uris, IsCa::NoCa);
        let got = refused(watching(pki.svid(OWN)), admit, leaf, &pki).await;
        assert_eq!(got, "PEER_IDENTITY_REFUSED", "{admit} {uris:?}");
    }
}

#[tokio::test]
async fn a_chain_the_bundle_does_not_prove_is_refused() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let other = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let ca_leaf = pki.leaf(&[PEER], IsCa::Ca(BasicConstraints::Unconstrained));
    for leaf in [ca_leaf, other.leaf(&[PEER], IsCa::NoCa)] {
        let got = refused(watching(pki.svid(OWN)), true, leaf, &pki).await;
        assert_eq!(got, "PEER_ANCHOR_REFUSED");
    }
    let p384 = Pki::new(&PKCS_ECDSA_P384_SHA384);
    let leaf = p384.leaf(&[PEER], IsCa::NoCa);
    let got = refused(watching(p384.svid(OWN)), true, leaf, &p384).await;
    assert_eq!(
        got, "PEER_ANCHOR_REFUSED",
        "a signature Node does not verify"
    );
}

#[tokio::test]
async fn an_svid_that_cannot_be_used_refuses_the_dial() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let (leaf, key) = pki.leaf(&[OWN], IsCa::NoCa);
    let no_bundle =
        ValidatedSvid::from_pem(&leaf.pem(), &key.serialize_pem(), "").expect("no bundle");
    let label = "PRIVATE KEY";
    let junk = format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n");
    let no_key = ValidatedSvid::from_pem(&leaf.pem(), &junk, &pki.ca.pem()).expect("no key");
    for (svid, expected) in [
        (no_bundle, "UNUSABLE_ANCHOR"),
        (no_key, "WORKLOAD_IDENTITY_UNAVAILABLE"),
    ] {
        let leaf = pki.leaf(&[PEER], IsCa::NoCa);
        assert_eq!(refused(watching(svid), true, leaf, &pki).await, expected);
    }
    assert_eq!(
        ServerAnchor::from_der_bundle(b"not a certificate").unwrap_err(),
        AnchorError::Malformed
    );
}

/// The DER of `count` roots of their own keys, back to back.
fn der_roots(count: usize) -> Vec<u8> {
    (0..count)
        .flat_map(|_| Pki::new(&PKCS_ECDSA_P256_SHA256).ca.der().to_vec())
        .collect()
}

#[tokio::test]
async fn an_identity_with_a_large_trust_bundle_connects() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let (leaf, key) = pki.leaf(&[OWN], IsCa::NoCa);
    let mut bundle: String = (0..82)
        .map(|_| Pki::new(&PKCS_ECDSA_P256_SHA256).ca.pem())
        .collect();
    bundle.push_str(&pki.ca.pem());
    let svid = ValidatedSvid::from_pem(&leaf.pem(), &key.serialize_pem(), &bundle).expect("svid");
    let presented = svid.leaf_der.clone();
    let (uri, served) = serve(pki.leaf(&[PEER], IsCa::NoCa), &pki).await;
    let connector = connector(watching(svid), Recording::answering(true));
    // Held until the peer has read the handshake.
    let stream = connector.connect(&uri).await;
    assert!(stream.is_ok());
    assert_eq!(served.await.expect("served"), Some(presented));
}

#[test]
fn a_der_bundle_is_held_to_the_bound_of_a_bundle() {
    let roots = der_roots(1024);
    assert_eq!(
        ServerAnchor::from_der_bundle(&roots).expect("bundle").len(),
        1024
    );
    let over = [roots, der_roots(1)].concat();
    assert_eq!(
        ServerAnchor::from_der_bundle(&over).unwrap_err(),
        AnchorError::TooLarge {
            found: 1025,
            limit: 1024,
            unit: "certificates"
        }
    );
}

#[test]
fn an_anchor_is_built_once_for_the_bytes_of_a_bundle() {
    let source = Source::at_for_test("");
    let (one, two) = (der_roots(1), der_roots(2));
    let first = source.anchor(&one).expect("anchor");
    assert!(Arc::ptr_eq(&first, &source.anchor(&one).expect("anchor")));
    assert_eq!(
        source.anchor(b"not a certificate").unwrap_err(),
        AnchorError::Malformed
    );
    assert!(Arc::ptr_eq(&first, &source.anchor(&one).expect("anchor")));
    let changed = source.anchor(&two).expect("anchor");
    assert_eq!((first.len(), changed.len()), (1, 2));
}

#[tokio::test]
async fn a_rotated_svid_is_presented_next_and_opens_a_new_pool() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let watcher = Arc::new(SvidWatcher::from_static(pki.svid(OWN)));
    let policy = Recording::answering(true);
    let ambient = Ambient::new(
        holding(&watcher),
        policy.clone(),
        (FLEET_CONNECT_BOUND, FLEET_CONNECT_BOUND),
        Lifecycle::Pinned,
    );
    let own = ambient.own_spiffe_id().await.expect("own id");
    assert_eq!(own, OWN);
    let first = ambient.pool();
    let first_dial = Arc::clone(&ambient.held.lock().expect("held").dialed);
    let dialer = Dialer {
        source: Arc::clone(&ambient.source),
        policy: policy.clone(),
        dialed: first_dial,
    };
    let connector = Connector::ambient(dialer, BOUND, BOUND);

    let (uri, served) = serve(pki.leaf(&[PEER], IsCa::NoCa), &pki).await;
    let stream = connector.connect(&uri).await;
    assert!(stream.is_ok());
    let before = served.await.expect("served");
    assert!(Arc::ptr_eq(&first, &ambient.pool()), "the same identity");

    let next = pki.svid(NEXT);
    let after = next.leaf_der.clone();
    watcher.replace_for_testing(next);
    let own = ambient.own_spiffe_id().await.expect("own id");
    assert_eq!(own, NEXT);
    let second = ambient.pool();
    assert!(!Arc::ptr_eq(&first, &second), "a new identity");
    assert!(Arc::ptr_eq(&second, &ambient.pool()));

    let (uri, served) = serve(pki.leaf(&[PEER], IsCa::NoCa), &pki).await;
    let stream = connector.connect(&uri).await;
    assert!(stream.is_ok());
    let presented = served.await.expect("served");
    assert_eq!(presented, Some(after));
    assert_ne!(presented, before);
    assert_eq!(
        policy.asked(),
        [Some(OWN.to_owned()), Some(NEXT.to_owned())]
    );
}

/// An SVID of `pki` whose leaf lives for `lifetime`, issued just now.
fn living(pki: &Pki, lifetime: Duration) -> ValidatedSvid {
    let key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::default();
    params.subject_alt_names = vec![SanType::URI(Ia5String::try_from(OWN).expect("ia5"))];
    let issued = SystemTime::now() - Duration::from_secs(5);
    params.not_before = issued.into();
    params.not_after = (issued + lifetime).into();
    let leaf = params.signed_by(&key, &pki.ca, &pki.key).expect("leaf");
    ValidatedSvid::from_pem(&leaf.pem(), &key.serialize_pem(), &pki.ca.pem()).expect("svid")
}

/// A live source holding a 100 s leaf, last synced `age` ago.
fn aged(pki: &Pki, age: Duration) -> Source {
    let mut source = watching(living(pki, Duration::from_secs(100)));
    source.synced = Some(Instant::now().checked_sub(age).expect("uptime"));
    source
}

/// A dial from `source` is refused and reaches nobody.
async fn assert_undialed(source: Source) {
    let ip = routable_ip();
    let listener = TcpListener::bind((ip, 0)).await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let uri: Uri = format!("https://{}", std::net::SocketAddr::new(ip, port))
        .parse()
        .expect("uri");
    let connector = connector(source, Recording::answering(true));
    let Err(error) = connector.connect(&uri).await else {
        panic!("connected without a current identity");
    };
    assert_eq!(code(&error), "WORKLOAD_IDENTITY_UNAVAILABLE");
    let dialed = tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
    assert!(dialed.is_err(), "a connection was made");
}

#[tokio::test]
async fn a_view_within_three_quarters_of_the_leaf_lifetime_dials() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let (uri, _served) = serve(pki.leaf(&[PEER], IsCa::NoCa), &pki).await;
    let source = aged(&pki, Duration::from_secs(74));
    let connector = connector(source, Recording::answering(true));
    assert!(connector.connect(&uri).await.is_ok());
}

#[tokio::test]
async fn a_view_past_three_quarters_of_the_leaf_lifetime_is_refused() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    assert_undialed(aged(&pki, Duration::from_secs(76))).await;
}

#[tokio::test]
async fn an_expired_identity_is_refused_however_current_the_view() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::default();
    params.subject_alt_names = vec![SanType::URI(Ia5String::try_from(OWN).expect("ia5"))];
    let now = SystemTime::now();
    params.not_before = (now - Duration::from_secs(3600)).into();
    params.not_after = (now - Duration::from_secs(1)).into();
    let leaf = params.signed_by(&key, &pki.ca, &pki.key).expect("leaf");
    let svid = ValidatedSvid::from_pem(&leaf.pem(), &key.serialize_pem(), &pki.ca.pem());
    assert_undialed(watching(svid.expect("svid"))).await;
}

/// Dials `to` whatever the request names: a fleet name resolves in a cluster
/// alone.
struct Redirected {
    to: Uri,
    dial: Connector,
}

impl Dial for Redirected {
    fn connect<'a>(
        &'a self,
        _uri: &'a Uri,
        socket: &'a Socket,
    ) -> BoxFuture<'a, Result<Io, ConnectError>> {
        Dial::connect(&self.dial, &self.to, socket)
    }
}

#[tokio::test]
async fn a_pooled_connection_carries_nothing_once_the_identity_expired() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let svid = living(&pki, Duration::from_secs(10));
    let not_after = svid.not_after.unix_timestamp();
    let (to, requests) = answering(pki.leaf(&[PEER], IsCa::NoCa), &pki).await;
    let policy = Recording::answering(true);
    let ambient = Ambient::new(
        watching(svid),
        policy.clone(),
        (FLEET_CONNECT_BOUND, FLEET_CONNECT_BOUND),
        Lifecycle::Pinned,
    );
    {
        let mut held = ambient.held.lock().expect("held");
        let dialer = Dialer {
            source: Arc::clone(&ambient.source),
            policy,
            dialed: Arc::clone(&held.dialed),
        };
        let dial = Connector::ambient(dialer, BOUND, BOUND);
        held.pool = Arc::new(Pool::new(Redirected { to, dial }, Lifecycle::Pinned));
    }
    let transport = HttpTransport::calling_through(ambient);
    let request = || {
        http::Request::post("https://origin.ns.svc/a.v1.B/C")
            .body(full_body(Bytes::new()))
            .expect("request")
    };

    let sent = transport.send(request()).await.expect("sent");
    assert_eq!(sent.status(), http::StatusCode::OK);
    while anchor::now_unix() < not_after {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let refused = transport.send(request()).await.map(|sent| sent.status());
    assert_eq!(
        code(&refused.expect_err("sent on an expired identity")),
        "WORKLOAD_IDENTITY_UNAVAILABLE"
    );
    assert_eq!(requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_static_view_is_refused_at_any_age() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let mut source = watching(pki.svid(OWN));
    source.synced = None;
    assert_undialed(source).await;
}

#[tokio::test]
async fn a_stale_view_names_no_workload() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let ambient = Ambient::new(
        aged(&pki, Duration::from_secs(76)),
        Recording::answering(true),
        (FLEET_CONNECT_BOUND, FLEET_CONNECT_BOUND),
        Lifecycle::Pinned,
    );
    let error = ambient.own_spiffe_id().await.expect_err("stale");
    assert_eq!(code(&error), "WORKLOAD_IDENTITY_UNAVAILABLE");
}

#[tokio::test]
async fn without_a_workload_api_nothing_is_dialed() {
    assert_undialed(Source::at("unix:///nonexistent/agent.sock".to_owned())).await;
}

#[tokio::test]
async fn a_destination_no_anchored_peer_is_at_is_refused() {
    let pki = Pki::new(&PKCS_ECDSA_P256_SHA256);
    let connector = connector(watching(pki.svid(OWN)), Recording::answering(true));
    for uri in ["https://127.0.0.1:1", "https://169.254.169.254"] {
        let Err(error) = connector.connect(&uri.parse().expect("uri")).await else {
            panic!("{uri} was dialed");
        };
        assert_eq!(code(&error), "PEER_DESTINATION_REFUSED", "{uri}");
    }
}

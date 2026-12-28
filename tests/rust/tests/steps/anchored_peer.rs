// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_anchored_peer.feature`.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones::connect::{Idempotency, PreconditionedTransport, SendsThrough};
use api_bones_batch::{Credential, CredentialAsk, CredentialFuture, CredentialSource, Identity};
use api_bones_contract_rust::{GetWidgetRequest, WidgetsServiceClient};
use api_bones_rt::Instant;
use api_bones_sdk::call::{Attempt, CallEnv};
use api_bones_transport::anchor::{AnchorError, ServerAnchor};
use api_bones_transport::identity::Refusal;
use api_bones_transport::{
    ClientIdentity, ClientPresentation, CookieJar, Deadline, HttpTransport, PeerPin, PeerPolicy,
};
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::client::{
    BoxFuture, CallOptions, ClientBody, ClientConfig, ClientTransport, full_body,
};
use connectrpc::rustls;
use cucumber::{given, then, when};
use futures_util::StreamExt as _;
use futures_util::future::join_all;
use http::Request;
use http_body_util::BodyExt as _;
use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, KeyIdMethod, KeyPair, KeyUsagePurpose, NameConstraints, SanType,
};

use super::ambient_peer::fleet_host;
use crate::world::{AnchoredCa, AnchoredPeer, AnchoredPeerWorld};

/// A call that has not finished by now never will.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

const CREDENTIALS: [&str; 4] = [
    "authorization",
    "cookie",
    "brefwiz-relayed-credential",
    "x-csrf-token",
];

/// The address of the interface the default route leaves by: a destination an
/// anchored peer may be dialed at, unlike loopback.
pub(super) fn routable_ip() -> IpAddr {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").expect("udp socket");
    probe
        .connect("192.0.2.1:9")
        .expect("a route to a public address");
    probe.local_addr().expect("local address").ip()
}

fn ca_named(
    subject: &str,
    validity: Option<(i32, i32)>,
    constraints: Option<NameConstraints>,
    path_len: Option<u8>,
) -> AnchoredCa {
    let key = KeyPair::generate().expect("ca key");
    let mut params = CertificateParams::new(Vec::new()).expect("ca params");
    params.is_ca = IsCa::Ca(path_len.map_or(
        BasicConstraints::Unconstrained,
        BasicConstraints::Constrained,
    ));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params.distinguished_name.push(DnType::CommonName, subject);
    if let Some((from, to)) = validity {
        params.not_before = rcgen::date_time_ymd(from, 1, 1);
        params.not_after = rcgen::date_time_ymd(to, 1, 1);
    }
    params.name_constraints = constraints;
    let cert = params.self_signed(&key).expect("ca");
    AnchoredCa { cert, key }
}

fn ca<'a>(world: &'a AnchoredPeerWorld, name: &str) -> &'a AnchoredCa {
    world
        .cas
        .get(name)
        .unwrap_or_else(|| panic!("the contract names no CA {name:?}"))
}

fn anchor_pem(world: &AnchoredPeerWorld, names: &str) -> String {
    names
        .split(',')
        .map(|name| ca(world, name.trim()).cert.pem())
        .collect()
}

fn acceptor(
    issuer: &AnchoredCa,
    names: Vec<SanType>,
    usages: Vec<ExtendedKeyUsagePurpose>,
) -> tokio_rustls::TlsAcceptor {
    let leaf_key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::new(Vec::new()).expect("leaf params");
    params.subject_alt_names = names;
    params.extended_key_usages = usages;
    let leaf = params
        .signed_by(&leaf_key, &issuer.cert, &issuer.key)
        .expect("leaf");
    serving(vec![leaf.der().clone()], &leaf_key)
}

/// A TLS server presenting `chain`, leaf first, under the leaf's `leaf_key`.
fn serving(
    chain: Vec<rustls::pki_types::CertificateDer<'static>>,
    leaf_key: &KeyPair,
) -> tokio_rustls::TlsAcceptor {
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(chain, key.into())
        .expect("server config");
    server.alpn_protocols = vec![b"h2".to_vec()];
    tokio_rustls::TlsAcceptor::from(Arc::new(server))
}

async fn start_peer(
    world: &mut AnchoredPeerWorld,
    peer: String,
    bind: &str,
    issuer: &str,
    names: Vec<SanType>,
    usages: Vec<ExtendedKeyUsagePurpose>,
) {
    let acceptor = acceptor(ca(world, issuer), names, usages);
    world
        .peers
        .insert(peer, AnchoredPeer::start(bind, acceptor).await);
}

fn peer<'a>(world: &'a AnchoredPeerWorld, name: &str) -> &'a AnchoredPeer {
    world
        .peers
        .get(name)
        .unwrap_or_else(|| panic!("the contract names no peer {name:?}"))
}

#[given(expr = "the CA {string}")]
fn given_ca(world: &mut AnchoredPeerWorld, name: String) {
    let made = ca_named(&name, None, None, None);
    world.cas.insert(name, made);
}

#[given(expr = "the CA {string} that expired in 2001")]
fn given_expired_ca(world: &mut AnchoredPeerWorld, name: String) {
    let made = ca_named(&name, Some((2000, 2001)), None, None);
    world.cas.insert(name, made);
}

#[given(
    expr = "the CA {string} that only vouches for addresses within the range 192.0.2.0 to 192.0.2.255"
)]
fn given_constrained_ca(world: &mut AnchoredPeerWorld, name: String) {
    let constraints = NameConstraints {
        permitted_subtrees: vec![GeneralSubtree::IpAddress(CidrSubnet::V4(
            [192, 0, 2, 0],
            [255, 255, 255, 0],
        ))],
        excluded_subtrees: Vec::new(),
    };
    let made = ca_named(&name, None, Some(constraints), None);
    world.cas.insert(name, made);
}

#[given(expr = "the CA {string} that allows {int} intermediate(s) below it")]
fn given_limited_ca(world: &mut AnchoredPeerWorld, name: String, intermediates: u8) {
    let made = ca_named(&name, None, None, Some(intermediates));
    world.cas.insert(name, made);
}

#[given(expr = "an intermediate CA {string} issued by the CA {string}")]
fn given_intermediate(world: &mut AnchoredPeerWorld, name: String, issuer: String) {
    issue_intermediate(world, name, &issuer, Vec::new());
}

#[given(expr = "an intermediate CA {string} naming {string} issued by the CA {string}")]
fn given_naming_intermediate(
    world: &mut AnchoredPeerWorld,
    name: String,
    spiffe_id: String,
    issuer: String,
) {
    let named = SanType::URI(spiffe_id.as_str().try_into().expect("uri name"));
    issue_intermediate(world, name, &issuer, vec![named]);
}

/// An intermediate authority under `issuer` whose certificate holds `names`.
fn issue_intermediate(
    world: &mut AnchoredPeerWorld,
    name: String,
    issuer: &str,
    names: Vec<SanType>,
) {
    let key = KeyPair::generate().expect("key");
    let subject = name.clone();
    sign_intermediate(world, name, &subject, key, issuer, names);
}

/// Certifies `key` under `issuer` as an authority named `subject`.
fn sign_intermediate(
    world: &mut AnchoredPeerWorld,
    name: String,
    subject: &str,
    key: KeyPair,
    issuer: &str,
    names: Vec<SanType>,
) {
    let mut params = CertificateParams::new(Vec::new()).expect("params");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params.subject_alt_names = names;
    params.distinguished_name.push(DnType::CommonName, subject);
    let issuer = ca(world, issuer);
    let cert = params
        .signed_by(&key, &issuer.cert, &issuer.key)
        .expect("intermediate");
    world.cas.insert(name, AnchoredCa { cert, key });
}

#[given(
    expr = "an intermediate CA {string} holding the name and key of the CA {string}, issued by the CA {string}"
)]
fn given_reissued_intermediate(
    world: &mut AnchoredPeerWorld,
    name: String,
    of: String,
    issuer: String,
) {
    let key = KeyPair::from_pem(&ca(world, &of).key.serialize_pem()).expect("key");
    sign_intermediate(world, name, &of, key, &issuer, Vec::new());
}

#[given(expr = "a CA {string} that only carries the subject name of the CA {string}")]
fn given_decoy(world: &mut AnchoredPeerWorld, name: String, named: String) {
    // The same subject name as `named`, under a key of its own.
    let made = ca_named(&named, None, None, None);
    world.cas.insert(name, made);
}

#[given(
    expr = "a peer {string} presenting a certificate for its address issued by the CA {string}"
)]
async fn given_peer(world: &mut AnchoredPeerWorld, name: String, issuer: String) {
    let ip = routable_ip();
    start_peer(
        world,
        name,
        &ip.to_string(),
        &issuer,
        vec![SanType::IpAddress(ip)],
        Vec::new(),
    )
    .await;
}

#[given(
    expr = "a peer {string} presenting a certificate for its address and the SPIFFE ID {string} issued by the CA {string}"
)]
async fn given_spiffe_peer(
    world: &mut AnchoredPeerWorld,
    name: String,
    spiffe_id: String,
    issuer: String,
) {
    let ip = routable_ip();
    let names = vec![
        SanType::IpAddress(ip),
        SanType::URI(spiffe_id.as_str().try_into().expect("uri name")),
    ];
    start_peer(world, name, &ip.to_string(), &issuer, names, Vec::new()).await;
}

#[given(
    expr = "a peer {string} presenting a certificate for the DNS name {string} issued by the CA {string}"
)]
async fn given_dns_peer(world: &mut AnchoredPeerWorld, name: String, dns: String, issuer: String) {
    let ip = routable_ip();
    let names = vec![SanType::DnsName(dns.as_str().try_into().expect("dns name"))];
    start_peer(world, name, &ip.to_string(), &issuer, names, Vec::new()).await;
}

#[given(
    expr = "a peer {string} presenting a certificate for any usage but not server authentication issued by the CA {string}"
)]
async fn given_any_usage_peer(world: &mut AnchoredPeerWorld, name: String, issuer: String) {
    let ip = routable_ip();
    start_peer(
        world,
        name,
        &ip.to_string(),
        &issuer,
        vec![SanType::IpAddress(ip)],
        vec![ExtendedKeyUsagePurpose::Any],
    )
    .await;
}

#[given(
    expr = "a peer {string} on loopback presenting a certificate for 127.0.0.1 issued by the CA {string}"
)]
async fn given_loopback_peer(world: &mut AnchoredPeerWorld, name: String, issuer: String) {
    let ip: IpAddr = "127.0.0.1".parse().expect("ip");
    start_peer(
        world,
        name,
        "127.0.0.1",
        &issuer,
        vec![SanType::IpAddress(ip)],
        Vec::new(),
    )
    .await;
}

#[given(expr = "the peer {string} closes each connection after one call")]
fn given_closing_peer(world: &mut AnchoredPeerWorld, name: String) {
    peer(world, &name)
        .log
        .close_after_call
        .store(true, Ordering::SeqCst);
}

#[given(expr = "an HTTP transport on the server anchor of the CAs {string}")]
fn given_anchor(world: &mut AnchoredPeerWorld, names: String) {
    world.transport = Some(HttpTransport::anchored(
        &ServerAnchor::from_pem(anchor_pem(world, &names).as_bytes())
            .expect("the contract names CAs that make an anchor"),
    ));
}

#[given(expr = "the client identity {string}")]
fn given_client_identity(world: &mut AnchoredPeerWorld, name: String) {
    let key = KeyPair::generate().expect("key");
    let mut params = CertificateParams::new(Vec::new()).expect("params");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let cert = params.self_signed(&key).expect("certificate");
    let identity = ClientIdentity::from_pem(cert.pem().as_bytes(), key.serialize_pem().as_bytes())
        .expect("identity");
    world.identities.insert(name, identity);
}

fn identity<'a>(world: &'a AnchoredPeerWorld, name: &str) -> &'a ClientIdentity {
    world
        .identities
        .get(name)
        .unwrap_or_else(|| panic!("the contract names no client identity {name:?}"))
}

fn server_anchor(world: &AnchoredPeerWorld, names: &str) -> ServerAnchor {
    ServerAnchor::from_pem(anchor_pem(world, names).as_bytes())
        .expect("the contract names CAs that make an anchor")
}

#[given(
    expr = "an HTTP transport presenting the client identity {string} to the server anchor of the CAs {string}"
)]
fn given_presenting_transport(world: &mut AnchoredPeerWorld, name: String, cas: String) {
    world.transport = Some(HttpTransport::presenting(
        &server_anchor(world, &cas),
        identity(world, &name),
    ));
}

/// A peer policy answering what the scenario states.
struct StatedPolicy {
    accepted: BTreeSet<String>,
    chain: Result<(), Refusal>,
    asked: Arc<AtomicUsize>,
}

impl PeerPolicy for StatedPolicy {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Ok(self.accepted.clone())
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        self.chain
    }
}

fn policy(
    world: &AnchoredPeerWorld,
    accepted: Option<String>,
    chain: Result<(), Refusal>,
) -> Arc<StatedPolicy> {
    Arc::new(StatedPolicy {
        accepted: accepted.into_iter().collect(),
        chain,
        asked: Arc::clone(&world.policy_asked),
    })
}

#[given(
    expr = "a peer {string} presenting a certificate for its address and the two SPIFFE IDs {string} and {string} issued by the CA {string}"
)]
async fn given_two_spiffe_peer(
    world: &mut AnchoredPeerWorld,
    name: String,
    first: String,
    second: String,
    issuer: String,
) {
    let ip = routable_ip();
    let names = vec![
        SanType::IpAddress(ip),
        SanType::URI(first.as_str().try_into().expect("uri name")),
        SanType::URI(second.as_str().try_into().expect("uri name")),
    ];
    start_peer(world, name, &ip.to_string(), &issuer, names, Vec::new()).await;
}

/// A peer policy admitting by prefix, naming no closed set.
struct PrefixPolicy {
    prefix: String,
    asked: Arc<AtomicUsize>,
}

impl PeerPolicy for PrefixPolicy {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(BTreeSet::new())
    }

    fn admits(&self, _own: Option<&str>, presented: &str) -> Result<bool, Refusal> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Ok(presented.starts_with(&self.prefix))
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        Ok(())
    }
}

#[given(
    expr = "an HTTP transport on the server anchor of the CAs {string} with a peer policy admitting SPIFFE IDs under {string}"
)]
fn given_predicate_policed(world: &mut AnchoredPeerWorld, cas: String, prefix: String) {
    let rule = Arc::new(PrefixPolicy {
        prefix,
        asked: Arc::clone(&world.policy_asked),
    });
    world.transport = Some(HttpTransport::anchored_with(
        &server_anchor(world, &cas),
        rule,
    ));
}

#[given(
    expr = "an HTTP transport on the server anchor of the CAs {string} with a peer policy accepting {string}"
)]
fn given_policed(world: &mut AnchoredPeerWorld, cas: String, accepted: String) {
    let stated = policy(world, Some(accepted), Ok(()));
    world.transport = Some(HttpTransport::anchored_with(
        &server_anchor(world, &cas),
        stated,
    ));
}

#[given(
    expr = "an HTTP transport on the server anchor of the CAs {string} with a peer policy accepting no SPIFFE ID"
)]
fn given_policed_empty(world: &mut AnchoredPeerWorld, cas: String) {
    let stated = policy(world, None, Ok(()));
    world.transport = Some(HttpTransport::anchored_with(
        &server_anchor(world, &cas),
        stated,
    ));
}

#[given(
    expr = "an HTTP transport on the server anchor of the CAs {string} with a peer policy accepting {string} that refuses the chain"
)]
fn given_policed_chain_refusal(world: &mut AnchoredPeerWorld, cas: String, accepted: String) {
    let stated = policy(world, Some(accepted), Err(Refusal::UnusableAnchor));
    world.transport = Some(HttpTransport::anchored_with(
        &server_anchor(world, &cas),
        stated,
    ));
}

#[given(
    expr = "an HTTP transport on the server anchor of the CAs {string} with a peer policy accepting {string} that refuses the chain because {string}"
)]
fn given_policed_chain_refusal_because(
    world: &mut AnchoredPeerWorld,
    cas: String,
    accepted: String,
    detail: String,
) {
    // A refusal's detail is static text; a scenario states it once.
    let detail: &'static str = detail.leak();
    let stated = policy(
        world,
        Some(accepted),
        Err(Refusal::PeerChainRefused(detail)),
    );
    world.transport = Some(HttpTransport::anchored_with(
        &server_anchor(world, &cas),
        stated,
    ));
}

#[given(
    expr = "an HTTP transport presenting the client identity {string} to the server anchor of the CAs {string} with a peer policy accepting {string}"
)]
fn given_policed_presenting(
    world: &mut AnchoredPeerWorld,
    name: String,
    cas: String,
    accepted: String,
) {
    let stated = policy(world, Some(accepted), Ok(()));
    world.transport = Some(HttpTransport::presenting_with(
        &server_anchor(world, &cas),
        identity(world, &name),
        stated,
    ));
}

/// An intermediate named `X` under the key identifier `K`, claiming `scope`.
fn scoped_intermediate(scope: &str) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::new()).expect("params");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params.distinguished_name.push(DnType::CommonName, "X");
    params.subject_alt_names = vec![SanType::URI(scope.try_into().expect("uri name"))];
    params.key_identifier_method = KeyIdMethod::PreSpecified(b"K".to_vec());
    params.use_authority_key_identifier_extension = true;
    params
}

const ISSUING_SCOPE: &str = "spiffe://td/o/A";
const DECOY_SCOPE: &str = "spiffe://td/o/B";

#[given(
    expr = "a peer {string} presenting the SPIFFE ID {string} with a decoy of its issuing intermediate, issued under the CA {string}"
)]
async fn given_decoyed_peer(
    world: &mut AnchoredPeerWorld,
    name: String,
    spiffe_id: String,
    issuer: String,
) {
    let issuer = ca(world, &issuer);
    let issuing_key = KeyPair::generate().expect("key");
    let issuing = scoped_intermediate(ISSUING_SCOPE)
        .signed_by(&issuing_key, &issuer.cert, &issuer.key)
        .expect("intermediate");
    let mut decoy = scoped_intermediate(DECOY_SCOPE);
    decoy.not_after = rcgen::date_time_ymd(2001, 1, 1);
    let decoy = decoy
        .self_signed(&KeyPair::generate().expect("key"))
        .expect("decoy");
    let ip = routable_ip();
    let leaf_key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::new(Vec::new()).expect("leaf params");
    params.subject_alt_names = vec![
        SanType::IpAddress(ip),
        SanType::URI(spiffe_id.as_str().try_into().expect("uri name")),
    ];
    params.use_authority_key_identifier_extension = true;
    let leaf = params
        .signed_by(&leaf_key, &issuing, &issuing_key)
        .expect("leaf");
    let chain = vec![
        leaf.der().clone(),
        decoy.der().clone(),
        issuing.der().clone(),
    ];
    world.decoyed = Some([issuing.der().to_vec(), decoy.der().to_vec()]);
    let peer = AnchoredPeer::start(&ip.to_string(), serving(chain, &leaf_key)).await;
    world.peers.insert(name, peer);
}

/// A rule of scope: the leaf's `id` lies within what the CA above it claims.
struct ScopeRule {
    id: String,
    scopes: [(Vec<u8>, &'static str); 2],
    shown: Arc<Mutex<Vec<Vec<Vec<u8>>>>>,
}

impl PeerPolicy for ScopeRule {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(BTreeSet::from([self.id.clone()]))
    }

    fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal> {
        self.shown.lock().expect("chains").push(chain.to_vec());
        let covered = self.scopes.iter().any(|(der, scope)| {
            chain.get(1) == Some(der) && self.id.starts_with(&format!("{scope}/"))
        });
        if covered {
            Ok(())
        } else {
            Err(Refusal::PeerIdentityRefused)
        }
    }
}

#[given(
    expr = "an HTTP transport on the server anchor of the CAs {string} with a peer policy holding {string} to its issuer's scope"
)]
fn given_scope_policed(world: &mut AnchoredPeerWorld, cas: String, id: String) {
    let [issuing, decoy] = world.decoyed.clone().expect("a decoyed peer");
    let rule = Arc::new(ScopeRule {
        id,
        scopes: [(issuing, ISSUING_SCOPE), (decoy, DECOY_SCOPE)],
        shown: Arc::clone(&world.policy_chains),
    });
    world.transport = Some(HttpTransport::anchored_with(
        &server_anchor(world, &cas),
        rule,
    ));
}

#[then("the peer policy was shown the issuing intermediate and no decoy")]
fn then_shown_no_decoy(world: &mut AnchoredPeerWorld) {
    let [issuing, decoy] = world.decoyed.clone().expect("a decoyed peer");
    let shown = world.policy_chains.lock().expect("chains");
    assert!(!shown.is_empty(), "the policy was not asked");
    for chain in shown.iter() {
        assert_eq!(chain.len(), 3, "leaf, issuing intermediate and root");
        assert_eq!(chain[1], issuing);
        assert!(!chain.contains(&decoy));
    }
}

#[then("the peer policy was never asked")]
fn then_policy_not_asked(world: &mut AnchoredPeerWorld) {
    assert_eq!(world.policy_asked.load(Ordering::SeqCst), 0);
}

#[when(
    expr = "the workload's http transport calls the peer {string} presenting the client identity {string} to the server anchor of the CAs {string}"
)]
async fn when_call_presenting(
    world: &mut AnchoredPeerWorld,
    peer_name: String,
    name: String,
    cas: String,
) {
    let mut request = post(&default_url(world, &peer_name));
    request.extensions_mut().insert(ClientPresentation::new(
        &server_anchor(world, &cas),
        identity(world, &name),
    ));
    request
        .extensions_mut()
        .insert(Deadline(Instant::now() + CALL_TIMEOUT));
    let sent = world
        .transport
        .as_ref()
        .expect("no anchor given")
        .send(request)
        .await;
    world.outcomes = Vec::from([status_of(Ok(sent)).await]);
}

#[then(expr = "the http transport refuses the request as {string}")]
fn then_refused_as(world: &mut AnchoredPeerWorld, class: String) {
    assert_eq!(world.outcomes.len(), 1, "exactly one call was made");
    let error = world
        .outcomes
        .first()
        .expect("one call was made")
        .as_ref()
        .expect_err("the call must be refused");
    let expected = match class.as_str() {
        "failed_precondition" => connectrpc::ErrorCode::FailedPrecondition,
        other => panic!("the contract names a class this step cannot map: {other}"),
    };
    assert_eq!(error.code, expected, "{error:?}");
}

#[when(expr = "the workload builds a server anchor from the CAs {string}")]
fn when_build_anchor(world: &mut AnchoredPeerWorld, names: String) {
    world.built = Some(
        ServerAnchor::from_pem(anchor_pem(world, &names).as_bytes())
            .map(|_| ())
            .map_err(AnchorError::into_error),
    );
}

#[when(expr = "the workload rotates its HTTP transport to the server anchor of the CAs {string}")]
fn when_rotate(world: &mut AnchoredPeerWorld, names: String) {
    world.transport = Some(HttpTransport::anchored(
        &ServerAnchor::from_pem(anchor_pem(world, &names).as_bytes())
            .expect("the contract names CAs that make an anchor"),
    ));
}

fn default_url(world: &AnchoredPeerWorld, name: &str) -> String {
    format!(
        "https://{}:{}/test.v1.Echo/Call",
        routable_ip(),
        peer(world, name).port
    )
}

fn url_of(world: &AnchoredPeerWorld, name: &str, template: &str) -> String {
    let port = peer(world, name).port;
    template
        .replace("$FLEET", &fleet_host())
        .replace("$IP", &routable_ip().to_string())
        .replace("$PORT", &port.to_string())
}

fn post(url: &str) -> Request<ClientBody> {
    Request::post(url)
        .header("content-type", "application/json")
        .header("x-request-id", "contract")
        .body(full_body(Bytes::from_static(b"{}")))
        .expect("request")
}

/// The request of a caller that carries every credential it holds.
fn credentialed_post(url: &str) -> Request<ClientBody> {
    let mut request = post(url);
    request.headers_mut().extend(CREDENTIALS.map(|header| {
        (
            http::HeaderName::from_static(header),
            http::HeaderValue::from_static("opaque-test-value"),
        )
    }));
    request
}

async fn status_of(
    sent: Result<
        Result<http::Response<<HttpTransport as ClientTransport>::ResponseBody>, ConnectError>,
        tokio::time::error::Elapsed,
    >,
) -> Result<u16, ConnectError> {
    let response =
        sent.unwrap_or_else(|_| Err(ConnectError::internal("the call did not finish")))?;
    let status = response.status().as_u16();
    tokio::time::timeout(CALL_TIMEOUT, response.into_body().collect())
        .await
        .map_err(|_| ConnectError::internal("the call did not finish"))?
        .map_err(|error| ConnectError::internal(error.to_string()))?;
    Ok(status)
}

/// Sends `request` through the caller's transport and records how the call
/// ended as the only outcome.
async fn send_once(world: &mut AnchoredPeerWorld, request: Request<ClientBody>) {
    let transport = world.transport.as_ref().expect("no anchor given");
    let sent = tokio::time::timeout(CALL_TIMEOUT, async { transport.send(request).await }).await;
    world.outcomes = Vec::from([status_of(sent).await]);
}

#[when(expr = "the workload calls the peer {string}")]
async fn when_call(world: &mut AnchoredPeerWorld, name: String) {
    let url = default_url(world, &name);
    send_once(world, post(&url)).await;
}

#[when(expr = "the workload calls the peer {string} at {string}")]
async fn when_call_at(world: &mut AnchoredPeerWorld, name: String, template: String) {
    let url = url_of(world, &name, &template);
    let request = post(&url);
    send_once(world, request).await;
}

#[when(expr = "the workload calls the peer {string} at {string} carrying {string}")]
async fn when_call_at_carrying(
    world: &mut AnchoredPeerWorld,
    name: String,
    template: String,
    carried: String,
) {
    let url = url_of(world, &name, &template);
    let request = identifying_request(world, &url, &carried);
    send_once(world, request).await;
}

#[when(expr = "the workload sends {int} concurrent calls to the peer {string}")]
async fn when_burst(world: &mut AnchoredPeerWorld, calls: usize, name: String) {
    let url = default_url(world, &name);
    let transport = world.transport.as_ref().expect("no anchor given");
    world.outcomes = join_all((0..calls).map(|_| async {
        status_of(tokio::time::timeout(CALL_TIMEOUT, transport.send(post(&url))).await).await
    }))
    .await;
}

#[when(expr = "the workload calls the peer {string} {int} times in sequence")]
async fn when_sequence(world: &mut AnchoredPeerWorld, name: String, calls: usize) {
    let url = default_url(world, &name);
    send_sequence(world, &url, calls).await;
}

async fn send_sequence(world: &mut AnchoredPeerWorld, url: &str, calls: usize) {
    let transport = world.transport.as_ref().expect("no anchor given");
    world.outcomes = futures_util::stream::iter(0..calls)
        .then(|_| async {
            status_of(tokio::time::timeout(CALL_TIMEOUT, transport.send(post(url))).await).await
        })
        .collect::<Vec<_>>()
        .await;
}

#[when(expr = "the workload calls the peer {string} carrying its credentials")]
async fn when_call_with_credentials(world: &mut AnchoredPeerWorld, name: String) {
    let url = default_url(world, &name);
    let request = credentialed_post(&url);
    send_once(world, request).await;
}

/// How a preconnect ended, as the status a finished call reports: `0`, no
/// request having been sent.
fn opened_as_status(
    opened: Result<Result<(), ConnectError>, tokio::time::error::Elapsed>,
) -> Result<u16, ConnectError> {
    opened
        .unwrap_or_else(|_| Err(ConnectError::internal("the preconnect did not finish")))
        .map(|()| 0)
}

/// Opens the connection a first call to `url` would open and records how that
/// ended as the only outcome.
async fn preconnect_once(world: &mut AnchoredPeerWorld, url: &str) {
    let uri: http::Uri = url.parse().expect("a peer url");
    let transport = world.transport.as_ref().expect("no anchor given");
    let opened =
        tokio::time::timeout(CALL_TIMEOUT, async { transport.preconnect(&uri).await }).await;
    world.outcomes = Vec::from([opened_as_status(opened)]);
}

#[when(expr = "the workload preconnects to the peer {string}")]
async fn when_preconnect(world: &mut AnchoredPeerWorld, name: String) {
    let url = default_url(world, &name);
    preconnect_once(world, &url).await;
}

#[when(expr = "the workload preconnects to the peer {string}, then calls it")]
async fn when_preconnect_then_call(world: &mut AnchoredPeerWorld, name: String) {
    let url = default_url(world, &name);
    let uri: http::Uri = url.parse().expect("a peer url");
    let transport = world.transport.as_ref().expect("no anchor given");
    let opened =
        tokio::time::timeout(CALL_TIMEOUT, async { transport.preconnect(&uri).await }).await;
    opened_as_status(opened).expect("the preconnect must succeed");
    let sent = tokio::time::timeout(CALL_TIMEOUT, async { transport.send(post(&url)).await }).await;
    world.outcomes = Vec::from([status_of(sent).await]);
}

#[then("the preconnect succeeds")]
fn then_preconnect_succeeds(world: &mut AnchoredPeerWorld) {
    assert!(
        !world.outcomes.is_empty(),
        "no preconnect was made: {:?}",
        world.unsent
    );
    for outcome in &world.outcomes {
        assert_eq!(
            outcome.as_ref().expect("the preconnect must succeed"),
            &0,
            "{outcome:?}"
        );
    }
}

/// This host judges every path the peer offers, so the refusal named is another host's.
#[then(
    expr = "a host judging every path admits the call and a host judging one path refuses it with {string}"
)]
fn then_admitted_by_every_path(world: &mut AnchoredPeerWorld, _refusal_elsewhere: String) {
    assert!(
        !world.outcomes.is_empty()
            && world
                .outcomes
                .iter()
                .all(|outcome| matches!(outcome, Ok(200))),
        "the call is admitted: {:?}, unsent {:?}",
        world.outcomes,
        world.unsent
    );
}

#[then("every call succeeds")]
fn then_succeeds(world: &mut AnchoredPeerWorld) {
    assert!(
        !world.outcomes.is_empty(),
        "no call was made: {:?}",
        world.unsent
    );
    for outcome in &world.outcomes {
        assert_eq!(
            outcome.as_ref().expect("the call must succeed"),
            &200,
            "{outcome:?}"
        );
    }
}

#[then(expr = "the cause of the refusal reads {string}")]
fn then_cause_reads(world: &mut AnchoredPeerWorld, detail: String) {
    let error = world
        .outcomes
        .first()
        .expect("one call was made")
        .as_ref()
        .expect_err("the call must be refused");
    let cause = std::error::Error::source(error).expect("a cause");
    assert_eq!(cause.to_string(), detail, "{error:?}");
}

#[then(expr = "the call is refused with {string} as {string}")]
fn then_refused(world: &mut AnchoredPeerWorld, code: String, class: String) {
    assert_eq!(world.outcomes.len(), 1, "exactly one call was made");
    let error = world
        .outcomes
        .first()
        .expect("one call was made")
        .as_ref()
        .expect_err("the call must be refused");
    let info = api_bones::connect::error_info(error).expect("a typed refusal");
    assert_eq!(
        (info.code.as_str(), info.emitter.as_str()),
        (code.as_str(), "bones"),
        "{error:?}"
    );
    let expected = match class.as_str() {
        "unavailable" => connectrpc::ErrorCode::Unavailable,
        "failed_precondition" => connectrpc::ErrorCode::FailedPrecondition,
        "invalid_argument" => connectrpc::ErrorCode::InvalidArgument,
        other => panic!("the contract names a class this step cannot map: {other}"),
    };
    assert_eq!(error.code, expected, "{error:?}");
}

#[then(expr = "the peer {string} accepted {int} connection(s)")]
fn then_connections(world: &mut AnchoredPeerWorld, name: String, expected: usize) {
    assert_eq!(
        peer(world, &name).log.connections.load(Ordering::SeqCst),
        expected
    );
}

#[then(expr = "the peer {string} handled no request")]
fn then_no_request(world: &mut AnchoredPeerWorld, name: String) {
    assert!(
        peer(world, &name)
            .log
            .requests
            .lock()
            .expect("log")
            .is_empty()
    );
}

#[then(expr = "the peer {string} received none of the caller's credentials")]
fn then_no_credentials(world: &mut AnchoredPeerWorld, name: String) {
    let requests = peer(world, &name).log.requests.lock().expect("log");
    assert_eq!(requests.len(), 1);
    for header in CREDENTIALS {
        assert!(
            !requests[0].contains_key(header),
            "{header} reached the peer"
        );
    }
}

#[then(expr = "the peer {string} received the header {string}")]
fn then_header(world: &mut AnchoredPeerWorld, name: String, header: String) {
    let requests = peer(world, &name).log.requests.lock().expect("log");
    assert!(
        requests
            .iter()
            .all(|seen| seen.contains_key(header.as_str()))
    );
    assert!(!requests.is_empty());
}

#[then(expr = "the peer {string} completed at least {int} full handshakes and no resumed one")]
fn then_no_resumption(world: &mut AnchoredPeerWorld, name: String, full: usize) {
    let log = &peer(world, &name).log;
    assert!(log.full_handshakes.load(Ordering::SeqCst) >= full);
    assert_eq!(log.resumed_handshakes.load(Ordering::SeqCst), 0);
}

#[then("the anchor is refused as unusable")]
fn then_anchor_refused(world: &mut AnchoredPeerWorld) {
    let error = world
        .built
        .as_ref()
        .expect("no anchor was built")
        .as_ref()
        .expect_err("the anchor must be refused");
    let info = api_bones::connect::error_info(error).expect("a typed refusal");
    assert_eq!(
        (info.code.as_str(), info.emitter.as_str()),
        (api_bones_transport::identity::UNUSABLE_ANCHOR, "bones")
    );
    assert_eq!(error.code, connectrpc::ErrorCode::FailedPrecondition);
}

#[then("the anchor is accepted")]
fn then_anchor_accepted(world: &mut AnchoredPeerWorld) {
    let built = world.built.as_ref().expect("no anchor was built");
    assert!(built.is_ok(), "{built:?}");
}

#[given(
    expr = "a peer {string} presenting a certificate for the SPIFFE ID {string} alone issued by the CA {string}"
)]
async fn given_unnamed_peer(
    world: &mut AnchoredPeerWorld,
    name: String,
    spiffe_id: String,
    issuer: String,
) {
    let ip = routable_ip();
    let names = vec![SanType::URI(
        spiffe_id.as_str().try_into().expect("uri name"),
    )];
    start_peer(world, name, &ip.to_string(), &issuer, names, Vec::new()).await;
}

/// A source declaring one peer and writing an `authorization`, when it has one,
/// and each of its relayed credentials beside it.
struct Declaring {
    peer: String,
    authorization: Option<String>,
    relayed: Vec<String>,
}

impl CredentialSource for Declaring {
    fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
        let authorization = self.authorization.iter().map(|v| ("authorization", v));
        let relayed = self
            .relayed
            .iter()
            .map(|v| ("brefwiz-relayed-credential", v));
        let headers = authorization
            .chain(relayed)
            .map(|(name, value)| (name.to_owned(), value.clone().into_bytes()))
            .collect();
        Box::pin(std::future::ready(Ok(Credential {
            identity: Identity {
                subject: "declaring".to_owned(),
                org: "org".to_owned(),
            },
            headers,
        })))
    }

    fn peers(&self) -> Option<BTreeSet<String>> {
        Some(BTreeSet::from([self.peer.clone()]))
    }
}

/// `base` as a client presenting the identity `own` to the CAs `cas` under
/// `rule`; `how` names what states the rule.
fn client_environment(
    world: &AnchoredPeerWorld,
    base: CallEnv,
    how: &str,
    own: &str,
    cas: &str,
    rule: Arc<StatedPolicy>,
) -> CallEnv {
    let own = identity(world, own);
    match how {
        "trusting" => {
            // The anchor `trusting` replaces vouches for no peer here.
            let before = ca_named("before", None, None, None);
            let before = ServerAnchor::from_pem(before.cert.pem().as_bytes()).expect("anchor");
            base.presenting(ClientPresentation::new(&before, own))
                .trusting(&anchor_pem(world, cas), rule)
                .expect("an environment holding a client identity is re-anchored")
        }
        "policed" => {
            base.presenting(ClientPresentation::new(&server_anchor(world, cas), own).policed(rule))
        }
        other => panic!("the contract names no way to state a peer policy {other:?}"),
    }
}

#[given(
    expr = "a {string} client environment of the client identity {string} on the CAs {string} with a peer policy accepting {string}"
)]
fn given_environment(
    world: &mut AnchoredPeerWorld,
    how: String,
    own: String,
    cas: String,
    accepted: String,
) {
    let rule = policy(world, Some(accepted), Ok(()));
    let base = CallEnv::anonymous();
    world.env = Some(client_environment(world, base, &how, &own, &cas, rule));
}

#[given(
    expr = "a {string} client environment of the client identity {string} on the CAs {string} with a peer policy accepting {string} that refuses the chain because {string}"
)]
fn given_environment_chain_refusal(
    world: &mut AnchoredPeerWorld,
    how: String,
    own: String,
    cas: String,
    accepted: String,
    detail: String,
) {
    // A refusal's detail is static text; a scenario states it once.
    let detail: &'static str = detail.leak();
    let rule = policy(
        world,
        Some(accepted),
        Err(Refusal::PeerChainRefused(detail)),
    );
    let base = CallEnv::anonymous();
    world.env = Some(client_environment(world, base, &how, &own, &cas, rule));
}

#[given("the client environment replaces its credentials")]
fn given_replaced_credentials(world: &mut AnchoredPeerWorld) {
    let env = world.env.take().expect("no client environment given");
    world.env = Some(env.with_credentials(|_: CredentialAsk| async {
        Ok::<_, ConnectError>(Credential {
            identity: Identity {
                subject: "replacement".to_owned(),
                org: "org".to_owned(),
            },
            headers: Vec::new(),
        })
    }));
}

#[given(
    expr = "a {string} client environment of the client identity {string} on the CAs {string} declaring the peer {string} and writing the authorization {string}"
)]
fn given_declaring_environment(
    world: &mut AnchoredPeerWorld,
    how: String,
    own: String,
    cas: String,
    declared: String,
    authorization: String,
) {
    let rule = policy(world, Some(declared.clone()), Ok(()));
    let base = CallEnv::new(Declaring {
        peer: declared,
        authorization: Some(authorization),
        relayed: Vec::new(),
    });
    world.env = Some(client_environment(world, base, &how, &own, &cas, rule));
}

#[given(
    expr = "a {string} client environment of the client identity {string} on the CAs {string} declaring the peer {string} and writing the authorization {string} beside the relayed credential {string}"
)]
fn given_relaying_environment(
    world: &mut AnchoredPeerWorld,
    how: String,
    own: String,
    cas: String,
    declared: String,
    authorization: String,
    relayed: String,
) {
    let rule = policy(world, Some(declared.clone()), Ok(()));
    let base = CallEnv::new(Declaring {
        peer: declared,
        authorization: Some(authorization),
        relayed: vec![relayed],
    });
    world.env = Some(client_environment(world, base, &how, &own, &cas, rule));
}

#[given(
    regex = r#"^a "([^"]*)" client environment of the client identity "([^"]*)" on the CAs "([^"]*)" declaring the peer "([^"]*)" and writing a relayed credential (beside no authorization|twice beside one authorization|no header can carry beside one authorization)$"#
)]
fn given_unsendable_relay(
    world: &mut AnchoredPeerWorld,
    how: String,
    own: String,
    cas: String,
    declared: String,
    written: String,
) {
    let authorization = Some(String::from("Bearer own-not-a-token"));
    let relayed = String::from("relayed-not-a-token");
    let (authorization, relayed) = match written.as_str() {
        "beside no authorization" => (None, vec![relayed]),
        "twice beside one authorization" => (authorization, vec![relayed.clone(), relayed]),
        "no header can carry beside one authorization" => {
            (authorization, vec![String::from("relayed\nnot-a-token")])
        }
        other => panic!("the contract names no such relayed credential {other:?}"),
    };
    let rule = policy(world, Some(declared.clone()), Ok(()));
    let base = CallEnv::new(Declaring {
        peer: declared,
        authorization,
        relayed,
    });
    world.env = Some(client_environment(world, base, &how, &own, &cas, rule));
}

#[given(
    expr = "the client environment replaces its credentials with ones declaring the peer {string} and writing the authorization {string}"
)]
fn given_declaring_replacement(
    world: &mut AnchoredPeerWorld,
    declared: String,
    authorization: String,
) {
    let env = world.env.take().expect("no client environment given");
    world.env = Some(env.with_credentials(Declaring {
        peer: declared,
        authorization: Some(authorization),
        relayed: Vec::new(),
    }));
}

#[then(expr = "the peer {string} received the authorization {string} and no other")]
fn then_authorization(world: &mut AnchoredPeerWorld, name: String, expected: String) {
    assert_only_value(world, &name, "authorization", &expected);
}

#[then(expr = "the peer {string} received the relayed credential {string} and no other")]
fn then_relayed(world: &mut AnchoredPeerWorld, name: String, expected: String) {
    assert_only_value(world, &name, "brefwiz-relayed-credential", &expected);
}

/// The one request that reached the peer holds `header` once, as `expected`.
fn assert_only_value(world: &AnchoredPeerWorld, name: &str, header: &str, expected: &str) {
    let requests = peer(world, name).log.requests.lock().expect("log");
    assert_eq!(requests.len(), 1, "one request reached the peer");
    let received: Vec<&[u8]> = requests[0]
        .get_all(header)
        .iter()
        .map(http::HeaderValue::as_bytes)
        .collect();
    assert!(
        received == [expected.as_bytes()],
        "the peer received another {header}"
    );
}

#[then(expr = "the call is refused before it is sent with {string}")]
fn then_refused_unsent(world: &mut AnchoredPeerWorld, code: String) {
    assert!(world.outcomes.is_empty(), "{:?}", world.outcomes);
    let error = world.unsent.as_ref().expect("the call must be refused");
    assert_eq!(
        (error.code.as_str(), error.emitter.as_str()),
        (code.as_str(), "bones"),
        "{error:?}"
    );
}

#[then(expr = "the call is refused before it is sent as {string} because {string}")]
fn then_refused_unsent_because(world: &mut AnchoredPeerWorld, class: String, reason: String) {
    assert!(world.outcomes.is_empty(), "{:?}", world.outcomes);
    let error = world.unsent.as_ref().expect("the call must be refused");
    assert_eq!(
        (error.connect_code.as_wire(), error.message.as_str()),
        (class.as_str(), reason.as_str()),
        "{error:?}"
    );
}

/// The generated client's own error of a call, which the shared assertions
/// read.
pub(super) type Seen = Arc<Mutex<Option<ConnectError>>>;

/// What `CallEnv` runs for each attempt of a call.
pub(super) type WidgetAttempt =
    Box<dyn FnMut(Attempt) -> Pin<Box<dyn Future<Output = Result<(), ConnectError>>>>>;

/// The generated client's `GetWidget` over `transport`, keeping its error in
/// `seen`.
pub(super) fn widget_attempt<T>(transport: T, config: ClientConfig, seen: Seen) -> WidgetAttempt
where
    T: ClientTransport<
            ResponseBody = <HttpTransport as ClientTransport>::ResponseBody,
            Error = ConnectError,
        > + SendsThrough
        + Clone,
{
    Box::new(move |attempt: Attempt| {
        let options = attempt.options();
        let client =
            WidgetsServiceClient::new(attempt.transport(transport.clone()), config.clone());
        let kept = Arc::clone(&seen);
        Box::pin(async move {
            client
                .get_widget_with_options(GetWidgetRequest::default(), options?)
                .await
                .map(drop)
                .inspect_err(|error| *kept.lock().expect("refusal") = Some(error.clone()))
        })
    })
}

/// The refusal of a call that did not succeed: the generated client's own, or
/// else why the call was never sent.
pub(super) fn refusal_of(unsent: api_bones_sdk::Error, seen: &Seen) -> ConnectError {
    let refusal = seen.lock().expect("refusal").take();
    refusal.unwrap_or_else(|| ConnectError::internal(format!("{unsent:?}")))
}

/// One `GetWidget` of the generated client, bound by `env` to `url` and sent
/// over `transport`: how the call ended, and the client's own error if the
/// call reached it.
async fn get_widget<T>(
    env: &CallEnv,
    url: &str,
    transport: T,
) -> (Result<(), api_bones_sdk::Error>, Option<ConnectError>)
where
    T: ClientTransport<
            ResponseBody = <HttpTransport as ClientTransport>::ResponseBody,
            Error = ConnectError,
        > + SendsThrough
        + Clone,
{
    let (config, env) = env.at(url).expect("an https peer is bound");
    let seen = Seen::default();
    let call = env.call("contract.v1.WidgetsService", "GetWidget").unary(
        Idempotency::NonIdempotent,
        widget_attempt(transport, config, Arc::clone(&seen)),
    );
    let outcome = tokio::time::timeout(CALL_TIMEOUT, call)
        .await
        .expect("the call ends");
    let seen = seen.lock().expect("refusal").take();
    (outcome, seen)
}

/// A TLS acceptor presenting `leaf` over HTTP/2 that requires a client
/// certificate issued by `issuer`.
pub(super) fn mutual_tls_acceptor(
    issuer: &rcgen::Certificate,
    leaf: &rcgen::Certificate,
    key: &KeyPair,
) -> tokio_rustls::TlsAcceptor {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut clients = rustls::RootCertStore::empty();
    clients.add(issuer.der().clone()).expect("client root");
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(clients),
        Arc::clone(&provider),
    )
    .build()
    .expect("client verifier");
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
    let mut server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![leaf.der().clone()], key.into())
        .expect("server config");
    server.alpn_protocols = vec![b"h2".to_vec()];
    tokio_rustls::TlsAcceptor::from(Arc::new(server))
}

#[when(expr = "the workload gets a widget from the peer {string}")]
async fn when_get_widget(world: &mut AnchoredPeerWorld, name: String) {
    let url = format!("https://{}:{}", routable_ip(), peer(world, &name).port);
    let (config, env) = world
        .env
        .as_ref()
        .expect("no client environment given")
        .at(&url)
        .expect("an https peer is bound");
    let seen = Seen::default();
    let attempt = widget_attempt(HttpTransport::h2c(), config, Arc::clone(&seen));
    let ended = env
        .call("contract.v1.WidgetsService", "GetWidget")
        .unary(Idempotency::NonIdempotent, attempt)
        .await;
    let seen = seen.lock().expect("refusal").take();
    keep_widget(world, (ended, seen));
}

fn keep_widget(
    world: &mut AnchoredPeerWorld,
    (outcome, seen): (Result<(), api_bones_sdk::Error>, Option<ConnectError>),
) {
    match (outcome, seen) {
        (Ok(()), _) => world.outcomes = Vec::from([Ok(200)]),
        (Err(_), Some(refusal)) => world.outcomes = Vec::from([Err(refusal)]),
        (Err(unsent), None) => world.unsent = Some(unsent),
    }
}

#[then(expr = "the refusal's message names {string}")]
fn then_message_names(world: &mut AnchoredPeerWorld, rule: String) {
    let error = world
        .outcomes
        .first()
        .expect("one call was made")
        .as_ref()
        .expect_err("the call must be refused");
    assert!(
        error
            .message
            .as_deref()
            .is_some_and(|message| message.ends_with(&format!(": {rule}"))),
        "{error:?}"
    );
}

/// A consumer's own layer around the platform transport.
#[derive(Clone)]
struct Layered<T>(T);

impl<T: SendsThrough> SendsThrough for Layered<T> {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        self.0.sends_through(visit);
    }
}

impl<T: ClientTransport> ClientTransport for Layered<T> {
    type ResponseBody = T::ResponseBody;
    type Error = T::Error;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<http::Response<Self::ResponseBody>, Self::Error>> {
        self.0.send(request)
    }
}

/// A new key and the parameters of a leaf naming the fleet host.
fn fleet_host_leaf() -> (KeyPair, CertificateParams) {
    let key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::new(Vec::new()).expect("leaf params");
    params.subject_alt_names = vec![SanType::DnsName(
        fleet_host().as_str().try_into().expect("dns name"),
    )];
    (key, params)
}

#[given(expr = "a fleet peer {string} requiring a client certificate issued by the CA {string}")]
async fn given_fleet_peer(world: &mut AnchoredPeerWorld, name: String, issuer: String) {
    let issuer = ca(world, &issuer);
    let (key, params) = fleet_host_leaf();
    let leaf = params
        .signed_by(&key, &issuer.cert, &issuer.key)
        .expect("leaf");
    let acceptor = mutual_tls_acceptor(&issuer.cert, &leaf, &key);
    world
        .peers
        .insert(name, AnchoredPeer::start("0.0.0.0", acceptor).await);
}

#[given(expr = "the transport {string} trusting the CA {string}")]
fn given_transport(world: &mut AnchoredPeerWorld, kind: String, issuer: String) {
    let anchor = server_anchor(world, &issuer);
    let issuer = ca(world, &issuer);
    let key = KeyPair::generate().expect("client key");
    let mut params = CertificateParams::new(Vec::new()).expect("client params");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let cert = params
        .signed_by(&key, &issuer.cert, &issuer.key)
        .expect("client certificate");
    let mut roots = rustls::RootCertStore::empty();
    roots.add(issuer.cert.der().clone()).expect("root");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = || {
        rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_root_certificates(roots.clone())
    };
    let authenticated = || {
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
        let config = tls()
            .with_client_auth_cert(vec![cert.der().clone()], key.into())
            .expect("client config");
        Arc::new(config)
    };
    let unauthenticated = || Arc::new(tls().with_no_client_auth());
    world.preconditioned = kind == "layered over a preconditioned transport";
    world.env = Some(CallEnv::anonymous());
    world.transport = Some(match kind.as_str() {
        "fleet with a client certificate" | "layered over a preconditioned transport" => {
            HttpTransport::fleet(authenticated())
        }
        "TLS with a client certificate" => HttpTransport::tls(authenticated()),
        "presenting" => {
            let identity =
                ClientIdentity::from_pem(cert.pem().as_bytes(), key.serialize_pem().as_bytes())
                    .expect("identity");
            HttpTransport::presenting(&anchor, &identity)
        }
        "fleet without a client certificate" => HttpTransport::fleet(unauthenticated()),
        "TLS without a client certificate" => HttpTransport::tls(unauthenticated()),
        "anchored" => HttpTransport::anchored(&anchor),
        "cleartext" => HttpTransport::h2c(),
        other => panic!("the contract names no transport {other:?}"),
    });
}

#[when(expr = "a generated client gets a widget from the fleet peer {string} through a layer")]
async fn when_layered_widget(world: &mut AnchoredPeerWorld, name: String) {
    let url = format!("https://{}:{}", fleet_host(), peer(world, &name).port);
    let platform = world.transport.clone().expect("no transport given");
    let (config, bound) = world
        .env
        .as_ref()
        .expect("no client environment given")
        .at(&url)
        .expect("an https peer is bound");
    world.env = Some(bound);
    let seen = Seen::default();
    let attempt = if world.preconditioned {
        let preconditioned = PreconditionedTransport::new(platform, Default::default());
        widget_attempt(Layered(preconditioned), config, Arc::clone(&seen))
    } else {
        widget_attempt(Layered(platform), config, Arc::clone(&seen))
    };
    let ended = world
        .env
        .as_ref()
        .expect("a bound environment")
        .call("contract.v1.WidgetsService", "GetWidget")
        .unary(Idempotency::NonIdempotent, attempt)
        .await;
    world.outcomes = Vec::from([ended
        .map(|()| 200)
        .map_err(|unsent| refusal_of(unsent, &seen))]);
}

/// A transport that does its own I/O: it dials the host of the request.
#[derive(Clone)]
struct OwnIo;

impl SendsThrough for OwnIo {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        visit(self);
    }
}

impl ClientTransport for OwnIo {
    type ResponseBody = <HttpTransport as ClientTransport>::ResponseBody;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<http::Response<Self::ResponseBody>, ConnectError>> {
        let authority = request.uri().authority().map(ToString::to_string);
        Box::pin(async move {
            if let Some(authority) = authority {
                drop(tokio::net::TcpStream::connect(authority).await);
            }
            Err(ConnectError::unavailable("the transport dialed the host"))
        })
    }
}

#[when(
    expr = "a generated client gets a widget from the fleet peer {string} through a transport of its own"
)]
async fn when_own_io_widget(world: &mut AnchoredPeerWorld, name: String) {
    let url = format!("https://{}:{}", fleet_host(), peer(world, &name).port);
    let ended = get_widget(&CallEnv::anonymous(), &url, OwnIo).await;
    keep_widget(world, ended);
}

#[when(expr = "the wire client alone gets a widget from the fleet peer {string} over {string}")]
async fn when_wire_widget(world: &mut AnchoredPeerWorld, name: String, scheme: String) {
    let url = format!("{scheme}://{}:{}", fleet_host(), peer(world, &name).port);
    let client = WidgetsServiceClient::new(
        world.transport.clone().expect("no transport given"),
        ClientConfig::new(url.parse().expect("uri")),
    );
    let call = client.get_widget_with_options(GetWidgetRequest::default(), CallOptions::default());
    let outcome = tokio::time::timeout(CALL_TIMEOUT, call)
        .await
        .expect("the call ends");
    world.outcomes = Vec::from([outcome.map(|_| 200)]);
}

#[given(
    expr = "a fleet peer {string} presenting the SPIFFE IDs {string} issued by the CA {string}"
)]
async fn given_fleet_spiffe_peer(
    world: &mut AnchoredPeerWorld,
    name: String,
    spiffe_ids: String,
    issuer: String,
) {
    let names = spiffe_ids
        .split(',')
        .map(|id| SanType::URI(id.try_into().expect("uri name")))
        .collect();
    start_peer(world, name, "0.0.0.0", &issuer, names, Vec::new()).await;
}

#[given(
    expr = "a fleet peer {string} presenting a certificate for its host name issued by the CA {string}"
)]
async fn given_fleet_host_peer(world: &mut AnchoredPeerWorld, name: String, issuer: String) {
    let names = vec![SanType::DnsName(
        fleet_host().as_str().try_into().expect("dns name"),
    )];
    start_peer(world, name, "0.0.0.0", &issuer, names, Vec::new()).await;
}

#[given(
    expr = "a fleet peer {string} presenting a certificate for its host name and then the CAs {string}"
)]
async fn given_fleet_host_peer_offering(
    world: &mut AnchoredPeerWorld,
    name: String,
    offered: String,
) {
    let (key, params) = fleet_host_leaf();
    let signer = ca(world, offered.split(',').next().expect("a CA is offered"));
    let leaf = params
        .signed_by(&key, &signer.cert, &signer.key)
        .expect("leaf");
    let mut chain = vec![leaf.der().clone()];
    chain.extend(
        offered
            .split(',')
            .map(|each| ca(world, each).cert.der().clone()),
    );
    let acceptor = serving(chain, &key);
    world
        .peers
        .insert(name, AnchoredPeer::start("0.0.0.0", acceptor).await);
}

#[given(
    expr = "a fleet peer {string} presenting a certificate for the host name {string} issued by the CA {string}"
)]
async fn given_fleet_other_host_peer(
    world: &mut AnchoredPeerWorld,
    name: String,
    host: String,
    issuer: String,
) {
    let names = vec![SanType::DnsName(
        host.as_str().try_into().expect("dns name"),
    )];
    start_peer(world, name, "0.0.0.0", &issuer, names, Vec::new()).await;
}

/// The authorities between `root` and a leaf whose chain has `fault`, root side first.
fn faulty_path(root: &AnchoredCa, fault: &str) -> Vec<AnchoredCa> {
    let under = |issuer: &AnchoredCa, is_ca: IsCa, constraints: Option<NameConstraints>| {
        let key = KeyPair::generate().expect("key");
        let mut params = CertificateParams::new(Vec::new()).expect("params");
        if matches!(is_ca, IsCa::Ca(_)) {
            params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        }
        params.is_ca = is_ca;
        params.name_constraints = constraints;
        params
            .distinguished_name
            .push(DnType::CommonName, "intermediate");
        let cert = params
            .signed_by(&key, &issuer.cert, &issuer.key)
            .expect("intermediate");
        AnchoredCa { cert, key }
    };
    let unconstrained = IsCa::Ca(BasicConstraints::Unconstrained);
    match fault {
        "exceeds a path length" => {
            let limited = under(root, IsCa::Ca(BasicConstraints::Constrained(0)), None);
            let below = under(&limited, unconstrained, None);
            vec![limited, below]
        }
        "is outside a name constraint" => {
            let constraints = NameConstraints {
                permitted_subtrees: vec![GeneralSubtree::DnsName("example.invalid".to_owned())],
                excluded_subtrees: Vec::new(),
            };
            vec![under(root, unconstrained, Some(constraints))]
        }
        "is issued by a certificate that is no CA" => {
            vec![under(root, IsCa::ExplicitNoCa, None)]
        }
        "is issued by a CA lacking keyCertSign" => {
            let key = KeyPair::generate().expect("key");
            let mut params = CertificateParams::new(Vec::new()).expect("params");
            params.is_ca = unconstrained;
            params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
            params
                .distinguished_name
                .push(DnType::CommonName, "intermediate");
            let cert = params
                .signed_by(&key, &root.cert, &root.key)
                .expect("intermediate");
            vec![AnchoredCa { cert, key }]
        }
        _ => Vec::new(),
    }
}

#[given(
    expr = "a fleet peer {string} presenting a host name certificate that {string} under the CA {string}"
)]
async fn given_faulty_fleet_peer(
    world: &mut AnchoredPeerWorld,
    name: String,
    fault: String,
    issuer: String,
) {
    let root = ca(world, &issuer);
    let path = faulty_path(root, &fault);
    let signer = path.last().unwrap_or(root);
    let (key, mut params) = fleet_host_leaf();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    match fault.as_str() {
        "is itself a CA" => {
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params.key_usages = vec![
                KeyUsagePurpose::DigitalSignature,
                KeyUsagePurpose::KeyCertSign,
            ];
        }
        "has expired" => {
            params.not_before = rcgen::date_time_ymd(2000, 1, 1);
            params.not_after = rcgen::date_time_ymd(2001, 1, 1);
        }
        "is not yet valid" => {
            params.not_before = rcgen::date_time_ymd(3000, 1, 1);
            params.not_after = rcgen::date_time_ymd(3001, 1, 1);
        }
        "is not for server authentication" => {
            params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        }
        "lacks the digitalSignature key usage" => {
            params.key_usages = vec![KeyUsagePurpose::KeyEncipherment];
        }
        "carries only the Microsoft SGC usage" => {
            params.extended_key_usages = vec![ExtendedKeyUsagePurpose::Other(vec![
                1, 3, 6, 1, 4, 1, 311, 10, 3, 3,
            ])];
        }
        "is issued by a CA lacking keyCertSign"
        | "has a forged signature"
        | "is self-signed"
        | "exceeds a path length"
        | "is outside a name constraint"
        | "is issued by a certificate that is no CA" => {}
        other => panic!("no fixture for a certificate that {other}"),
    }
    let leaf = if fault == "is self-signed" {
        params.self_signed(&key)
    } else {
        params.signed_by(&key, &signer.cert, &signer.key)
    }
    .expect("leaf");
    let mut der = leaf.der().to_vec();
    if fault == "has a forged signature" {
        *der.last_mut().expect("a signature") ^= 1;
    }
    let mut chain = vec![rustls::pki_types::CertificateDer::from(der)];
    chain.extend(path.iter().rev().map(|ca| ca.cert.der().clone()));
    let acceptor = serving(chain, &key);
    world
        .peers
        .insert(name, AnchoredPeer::start("0.0.0.0", acceptor).await);
}

#[given(expr = "an operator transport for {string} on the server anchor of the CAs {string}")]
fn given_operator(world: &mut AnchoredPeerWorld, server_id: String, cas: String) {
    world.transport = Some(HttpTransport::operator(
        &server_anchor(world, &cas),
        Some(&server_id),
    ));
}

#[given(expr = "an operator transport with no server ID on the server anchor of the CAs {string}")]
fn given_operator_without_id(world: &mut AnchoredPeerWorld, cas: String) {
    world.transport = Some(HttpTransport::operator(&server_anchor(world, &cas), None));
}

#[given(expr = "the operator speaks HTTP {string}")]
fn given_operator_http(_world: &mut AnchoredPeerWorld, version: String) {
    assert_eq!(
        version, "2",
        "the Rust operator transport speaks HTTP/2 only"
    );
}

#[given(expr = "a bootstrap transport for {string} on the server anchor of the CAs {string}")]
fn given_bootstrap(world: &mut AnchoredPeerWorld, server_id: String, cas: String) {
    world.transport = Some(HttpTransport::bootstrap(
        &server_anchor(world, &cas),
        &server_id,
    ));
}

#[given(
    expr = "a bootstrap transport admitting {string} by peer policy on the server anchor of the CAs {string}"
)]
fn given_bootstrap_policy(world: &mut AnchoredPeerWorld, server_id: String, cas: String) {
    world.transport = Some(HttpTransport::bootstrap_with(
        &server_anchor(world, &cas),
        Arc::new(Only(server_id)),
    ));
}

#[given(
    expr = "a bootstrap transport refusing the chain of {string} by peer policy on the server anchor of the CAs {string}"
)]
fn given_bootstrap_refusing_chain(world: &mut AnchoredPeerWorld, server_id: String, cas: String) {
    world.transport = Some(HttpTransport::bootstrap_with(
        &server_anchor(world, &cas),
        Arc::new(StatedPolicy {
            accepted: BTreeSet::from([server_id]),
            chain: Err(Refusal::PeerIdentityRefused),
            asked: Arc::default(),
        }),
    ));
}

#[given(expr = "a call env presenting {string} on the CAs {string}")]
fn given_presenting_env(world: &mut AnchoredPeerWorld, name: String, cas: String) {
    let presented = ClientPresentation::new(&server_anchor(world, &cas), identity(world, &name));
    world.env = Some(CallEnv::anonymous().presenting(presented));
}

#[given(expr = "a call env presenting {string} on the CAs {string} declaring the peer {string}")]
fn given_declaring_presenting_env(
    world: &mut AnchoredPeerWorld,
    name: String,
    cas: String,
    declared: String,
) {
    let presented = ClientPresentation::new(&server_anchor(world, &cas), identity(world, &name));
    let base = CallEnv::new(Declaring {
        peer: declared,
        authorization: Some(String::from("unused")),
        relayed: Vec::new(),
    });
    world.env = Some(base.presenting(presented));
}

#[when(
    expr = "the call env's presenting transport pinned to {string} under the CAs {string} calls the fleet peer {string}"
)]
async fn when_call_env_transport(
    world: &mut AnchoredPeerWorld,
    server_id: String,
    cas: String,
    name: String,
) {
    let anchor = server_anchor(world, &cas);
    let url = fleet_url(world, &name, "https");
    let pinned = world
        .env
        .as_ref()
        .expect("no call env given")
        .presenting_transport(&anchor, &server_id);
    match pinned {
        Ok(transport) => {
            world.transport = Some(transport);
            send_once(world, post(&url)).await;
        }
        Err(refused) => world.outcomes = Vec::from([Err(refused)]),
    }
}

/// Admits one SPIFFE ID, as the policy built into a bootstrap transport does.
struct Only(String);

impl PeerPolicy for Only {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(BTreeSet::from([self.0.clone()]))
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        Ok(())
    }
}

#[given(
    expr = "an HTTP transport admitting {string} by peer policy on the server anchor of the CAs {string}"
)]
fn given_exact_policy(world: &mut AnchoredPeerWorld, server_id: String, cas: String) {
    world.transport = Some(HttpTransport::anchored_with(
        &server_anchor(world, &cas),
        Arc::new(Only(server_id)),
    ));
}

fn fleet_url(world: &AnchoredPeerWorld, name: &str, scheme: &str) -> String {
    format!(
        "{scheme}://{}:{}/test.v1.Echo/Call",
        fleet_host(),
        peer(world, name).port
    )
}

#[when(expr = "the workload calls the fleet peer {string} over {string}")]
async fn when_call_fleet(world: &mut AnchoredPeerWorld, name: String, scheme: String) {
    let url = fleet_url(world, &name, &scheme);
    send_once(world, post(&url)).await;
}

#[when(expr = "the workload calls the fleet peer {string} carrying {string}")]
async fn when_call_fleet_carrying(world: &mut AnchoredPeerWorld, name: String, carried: String) {
    let url = fleet_url(world, &name, "https");
    let request = identifying_request(world, &url, &carried);
    send_once(world, request).await;
}

#[given(expr = "the workload has called the fleet peer {string} {int} times")]
async fn given_called_fleet(world: &mut AnchoredPeerWorld, name: String, calls: usize) {
    let url = fleet_url(world, &name, "https");
    send_sequence(world, &url, calls).await;
    then_succeeds(world);
    world.outcomes.clear();
}

/// This transport speaks HTTP/2 alone, so its default needs no selection.
#[when(
    expr = "the workload calls the fleet peer {string} carrying {string} on the default HTTP version"
)]
async fn when_call_fleet_default(world: &mut AnchoredPeerWorld, name: String, carried: String) {
    when_call_fleet_carrying(world, name, carried).await;
}

/// The peer serves HTTP/2 alone: a request it handled arrived over it.
#[then(expr = "the peer {string} was reached over h2")]
fn then_reached_over_h2(world: &mut AnchoredPeerWorld, name: String) {
    assert!(
        !peer(world, &name)
            .log
            .requests
            .lock()
            .expect("log")
            .is_empty()
    );
}

/// An all-digit host is a single DNS label, so a fleet name, that the system
/// resolver reads as the IPv4 address of that number.
#[when(expr = "the workload calls the peer {string} at a fleet name resolving only to {string}")]
async fn when_call_never_dialed(world: &mut AnchoredPeerWorld, name: String, address: String) {
    let address: std::net::Ipv4Addr = address.parse().expect("an IPv4 address");
    let url = format!(
        "https://{}:{}/test.v1.Echo/Call",
        u32::from(address),
        peer(world, &name).port
    );
    let request = post(&url);
    send_once(world, request).await;
}

/// A request to `url` that identifies its caller by `carried`.
fn identifying_request(world: &AnchoredPeerWorld, url: &str, carried: &str) -> Request<ClientBody> {
    let mut request = post(url);
    match carried {
        "a cookie jar" => {
            let origin = url.trim_end_matches("/test.v1.Echo/Call");
            let jar = CookieJar::new(origin).expect("an https origin");
            request.extensions_mut().insert(jar);
        }
        "a client presentation" => {
            // The anchor of the request is irrelevant: it is never reached.
            let anchor = server_anchor(world, "root");
            let caller = identity(world, "the caller");
            let presented = ClientPresentation::new(&anchor, caller);
            request.extensions_mut().insert(presented);
        }
        "a pinned peer set" => {
            let ids = BTreeSet::from(["spiffe://prod/ns/auth/svc/origin".to_owned()]);
            let pin = PeerPin::new(Arc::new(ids)).expect("a peer set");
            request.extensions_mut().insert(pin);
        }
        header => {
            request.headers_mut().insert(
                http::HeaderName::from_bytes(header.as_bytes()).expect("a header name"),
                http::HeaderValue::from_static("opaque-test-value"),
            );
        }
    }
    request
}

/// This transport judges a second identity when the request carrying it is sent.
#[then("the second identity is refused")]
#[then("the call is refused as the client's own verdict")]
fn then_own_verdict(world: &mut AnchoredPeerWorld) {
    assert_eq!(world.outcomes.len(), 1, "exactly one call was made");
    let error = world
        .outcomes
        .first()
        .expect("one call was made")
        .as_ref()
        .expect_err("the call must be refused");
    assert_eq!(
        error.code,
        connectrpc::ErrorCode::FailedPrecondition,
        "{error:?}"
    );
    let local = api_bones::connect::is_local_peer_refusal(error);
    assert!(local, "{error:?}");
}

/// The bundle of PEM certificates `content` names, about the CA `root`.
fn bundle_holding(world: &AnchoredPeerWorld, content: &str) -> String {
    let root = ca(world, "root");
    let key = KeyPair::generate().expect("key");
    let mut params = CertificateParams::new(Vec::new()).expect("params");
    params.is_ca = IsCa::ExplicitNoCa;
    let leaf = params
        .clone()
        .signed_by(&key, &root.cert, &root.key)
        .expect("leaf")
        .pem();
    params.is_ca = IsCa::NoCa;
    let bare = params
        .clone()
        .self_signed(&key)
        .expect("bare certificate")
        .pem();
    match content {
        "nothing" => String::new(),
        "only a leaf certificate" => leaf,
        "the CA and a leaf certificate" => root.cert.pem() + &leaf,
        "a certificate with no basicConstraints" => bare,
        "seventeen certificates" => (0..17)
            .map(|i| ca_named(&format!("root-{i}"), None, None, None).cert.pem())
            .collect(),
        "more than 64 KiB" => root.cert.pem() + &"#\n".repeat(33 << 10),
        "the CA and a private key block" => root.cert.pem() + &root.key.serialize_pem(),
        "the CA and a truncated block" => {
            let pem = root.cert.pem();
            pem.clone() + &pem[..pem.len() / 2]
        }
        "an intermediate CA without its root" => {
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
            params
                .distinguished_name
                .push(DnType::CommonName, "intermediate");
            params
                .signed_by(&key, &root.cert, &root.key)
                .expect("intermediate")
                .pem()
        }
        other => panic!("the contract names a bundle this step cannot make: {other}"),
    }
}

#[when(
    expr = "the workload builds an operator transport on a server anchor from a bundle holding {string}"
)]
fn when_build_operator(world: &mut AnchoredPeerWorld, content: String) {
    let bundle = bundle_holding(world, &content);
    world.built = Some(
        ServerAnchor::from_pem(bundle.as_bytes())
            .map(|anchor| {
                drop(HttpTransport::operator(
                    &anchor,
                    Some("spiffe://prod/ns/auth/svc/origin"),
                ));
            })
            .map_err(AnchorError::into_error),
    );
}

#[then("the call is refused because the anchor does not vouch for the peer")]
fn then_unvouched(world: &mut AnchoredPeerWorld) {
    assert_eq!(world.outcomes.len(), 1, "exactly one call was made");
    let error = world
        .outcomes
        .first()
        .expect("one call was made")
        .as_ref()
        .expect_err("the call must be refused");
    let info = api_bones::connect::error_info(error).expect("a typed refusal");
    assert_eq!(
        info.code,
        api_bones_transport::identity::PEER_ANCHOR_REFUSED
    );
    assert_eq!(error.code, connectrpc::ErrorCode::Unavailable, "{error:?}");
}

#[then("the operator's bundle is refused")]
fn then_operator_bundle_refused(world: &mut AnchoredPeerWorld) {
    let error = world
        .built
        .as_ref()
        .expect("no anchor was built")
        .as_ref()
        .expect_err("the bundle must be refused");
    let info = api_bones::connect::error_info(error).expect("a typed refusal");
    assert_eq!(info.code, api_bones_transport::identity::UNUSABLE_ANCHOR);
}

#[then("the operator's SPIFFE ID is refused")]
fn then_operator_id_refused(world: &mut AnchoredPeerWorld) {
    assert_eq!(world.outcomes.len(), 1, "exactly one call was made");
    let error = world
        .outcomes
        .first()
        .expect("one call was made")
        .as_ref()
        .expect_err("the call must be refused");
    assert_eq!(
        error.code,
        connectrpc::ErrorCode::FailedPrecondition,
        "{error:?}"
    );
    assert_eq!(
        error.message.as_deref(),
        Some("an operator's peer is one exact SPIFFE ID"),
        "{error:?}"
    );
}

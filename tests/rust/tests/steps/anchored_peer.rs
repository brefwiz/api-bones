// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_anchored_peer.feature`.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones_rt::Instant;
use api_bones_transport::anchor::{AnchorError, ServerAnchor};
use api_bones_transport::identity::Refusal;
use api_bones_transport::{
    ClientIdentity, ClientPresentation, Deadline, HttpTransport, PeerPolicy,
};
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::client::{ClientBody, ClientTransport, full_body};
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
fn routable_ip() -> IpAddr {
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
    let key = KeyPair::generate().expect("key");
    let mut params = CertificateParams::new(Vec::new()).expect("params");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params.distinguished_name.push(DnType::CommonName, &name);
    let issuer = ca(world, &issuer);
    let cert = params
        .signed_by(&key, &issuer.cert, &issuer.key)
        .expect("intermediate");
    world.cas.insert(name, AnchoredCa { cert, key });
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
    let sent = tokio::time::timeout(CALL_TIMEOUT, transport.send(request)).await;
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
    let transport = world.transport.as_ref().expect("no anchor given");
    world.outcomes = futures_util::stream::iter(0..calls)
        .then(|_| async {
            status_of(tokio::time::timeout(CALL_TIMEOUT, transport.send(post(&url))).await).await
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

#[then("every call succeeds")]
fn then_succeeds(world: &mut AnchoredPeerWorld) {
    assert!(!world.outcomes.is_empty(), "no call was made");
    for outcome in &world.outcomes {
        assert_eq!(
            outcome.as_ref().expect("the call must succeed"),
            &200,
            "{outcome:?}"
        );
    }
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

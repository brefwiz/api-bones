// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_ambient_peer.feature`.

use std::collections::BTreeSet;
use std::net::ToSocketAddrs as _;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use api_bones::connect::Idempotency;
use api_bones_rt::Instant;
use api_bones_sdk::call::CallEnv;
use api_bones_transport::anchor::{ServerAnchor, destination_refusal};
use api_bones_transport::identity::{Refusal, in_fleet_label};
use api_bones_transport::{
    ClientIdentity, ClientPresentation, Deadline, FLEET_CONNECT_BOUND, HttpTransport, PeerPin,
    PeerPolicy, failed_to_connect,
};
use brefwiz_cucumber_steps::{assert_refused_with, record_refusal};
use bytes::Bytes;
use connectrpc::client::{ClientBody, ClientTransport, full_body};
use connectrpc::rustls::client::ResolvesClientCert;
use connectrpc::rustls::crypto::aws_lc_rs;
use connectrpc::rustls::pki_types::PrivatePkcs8KeyDer;
use connectrpc::rustls::sign::CertifiedKey;
use connectrpc::rustls::{ClientConfig, RootCertStore, SignatureScheme};
use connectrpc::{ConnectError, ErrorCode};
use cucumber::{given, then, when};
use http::Request;
use http_body_util::BodyExt as _;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair, KeyUsagePurpose, SanType};

use super::anchored_peer::{Seen, mutual_tls_acceptor, refusal_of, widget_attempt};
use super::fleet_connect_bound::source_chain;
use crate::world::{
    AmbientPeerWorld, AnchoredCa, AnchoredPeer, WorkloadApi, assert_no_workload_api,
};

/// A call that has not finished by now never will.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// The socket the ambient transport asks, which the scenarios serve.
fn socket() -> &'static std::path::Path {
    std::path::Path::new(quorumauth_spiffe_client::WORKLOAD_API_SOCKET_DEFAULT)
}

/// This host's own name, which has the shape of a workload of the fleet and
/// must resolve to an address a peer may be reached at.
pub(super) fn fleet_host() -> String {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| {
            std::process::Command::new("hostname")
                .arg("-s")
                .output()
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        })
        .expect("a host name")
        .trim()
        .to_ascii_lowercase();
    assert_eq!(
        in_fleet_label(&name),
        Some(name.as_str()),
        "the host name must be a single DNS label"
    );
    let addresses: Vec<_> = (name.as_str(), 0)
        .to_socket_addrs()
        .unwrap_or_else(|error| panic!("{name} does not resolve: {error}"))
        .collect();
    for address in &addresses {
        assert_eq!(
            destination_refusal(address.ip()),
            None,
            "{name} resolves to {address}"
        );
    }
    name
}

fn authority(name: &str) -> AnchoredCa {
    signing_with(name, &rcgen::PKCS_ECDSA_P256_SHA256)
}

fn signing_with(name: &str, algorithm: &'static rcgen::SignatureAlgorithm) -> AnchoredCa {
    let key = KeyPair::generate_for(algorithm).expect("ca key");
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params.distinguished_name.push(DnType::CommonName, name);
    let cert = params.self_signed(&key).expect("ca");
    AnchoredCa { cert, key }
}

fn leaf(issuer: &AnchoredCa, ids: &[&str], is_ca: IsCa) -> (rcgen::Certificate, KeyPair) {
    leaf_living(issuer, ids, is_ca, None)
}

/// A leaf valid from now for `lifetime`, or without a near end.
fn leaf_living(
    issuer: &AnchoredCa,
    ids: &[&str],
    is_ca: IsCa,
    lifetime: Option<Duration>,
) -> (rcgen::Certificate, KeyPair) {
    let key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::default();
    params.subject_alt_names = ids
        .iter()
        .map(|&id| SanType::URI(id.try_into().expect("uri")))
        .collect();
    params.is_ca = is_ca;
    if let Some(lifetime) = lifetime {
        let now = SystemTime::now();
        params.not_before = now.into();
        params.not_after = (now + lifetime).into();
    }
    let cert = params
        .signed_by(&key, &issuer.cert, &issuer.key)
        .expect("leaf");
    (cert, key)
}

fn workload_ca(world: &mut AmbientPeerWorld) -> &AnchoredCa {
    world.ca.get_or_insert_with(|| authority("workload"))
}

/// A leaf of `id` whose validity ended a minute ago.
fn expired_leaf(issuer: &AnchoredCa, id: &str) -> (rcgen::Certificate, KeyPair) {
    let key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::default();
    params.subject_alt_names = vec![SanType::URI(id.try_into().expect("uri"))];
    let now = SystemTime::now();
    params.not_before = (now - Duration::from_secs(3600)).into();
    params.not_after = (now - Duration::from_secs(60)).into();
    let cert = params
        .signed_by(&key, &issuer.cert, &issuer.key)
        .expect("leaf");
    (cert, key)
}

/// Mints the SVID of `id`, recording its leaf, as the Workload API states it.
fn mint(world: &mut AmbientPeerWorld, id: &str) -> Vec<u8> {
    let lifetime = world.lifetime;
    let expired = world.expired;
    let ca = workload_ca(world);
    let (cert, key) = if expired {
        expired_leaf(ca, id)
    } else {
        leaf_living(ca, &[id], IsCa::NoCa, lifetime)
    };
    let mut bundle = ca.cert.der().to_vec();
    bundle.extend_from_slice(&world.other_roots);
    let response = WorkloadApi::response(id, cert.der(), &key.serialize_der(), &bundle);
    world.svids.insert(id.to_owned(), cert.der().to_vec());
    response
}

#[given(expr = "a Workload API issuing the SVID {string}")]
async fn given_workload_api(world: &mut AmbientPeerWorld, id: String) {
    let response = mint(world, &id);
    world.api = Some(WorkloadApi::start(socket(), response));
}

#[given(expr = "a Workload API issuing the SVID {string} for {int} seconds")]
async fn given_short_lived(world: &mut AmbientPeerWorld, id: String, seconds: u64) {
    world.lifetime = Some(Duration::from_secs(seconds));
    given_workload_api(world, id).await;
}

#[given(expr = "a Workload API issuing an expired SVID {string}")]
async fn given_expired(world: &mut AmbientPeerWorld, id: String) {
    world.expired = true;
    given_workload_api(world, id).await;
}

#[when(expr = "a Workload API starts issuing the SVID {string}")]
async fn when_workload_api_starts(world: &mut AmbientPeerWorld, id: String) {
    given_workload_api(world, id).await;
}

#[given("a workload bundle signed with ECDSA P-384")]
fn given_p384_bundle(world: &mut AmbientPeerWorld) {
    world.ca = Some(signing_with("workload", &rcgen::PKCS_ECDSA_P384_SHA384));
}

/// A bundle of `roots` authorities: the one issuing the scenario's leaves and
/// others of distinct names.
#[given(expr = "a workload bundle holding {int} roots")]
fn given_bundle_of(world: &mut AmbientPeerWorld, roots: usize) {
    world.other_roots = (1..roots)
        .flat_map(|n| authority(&format!("other-{n}")).cert.der().to_vec())
        .collect();
}

#[given(expr = "a fleet peer {string} that accepts connections and never answers")]
async fn given_silent_peer(world: &mut AmbientPeerWorld, name: String) {
    world
        .peers
        .insert(name, AnchoredPeer::silent("0.0.0.0").await);
}

#[given(expr = "the fleet peer {string} closes each connection after a call")]
fn given_closing_peer(world: &mut AmbientPeerWorld, name: String) {
    let log = &peer(world, &name).log;
    log.close_after_call.store(true, Ordering::SeqCst);
}

#[given("no Workload API")]
fn given_no_workload_api(world: &mut AmbientPeerWorld) {
    world.api = None;
    assert_no_workload_api(socket());
}

#[given(expr = "a fleet peer {string} presenting {string}")]
async fn given_peer(world: &mut AmbientPeerWorld, name: String, certificate: String) {
    const OWN_NAME: &str = "spiffe://prod/svc/origin";
    let ca = workload_ca(world);
    let outside = authority("outside");
    let (cert, key) = match certificate.as_str() {
        "two identities" => leaf(ca, &[OWN_NAME, "spiffe://prod/svc/other"], IsCa::NoCa),
        "a certificate authority as its leaf" => {
            leaf(ca, &[OWN_NAME], IsCa::Ca(BasicConstraints::Unconstrained))
        }
        "a chain outside the workload's bundle" => leaf(&outside, &[OWN_NAME], IsCa::NoCa),
        other => {
            let id = other
                .strip_prefix("the identity ")
                .unwrap_or_else(|| panic!("the contract names no certificate {other:?}"));
            leaf(ca, &[id], IsCa::NoCa)
        }
    };
    let acceptor = mutual_tls_acceptor(&ca.cert, &cert, &key);
    world
        .peers
        .insert(name, AnchoredPeer::start("0.0.0.0", acceptor).await);
}

/// Accepts one identity and records who each ask said the caller was.
struct Recorded {
    accepts: String,
    asked: Arc<Mutex<Vec<Option<String>>>>,
}

impl PeerPolicy for Recorded {
    fn accepted(&self, own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        self.asked
            .lock()
            .expect("asked")
            .push(own.map(str::to_owned));
        Ok(BTreeSet::from([self.accepts.clone()]))
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        Ok(())
    }
}

fn ambient(world: &AmbientPeerWorld) -> HttpTransport {
    HttpTransport::ambient_with(Arc::new(Recorded {
        accepts: world.accepts.clone(),
        asked: Arc::clone(&world.asked),
    }))
}

#[given(expr = "an ambient transport whose policy accepts {string}")]
fn given_transport(world: &mut AmbientPeerWorld, id: String) {
    world.accepts = id;
    world.transport = Some(ambient(world));
    world.env = Some(CallEnv::anonymous());
}

fn peer<'a>(world: &'a AmbientPeerWorld, name: &str) -> &'a AnchoredPeer {
    world
        .peers
        .get(name)
        .unwrap_or_else(|| panic!("the contract names no peer {name:?}"))
}

fn post(url: &str) -> Request<ClientBody> {
    Request::post(url)
        .header("content-type", "application/json")
        .body(full_body(Bytes::from_static(b"{}")))
        .expect("request")
}

fn peer_url(world: &AmbientPeerWorld, name: &str) -> String {
    format!("https://{}:{}/", fleet_host(), peer(world, name).port)
}

pub(super) async fn status_of(
    sent: Result<http::Response<<HttpTransport as ClientTransport>::ResponseBody>, ConnectError>,
) -> Result<u16, ConnectError> {
    let response = sent?;
    let status = response.status().as_u16();
    tokio::time::timeout(CALL_TIMEOUT, response.into_body().collect())
        .await
        .expect("the body did not finish")
        .map_err(|error| ConnectError::internal(error.to_string()))?;
    Ok(status)
}

pub(super) fn bounded(mut request: Request<ClientBody>) -> Request<ClientBody> {
    request
        .extensions_mut()
        .insert(Deadline(Instant::now() + CALL_TIMEOUT));
    request
}

fn transport(world: &AmbientPeerWorld) -> &HttpTransport {
    world.transport.as_ref().expect("no transport given")
}

/// A refused call must be asserted by the scenario.
pub(super) fn record<T>(
    world: &mut impl brefwiz_cucumber_steps::RefusalLedger,
    outcome: &Result<T, ConnectError>,
) {
    if let Err(error) = outcome {
        let code = api_bones::connect::error_info(error).map(|info| info.code.clone());
        record_refusal(world, format!("{:?} {code:?}", error.code));
    }
}

/// Sends `request` on the scenario's ambient transport and keeps how it ended.
async fn call_peer(world: &mut AmbientPeerWorld, request: Request<ClientBody>) {
    let sent = world
        .transport
        .as_ref()
        .expect("no transport given")
        .send(bounded(request))
        .await;
    let outcome = status_of(sent).await;
    record(world, &outcome);
    world.outcome = Some(outcome);
}

#[when(expr = "the workload calls the fleet peer {string}")]
async fn when_call(world: &mut AmbientPeerWorld, name: String) {
    let request = post(&peer_url(world, &name));
    call_peer(world, request).await;
}

#[when(expr = "a clone of the transport calls the fleet peer {string}")]
async fn when_clone_calls(world: &mut AmbientPeerWorld, name: String) {
    let request = post(&peer_url(world, &name));
    let clone = world.transport.clone();
    let sent = clone
        .as_ref()
        .expect("no transport given")
        .send(bounded(request))
        .await;
    let outcome = status_of(sent).await;
    record(world, &outcome);
    world.outcome = Some(outcome);
}

#[when(expr = "another ambient transport calls the fleet peer {string}")]
async fn when_other_calls(world: &mut AmbientPeerWorld, name: String) {
    let request = post(&peer_url(world, &name));
    world.second_transport = Some(ambient(world));
    let sent = world
        .second_transport
        .as_ref()
        .expect("a second transport")
        .send(bounded(request))
        .await;
    let outcome = status_of(sent).await;
    record(world, &outcome);
    world.outcome = Some(outcome);
}

#[when(expr = "the workload calls the URL {string}")]
async fn when_call_url(world: &mut AmbientPeerWorld, url: String) {
    let request = post(&url);
    call_peer(world, request).await;
}

#[when(expr = "the workload calls the fleet peer {string} presenting a client identity of its own")]
async fn when_call_presenting(world: &mut AmbientPeerWorld, name: String) {
    let mut request = post(&peer_url(world, &name));
    let ca = workload_ca(world);
    let (cert, key) = leaf(ca, &["spiffe://prod/svc/own"], IsCa::NoCa);
    let anchor = ServerAnchor::from_pem(ca.cert.pem().as_bytes()).expect("anchor");
    let identity = ClientIdentity::from_pem(cert.pem().as_bytes(), key.serialize_pem().as_bytes())
        .expect("identity");
    request
        .extensions_mut()
        .insert(ClientPresentation::new(&anchor, &identity));
    call_peer(world, request).await;
}

#[when(expr = "the Workload API rotates the SVID to {string}")]
fn when_rotate(world: &mut AmbientPeerWorld, id: String) {
    let response = mint(world, &id);
    world.rotated = Some(world.svids[&id].clone());
    world
        .api
        .as_ref()
        .expect("no Workload API")
        .rotate(response);
}

#[when(expr = "the workload calls the fleet peer {string} until it opens a new connection")]
async fn when_call_until_rotated(world: &mut AmbientPeerWorld, name: String) {
    let expected = world.rotated.clone().expect("no rotation");
    let url = peer_url(world, &name);
    let waited = Instant::now();
    loop {
        let request = post(&url);
        call_peer(world, request).await;
        let ended = world.outcome.as_ref().expect("no call was made");
        assert!(matches!(ended, Ok(200)), "{ended:?}");
        let presented = peer(world, &name)
            .log
            .presented
            .lock()
            .expect("log")
            .clone();
        if presented.last() == Some(&expected) {
            break;
        }
        assert!(
            waited.elapsed() < CALL_TIMEOUT,
            "the rotated SVID was never presented"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[when(expr = "the workload calls the fleet peer {string} pinning the peer {string}")]
async fn when_call_pinning(world: &mut AmbientPeerWorld, name: String, id: String) {
    let mut request = post(&peer_url(world, &name));
    let ids = Arc::new(BTreeSet::from([id]));
    request
        .extensions_mut()
        .insert(PeerPin::new(ids).expect("pin"));
    call_peer(world, request).await;
}

#[when(expr = "the workload starts a call the fleet peer {string} holds")]
async fn when_call_held(world: &mut AmbientPeerWorld, name: String) {
    let log = Arc::clone(&peer(world, &name).log);
    log.hold_next.store(true, Ordering::SeqCst);
    let request = post(&peer_url(world, &name));
    let caller = transport(world).clone();
    let call = tokio::spawn(async move {
        let sent = caller.send(bounded(request)).await;
        status_of(sent).await
    });
    tokio::time::timeout(CALL_TIMEOUT, async {
        while log.requests.lock().expect("log").is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the held call never arrived");
    world.held = Some((name, call));
}

#[when(expr = "the fleet peer {string} answers the held call")]
fn when_answer_held(world: &mut AmbientPeerWorld, name: String) {
    let (held_by, call) = world.held.as_ref().expect("no call is held");
    assert_eq!(held_by, &name);
    assert!(!call.is_finished(), "the call ended before it was answered");
    peer(world, &name).log.release.notify_one();
}

#[when(expr = "the Workload API delivers nothing for {int} seconds")]
async fn when_silence(_world: &mut AmbientPeerWorld, seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

#[then("the held call succeeds")]
async fn then_held_succeeds(world: &mut AmbientPeerWorld) {
    let (_, call) = world.held.take().expect("no call is held");
    let ended = call.await.expect("the held call");
    assert!(matches!(ended, Ok(200)), "{ended:?}");
}

#[then("the ambient call fails to connect at the fleet connect bound")]
fn then_bounded(world: &mut AmbientPeerWorld) {
    let ended = world.outcome.as_ref().expect("no call was made");
    let error = ended.as_ref().expect_err("the call must fail");
    assert!(failed_to_connect(error), "{error:?}");
    let bound = format!("did not complete within {FLEET_CONNECT_BOUND:?}");
    let message = source_chain(error);
    assert!(message.contains(&bound), "{message}");
    assert_refused_with(world, "Unavailable");
}

#[then(
    expr = "the fleet peer {string} completed at least {int} full handshakes and no resumed one"
)]
async fn then_no_resumption(world: &mut AmbientPeerWorld, name: String, full: usize) {
    let log = &peer(world, &name).log;
    let waited = Instant::now();
    while log.full_handshakes.load(Ordering::SeqCst) < full {
        assert_eq!(log.resumed_handshakes.load(Ordering::SeqCst), 0);
        assert!(waited.elapsed() < CALL_TIMEOUT, "no replacement handshake");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(log.resumed_handshakes.load(Ordering::SeqCst), 0);
}

/// Answers every handshake with the certificate the scenario last issued.
#[derive(Debug)]
struct Renewable(Arc<Mutex<Arc<CertifiedKey>>>);

impl ResolvesClientCert for Renewable {
    fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0.lock().expect("certificate")))
    }

    fn has_certs(&self) -> bool {
        true
    }
}

fn certified(world: &mut AmbientPeerWorld, id: &str) -> Arc<CertifiedKey> {
    let (cert, key) = leaf(workload_ca(world), &[id], IsCa::NoCa);
    let key = PrivatePkcs8KeyDer::from(key.serialize_der());
    let signer = aws_lc_rs::default_provider()
        .key_provider
        .load_private_key(key.into())
        .expect("signing key");
    Arc::new(CertifiedKey::new(vec![cert.der().clone()], signer))
}

#[given(expr = "a fleet transport whose client certificate names {string}")]
fn given_fleet_certificate(world: &mut AmbientPeerWorld, id: String) {
    let current = Arc::new(Mutex::new(certified(world, &id)));
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_root_certificates(RootCertStore::empty())
        .with_client_cert_resolver(Arc::new(Renewable(Arc::clone(&current))));
    world.certificate = Some(current);
    world.transport = Some(HttpTransport::fleet(Arc::new(config)));
}

#[when(expr = "the client certificate is renewed to name {string}")]
fn when_renewed(world: &mut AmbientPeerWorld, id: String) {
    let renewed = certified(world, &id);
    let current = world.certificate.as_ref().expect("no certificate given");
    *current.lock().expect("certificate") = renewed;
}

/// The anchor, certificate and key PEMs of a client identity naming `id`.
fn client_pems(world: &mut AmbientPeerWorld, id: &str) -> (ServerAnchor, String, String) {
    let ca = workload_ca(world);
    let (cert, key) = leaf(ca, &[id], IsCa::NoCa);
    let anchor = ServerAnchor::from_pem(ca.cert.pem().as_bytes()).expect("anchor");
    (anchor, cert.pem(), key.serialize_pem())
}

#[given(expr = "a transport presenting a client identity that names {string}")]
fn given_presenting(world: &mut AmbientPeerWorld, id: String) {
    let (anchor, cert, key) = client_pems(world, &id);
    let identity = ClientIdentity::from_pem(cert.as_bytes(), key.as_bytes()).expect("identity");
    world.transport = Some(HttpTransport::presenting(&anchor, &identity));
}

#[given(expr = "a call environment presenting a client identity that names {string}")]
fn given_presenting_env(world: &mut AmbientPeerWorld, id: String) {
    let (anchor, cert, key) = client_pems(world, &id);
    let identity = ClientIdentity::from_pem(cert.as_bytes(), key.as_bytes()).expect("identity");
    let presentation = ClientPresentation::new(&anchor, &identity);
    world.env = Some(CallEnv::anonymous().presenting(presentation));
}

#[given("an anchored transport presenting no client identity")]
fn given_anchored(world: &mut AmbientPeerWorld) {
    let ca = workload_ca(world);
    let anchor = ServerAnchor::from_pem(ca.cert.pem().as_bytes()).expect("anchor");
    world.transport = Some(HttpTransport::anchored(&anchor));
    world.env = Some(CallEnv::anonymous());
}

#[when("the workload asks the call environment for its own SPIFFE ID")]
fn when_env_own_id(world: &mut AmbientPeerWorld) {
    let env = world.env.as_ref().expect("no call environment given");
    let answer = CallEnv::own_spiffe_id(env);
    record(world, &answer);
    match answer {
        Ok(named) => world.own_id = named,
        Err(error) => world.outcome = Some(Err(error)),
    }
}

#[then(expr = "the call environment names the workload {string}")]
fn then_env_names(world: &mut AmbientPeerWorld, id: String) {
    assert_eq!(world.own_id.as_deref(), Some(id.as_str()));
}

#[then("the transport names no workload")]
fn then_names_none(world: &mut AmbientPeerWorld) {
    assert!(world.outcome.is_none(), "{:?}", world.outcome);
    assert_eq!(world.own_id, None);
}

#[then("the call environment names no workload")]
fn then_env_names_none(world: &mut AmbientPeerWorld) {
    assert!(world.outcome.is_none(), "{:?}", world.outcome);
    assert_eq!(world.own_id, None);
}

#[when("the workload asks the transport for its own SPIFFE ID")]
async fn when_own_id(world: &mut AmbientPeerWorld) {
    let answer = transport(world).own_spiffe_id().await;
    record(world, &answer);
    match answer {
        Ok(named) => world.own_id = named,
        Err(error) => world.outcome = Some(Err(error)),
    }
}

#[then(expr = "the transport names the workload {string}")]
fn then_names(world: &mut AmbientPeerWorld, id: String) {
    assert_eq!(world.own_id.as_deref(), Some(id.as_str()));
}

#[then(expr = "the transport comes to name the workload {string}")]
async fn then_comes_to_name(world: &mut AmbientPeerWorld, id: String) {
    let waited = Instant::now();
    loop {
        let own = transport(world).own_spiffe_id().await.expect("own id");
        if own.as_deref() == Some(id.as_str()) {
            break;
        }
        assert!(waited.elapsed() < CALL_TIMEOUT, "still named {own:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[then("the ambient call succeeds")]
fn then_succeeds(world: &mut AmbientPeerWorld) {
    let ended = world.outcome.as_ref().expect("no call was made");
    assert!(matches!(ended, Ok(200)), "{ended:?}");
}

#[then(expr = "the ambient call is refused with {string}")]
fn then_refused(world: &mut AmbientPeerWorld, code: String) {
    let ended = world.outcome.as_ref().expect("no call was made");
    let error = ended.as_ref().expect_err("the call must be refused");
    let info = api_bones::connect::error_info(error).expect("a typed refusal");
    assert_eq!(
        (info.code.as_str(), info.emitter.as_str()),
        (code.as_str(), "bones"),
        "{error:?}"
    );
    assert_refused_with(world, &code);
}

#[then("the ambient call fails its precondition")]
fn then_precondition(world: &mut AmbientPeerWorld) {
    let ended = world.outcome.as_ref().expect("no call was made");
    let error = ended.as_ref().expect_err("the call must be refused");
    assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
    assert_refused_with(world, "FailedPrecondition");
}

#[then(expr = "the fleet peer {string} was presented the SVID {string}")]
fn then_presented(world: &mut AmbientPeerWorld, name: String, id: String) {
    let presented = peer(world, &name).log.presented.lock().expect("log");
    assert_eq!(presented.last(), Some(&world.svids[&id]));
}

#[then(expr = "the peer policy was told the caller is {string}")]
fn then_told(world: &mut AmbientPeerWorld, id: String) {
    let asked = world.asked.lock().expect("asked");
    assert_eq!(asked.last(), Some(&Some(id)));
}

#[then(expr = "the fleet peer {string} received no request")]
fn then_no_request(world: &mut AmbientPeerWorld, name: String) {
    let requests = peer(world, &name).log.requests.lock().expect("log");
    assert!(requests.is_empty(), "{requests:?}");
}

#[then(expr = "the fleet peer {string} accepted {int} connections")]
fn then_connections(world: &mut AmbientPeerWorld, name: String, count: usize) {
    assert_eq!(
        peer(world, &name).log.connections.load(Ordering::SeqCst),
        count
    );
}

#[when(expr = "a generated client gets a widget from the fleet peer {string}")]
async fn when_get_widget(world: &mut AmbientPeerWorld, name: String) {
    let url = format!("https://{}:{}", fleet_host(), peer(world, &name).port);
    let (config, bound) = world
        .env
        .as_ref()
        .expect("no client environment given")
        .at(&url)
        .expect("an https peer is bound");
    world.env = Some(bound);
    let seen = Seen::default();
    let attempt = widget_attempt(transport(world).clone(), config, Arc::clone(&seen));
    let ended = world
        .env
        .as_ref()
        .expect("a bound environment")
        .call("contract.v1.WidgetsService", "GetWidget")
        .unary(Idempotency::NonIdempotent, attempt)
        .await;
    let outcome = ended
        .map(|()| 200)
        .map_err(|unsent| refusal_of(unsent, &seen));
    record(world, &outcome);
    world.outcome = Some(outcome);
}

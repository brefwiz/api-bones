// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_server_only_peer.feature`.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use api_bones_transport::anchor::ServerAnchor;
use api_bones_transport::{ClientIdentity, ClientPresentation, CookieJar, HttpTransport, PeerPin};
use brefwiz_cucumber_steps::assert_refused_with;
use bytes::Bytes;
use connectrpc::client::{ClientBody, ClientTransport, full_body};
use connectrpc::{ErrorCode, rustls};
use cucumber::{given, then, when};
use http::Request;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair, SanType};

use super::ambient_peer::{bounded, record, status_of};
use super::anchored_peer::routable_ip;
use crate::world::{AnchoredPeer, ServerOnlyWorld};

/// The credential value of this run.
fn credential() -> String {
    format!("server-only-{}", std::process::id())
}

/// The `authorization` the caller sends.
fn authorization() -> String {
    format!("Bearer {}", credential())
}

struct Root {
    cert: rcgen::Certificate,
    key: KeyPair,
}

fn authority(name: &str, issuer: Option<&Root>, spiffe: Option<&str>) -> Root {
    let key = KeyPair::generate().expect("ca key");
    let mut params = CertificateParams::new(Vec::new()).expect("ca params");
    params.distinguished_name.push(DnType::CommonName, name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    if let Some(id) = spiffe {
        params.subject_alt_names = vec![uri(id)];
    }
    let cert = match issuer {
        Some(issuer) => params.signed_by(&key, &issuer.cert, &issuer.key),
        None => params.self_signed(&key),
    }
    .expect("ca cert");
    Root { cert, key }
}

fn uri(id: &str) -> SanType {
    SanType::URI(id.try_into().expect("uri"))
}

/// The CA generated for this run, which `SSL_CERT_FILE` names from the first
/// use on.
fn platform_root() -> &'static Root {
    static ROOT: OnceLock<Root> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = authority("server-only test root", None, None);
        let path =
            std::env::temp_dir().join(format!("api-bones-server-only-{}.pem", std::process::id()));
        std::fs::write(&path, root.cert.pem()).expect("write root");
        // SAFETY: the runtime is current-thread, scenarios run one at a time,
        // and no transport, whose driver threads could read the environment,
        // has been built yet.
        unsafe {
            std::env::set_var("SSL_CERT_FILE", &path);
            std::env::remove_var("SSL_CERT_DIR");
        }
        root
    })
}

/// A server presenting a leaf for `names` signed by `issuer`, then `beside`.
/// It asks for a client certificate of the test CA and serves a caller that has
/// none, so that one presented is seen.
fn acceptor(
    issuer: &Root,
    names: Vec<SanType>,
    beside: Option<&Root>,
) -> tokio_rustls::TlsAcceptor {
    let root = platform_root();
    let leaf_key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::new(Vec::new()).expect("leaf params");
    params.subject_alt_names = names;
    let leaf = params
        .signed_by(&leaf_key, &issuer.cert, &issuer.key)
        .expect("leaf");
    let mut chain = vec![leaf.der().clone()];
    chain.extend(beside.map(|ca| ca.cert.der().clone()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(root.cert.der().clone()).expect("root");
    let clients = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::clone(&provider),
    )
    .allow_unauthenticated()
    .build()
    .expect("client verifier");
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der());
    let mut server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_client_cert_verifier(clients)
        .with_single_cert(chain, key.into())
        .expect("server config");
    server.alpn_protocols = vec![b"h2".to_vec()];
    tokio_rustls::TlsAcceptor::from(Arc::new(server))
}

fn peer<'a>(world: &'a ServerOnlyWorld, name: &str) -> &'a AnchoredPeer {
    world
        .peers
        .get(name)
        .unwrap_or_else(|| panic!("the contract names no server {name:?}"))
}

fn url(world: &ServerOnlyWorld, name: &str) -> String {
    format!("https://{}:{}/", routable_ip(), peer(world, name).port)
}

fn post(url: &str) -> Request<ClientBody> {
    Request::post(url)
        .header("content-type", "application/json")
        .header("authorization", authorization())
        .body(full_body(Bytes::from_static(b"{}")))
        .expect("request")
}

async fn send(world: &mut ServerOnlyWorld, request: Request<ClientBody>) {
    let sent = world
        .transport
        .as_ref()
        .expect("no transport given")
        .send(bounded(request))
        .await;
    record(world, &sent);
    match sent {
        Ok(response) => world.outcome = Some(status_of(Ok(response)).await),
        Err(error) => world.outcome = Some(Err(error)),
    }
}

#[given(expr = "a server {string} under a platform root")]
async fn given_server(world: &mut ServerOnlyWorld, name: String) {
    let ip = routable_ip();
    let acceptor = acceptor(platform_root(), vec![SanType::IpAddress(ip)], None);
    serve(world, name, ip, acceptor).await;
}

#[given(expr = "a server {string} on the loopback under a platform root")]
async fn given_loopback_server(world: &mut ServerOnlyWorld, name: String) {
    let ip = IpAddr::from([127, 0, 0, 1]);
    let acceptor = acceptor(platform_root(), vec![SanType::IpAddress(ip)], None);
    serve(world, name, ip, acceptor).await;
}

#[given(expr = "a server {string} certified by a CA outside the platform roots")]
async fn given_foreign_server(world: &mut ServerOnlyWorld, name: String) {
    let ip = routable_ip();
    let foreign = authority("foreign root", None, None);
    let acceptor = acceptor(&foreign, vec![SanType::IpAddress(ip)], None);
    serve(world, name, ip, acceptor).await;
}

#[given(expr = "a server {string} certified under a platform root for another host")]
async fn given_misnamed_server(world: &mut ServerOnlyWorld, name: String) {
    let other = SanType::DnsName("other.example".try_into().expect("name"));
    let acceptor = acceptor(platform_root(), vec![other], None);
    serve(world, name, routable_ip(), acceptor).await;
}

#[given(expr = "a server {string} certified under a platform root for its host and a SPIFFE ID")]
async fn given_workload_server(world: &mut ServerOnlyWorld, name: String) {
    let ip = routable_ip();
    let names = vec![SanType::IpAddress(ip), uri("spiffe://td/o/A/svc/peer")];
    let acceptor = acceptor(platform_root(), names, None);
    serve(world, name, ip, acceptor).await;
}

#[given(expr = "a server {string} certified under an intermediate that names a SPIFFE ID")]
async fn given_workload_issued_server(world: &mut ServerOnlyWorld, name: String) {
    let ip = routable_ip();
    let intermediate = authority(
        "workload intermediate",
        Some(platform_root()),
        Some("spiffe://td/o/A/svc/ca"),
    );
    let acceptor = acceptor(
        &intermediate,
        vec![SanType::IpAddress(ip)],
        Some(&intermediate),
    );
    serve(world, name, ip, acceptor).await;
}

async fn serve(
    world: &mut ServerOnlyWorld,
    name: String,
    ip: IpAddr,
    acceptor: tokio_rustls::TlsAcceptor,
) {
    let server = AnchoredPeer::start(&ip.to_string(), acceptor).await;
    world.peers.insert(name, server);
}

#[given(expr = "a server-only transport for the server {string}")]
fn given_transport(world: &mut ServerOnlyWorld, name: String) {
    let authority = format!("{}:{}", routable_ip(), peer(world, &name).port);
    world.transport = Some(HttpTransport::server_only(&authority));
}

#[given(expr = "a server-only transport for the loopback server {string}")]
fn given_loopback_transport(world: &mut ServerOnlyWorld, name: String) {
    let authority = format!("127.0.0.1:{}", peer(world, &name).port);
    world.transport = Some(HttpTransport::server_only(&authority));
}

#[given(expr = "a server-only transport for the authority {string}")]
fn given_authority_transport(world: &mut ServerOnlyWorld, authority: String) {
    world.transport = Some(HttpTransport::server_only(&authority));
}

#[when(expr = "a new server-only transport for the server {string} calls it")]
async fn when_call_anew(world: &mut ServerOnlyWorld, name: String) {
    given_transport(world, name.clone());
    let url = url(world, &name);
    send(world, post(&url)).await;
}

#[when(expr = "the caller calls the loopback server {string}")]
async fn when_call_loopback(world: &mut ServerOnlyWorld, name: String) {
    let url = url(world, &name).replacen(&routable_ip().to_string(), "127.0.0.1", 1);
    send(world, post(&url)).await;
}

#[when(expr = "the caller calls the server {string} over http")]
async fn when_call_cleartext(world: &mut ServerOnlyWorld, name: String) {
    let url = url(world, &name).replacen("https://", "http://", 1);
    send(world, post(&url)).await;
}

#[when(expr = "the caller calls the server {string} with userinfo")]
async fn when_call_userinfo(world: &mut ServerOnlyWorld, name: String) {
    let url = url(world, &name).replacen("https://", "https://user@", 1);
    send(world, post(&url)).await;
}

#[when(expr = "the caller calls the server {string} with its authorization")]
async fn when_call(world: &mut ServerOnlyWorld, name: String) {
    let url = url(world, &name);
    send(world, post(&url)).await;
}

#[when(expr = "the caller calls another host on the port of {string}")]
async fn when_call_other_host(world: &mut ServerOnlyWorld, name: String) {
    let url = format!("https://other.example:{}/", peer(world, &name).port);
    send(world, post(&url)).await;
}

/// A client identity of this run and the anchor it would be presented under.
fn client_identity() -> (ServerAnchor, ClientIdentity) {
    let root = platform_root();
    let anchor = ServerAnchor::from_pem(root.cert.pem().as_bytes()).expect("anchor");
    let key = KeyPair::generate().expect("key");
    let leaf = CertificateParams::new(vec!["client.test".to_owned()])
        .expect("params")
        .signed_by(&key, &root.cert, &root.key)
        .expect("leaf");
    let identity = ClientIdentity::from_pem(leaf.pem().as_bytes(), key.serialize_pem().as_bytes())
        .expect("identity");
    (anchor, identity)
}

#[when(expr = "the caller calls the server {string} also carrying {string}")]
async fn when_call_carrying(world: &mut ServerOnlyWorld, name: String, carried: String) {
    let mut request = post(&url(world, &name));
    match carried.as_str() {
        "client presentation" => {
            let (anchor, identity) = client_identity();
            request
                .extensions_mut()
                .insert(ClientPresentation::new(&anchor, &identity));
        }
        "pinned peer set" => {
            let ids = BTreeSet::from(["spiffe://td/o/A/svc/peer".to_owned()]);
            request
                .extensions_mut()
                .insert(PeerPin::new(Arc::new(ids)).expect("pin"));
        }
        "cookie jar of another origin" => {
            let jar = CookieJar::new("https://billing.prod.svc:8200").expect("jar");
            request.extensions_mut().insert(jar);
        }
        header => {
            request.headers_mut().insert(
                http::HeaderName::from_bytes(header.as_bytes()).expect("header name"),
                http::HeaderValue::try_from(self::credential()).expect("header value"),
            );
        }
    }
    send(world, request).await;
}

#[then("the server-only call succeeds")]
fn then_succeeds(world: &mut ServerOnlyWorld) {
    let outcome = world.outcome.as_ref().expect("no call was made");
    assert!(matches!(outcome, Ok(200)), "{outcome:?}");
}

#[then(expr = "the server-only call is refused with {string}")]
fn then_refused(world: &mut ServerOnlyWorld, code: String) {
    let error = world
        .outcome
        .as_ref()
        .expect("no call was made")
        .as_ref()
        .expect_err("the call must be refused");
    let info = api_bones::connect::error_info(error).expect("a typed refusal");
    assert_eq!(info.code.as_str(), code, "{error:?}");
    assert_refused_with(world, &code);
}

#[then("the server-only call fails its precondition")]
fn then_precondition(world: &mut ServerOnlyWorld) {
    let error = world
        .outcome
        .as_ref()
        .expect("no call was made")
        .as_ref()
        .expect_err("the call must be refused");
    assert_eq!(error.code, ErrorCode::FailedPrecondition, "{error:?}");
    assert_refused_with(world, "FailedPrecondition");
}

#[then(expr = "the server {string} received the caller's authorization")]
fn then_authorization(world: &mut ServerOnlyWorld, name: String) {
    let requests = peer(world, &name).log.requests.lock().expect("log");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]
            .get("authorization")
            .map(http::HeaderValue::as_bytes),
        Some(authorization().as_bytes())
    );
}

#[then(expr = "the server {string} was presented no client certificate")]
fn then_no_certificate(world: &mut ServerOnlyWorld, name: String) {
    let log = &peer(world, &name).log;
    assert_eq!(log.full_handshakes.load(Ordering::SeqCst), 1);
    assert!(log.presented.lock().expect("log").is_empty());
}

#[then(expr = "the server {string} completed {int} full handshakes and no resumed one")]
fn then_full_handshakes(world: &mut ServerOnlyWorld, name: String, count: usize) {
    let log = &peer(world, &name).log;
    assert_eq!(log.full_handshakes.load(Ordering::SeqCst), count);
    assert_eq!(log.resumed_handshakes.load(Ordering::SeqCst), 0);
}

#[then(expr = "the server {string} received no request")]
fn then_no_request(world: &mut ServerOnlyWorld, name: String) {
    assert!(
        peer(world, &name)
            .log
            .requests
            .lock()
            .expect("log")
            .is_empty()
    );
}

#[then(expr = "the server {string} accepted no connection")]
fn then_untouched(world: &mut ServerOnlyWorld, name: String) {
    assert_eq!(peer(world, &name).log.connections.load(Ordering::SeqCst), 0);
}

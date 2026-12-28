// SPDX-License-Identifier: MIT
//! What `HttpTransport::ambient_with` refuses before it dials, and whose
//! connections it shares.

use std::collections::BTreeSet;

use api_bones::connect::error_info;
use bytes::Bytes;
use connectrpc::client::full_body;
use rcgen::{BasicConstraints, Certificate, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};

use super::*;

struct Refusing;

impl PeerPolicy for Refusing {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(BTreeSet::new())
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        Ok(())
    }
}

fn ambient() -> HttpTransport {
    HttpTransport::ambient_with(Arc::new(Refusing))
}

fn request(uri: &str) -> Request<ClientBody> {
    Request::post(uri)
        .body(full_body(Bytes::new()))
        .expect("request")
}

async fn refusal(transport: &HttpTransport, request: Request<ClientBody>) -> ConnectError {
    let Err(error) = transport.send(request).await else {
        panic!("the request was sent");
    };
    error
}

fn code(error: &ConnectError) -> String {
    error_info(error).expect("a typed refusal").code.clone()
}

/// A self-signed CA and its key.
fn authority() -> (Certificate, KeyPair) {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca = ca.self_signed(&ca_key).expect("ca");
    (ca, ca_key)
}

fn presentation() -> ClientPresentation {
    let (ca, ca_key) = authority();
    let key = KeyPair::generate().expect("leaf key");
    let leaf = CertificateParams::default()
        .signed_by(&key, &ca, &ca_key)
        .expect("leaf");
    let anchor = ServerAnchor::from_pem(ca.pem().as_bytes()).expect("anchor");
    let identity = ClientIdentity::from_pem(leaf.pem().as_bytes(), key.serialize_pem().as_bytes())
        .expect("identity");
    ClientPresentation::new(&anchor, &identity)
}

#[tokio::test]
async fn only_https_to_a_workload_of_the_fleet_is_dialed() {
    let transport = ambient();
    for uri in [
        "http://origin/a.v1.B/C",
        "http://example.com/a.v1.B/C",
        "https://user@origin/a.v1.B/C",
        "https://localhost/a.v1.B/C",
        "https://127.0.0.1/a.v1.B/C",
        "https://[::1]/a.v1.B/C",
        "https://169.254.169.254/latest",
        "https://metadata.google.internal/a",
        "https://example.com/a.v1.B/C",
    ] {
        let error = refusal(&transport, request(uri)).await;
        assert_eq!(code(&error), "PEER_DESTINATION_REFUSED", "{uri}");
    }
}

#[tokio::test]
async fn a_workload_is_not_reached_without_a_workload_api() {
    let source = Source::at_for_test("unix:///nonexistent/agent.sock");
    let transport = HttpTransport::ambient_over(source, Arc::new(Refusing));
    let error = refusal(&transport, request("https://origin.ns.svc/a.v1.B/C")).await;
    assert_eq!(code(&error), "WORKLOAD_IDENTITY_UNAVAILABLE", "{error:?}");
}

/// A self-signed client leaf and its key, made for the test.
fn client_leaf(ids: &[&str]) -> (Certificate, KeyPair) {
    let key = KeyPair::generate().expect("key");
    let mut params = CertificateParams::default();
    params.subject_alt_names = ids
        .iter()
        .map(|&id| rcgen::SanType::URI(id.try_into().expect("uri")))
        .collect();
    let certificate = params.self_signed(&key).expect("leaf");
    (certificate, key)
}

#[tokio::test]
async fn a_tls_configuration_names_the_one_spiffe_id_of_its_client_leaf() {
    use connectrpc::rustls::pki_types::PrivatePkcs8KeyDer;
    use connectrpc::rustls::{ClientConfig, RootCertStore};

    const OWN: &str = "spiffe://prod/svc/own";
    let builder = || {
        ClientConfig::builder_with_provider(Arc::new(
            connectrpc::rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_root_certificates(RootCertStore::empty())
    };
    for (ids, named) in [
        (&[OWN][..], Some(OWN)),
        (&[][..], None),
        (&[OWN, "spiffe://prod/svc/other"][..], None),
    ] {
        let (certificate, key) = client_leaf(ids);
        let config = builder()
            .with_client_auth_cert(
                vec![certificate.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .expect("client certificate");
        let transport = HttpTransport::fleet(Arc::new(config));
        let own = transport.own_spiffe_id().await.expect("no read");
        assert_eq!(own.as_deref(), named, "{ids:?}");
    }
    let anonymous = HttpTransport::tls(Arc::new(builder().with_no_client_auth()));
    assert_eq!(anonymous.own_spiffe_id().await.expect("no read"), None);
}

#[tokio::test]
async fn a_transport_without_a_client_certificate_has_no_spiffe_id() {
    let own = HttpTransport::h2c().own_spiffe_id().await.expect("no read");
    assert_eq!(own, None);
}

#[tokio::test]
async fn an_ambient_transport_without_a_workload_api_has_no_identity_to_name() {
    let source = Source::at_for_test("unix:///nonexistent/agent.sock");
    let transport = HttpTransport::ambient_over(source, Arc::new(Refusing));
    let error = transport.own_spiffe_id().await.expect_err("no identity");
    assert_eq!(code(&error), "WORKLOAD_IDENTITY_UNAVAILABLE", "{error:?}");
}

#[tokio::test]
async fn a_request_presenting_its_own_identity_or_a_pin_is_refused() {
    let transport = ambient();
    let mut presenting = request("https://origin/a.v1.B/C");
    presenting.extensions_mut().insert(presentation());
    let error = refusal(&transport, presenting).await;
    assert_eq!(error.code, connectrpc::ErrorCode::FailedPrecondition);
    assert!(
        error
            .message
            .as_deref()
            .is_some_and(|message| message.contains("presents a client identity")),
        "{error:?}"
    );
    let mut pinned = request("https://origin/a.v1.B/C");
    let ids = Arc::new(BTreeSet::from(["spiffe://prod/svc/origin".to_owned()]));
    pinned
        .extensions_mut()
        .insert(PeerPin::new(ids).expect("pin"));
    let error = refusal(&transport, pinned).await;
    assert_eq!(code(&error), "PEER_SET_UNANCHORED");
}

#[test]
fn clones_share_one_pool_and_no_other_transport_does() {
    let transport = ambient();
    let pool = transport.connections.pool();
    assert!(Arc::ptr_eq(&pool, &transport.clone().connections.pool()));
    assert!(!Arc::ptr_eq(&pool, &ambient().connections.pool()));
    assert_eq!(
        format!("{transport:?}"),
        r#"HttpTransport { mode: "ambient", .. }"#
    );
}

/// A Workload API on a socket of this test's own, serving one SVID of `id`.
#[cfg(feature = "testkit")]
fn workload_api(id: &str) -> String {
    fn field(out: &mut Vec<u8>, number: u8, value: &[u8]) {
        out.push((number << 3) | 2);
        let mut length = value.len();
        while length >= 0x80 {
            out.push(u8::try_from(length & 0x7f).expect("7 bits") | 0x80);
            length >>= 7;
        }
        out.push(u8::try_from(length).expect("7 bits"));
        out.extend_from_slice(value);
    }
    let (ca, ca_key) = authority();
    let key = KeyPair::generate().expect("leaf key");
    let mut leaf = CertificateParams::default();
    leaf.subject_alt_names = vec![rcgen::SanType::URI(id.try_into().expect("uri"))];
    let leaf = leaf.signed_by(&key, &ca, &ca_key).expect("leaf");
    let mut svid = Vec::new();
    field(&mut svid, 1, id.as_bytes());
    field(&mut svid, 2, leaf.der());
    field(&mut svid, 3, &key.serialize_der());
    field(&mut svid, 4, ca.der());
    let mut message = Vec::new();
    field(&mut message, 1, &svid);
    let mut framed = vec![0];
    framed.extend_from_slice(&u32::try_from(message.len()).expect("length").to_be_bytes());
    framed.extend(message);

    let socket = std::env::temp_dir().join(format!("ambient-at-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind");
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let framed = Bytes::from(framed.clone());
            tokio::spawn(async move {
                let mut connection = h2::server::handshake(stream).await.expect("h2");
                // Held so that the stream stays open.
                let mut streams = Vec::new();
                while let Some(Ok((_, mut respond))) = connection.accept().await {
                    let head = http::Response::builder()
                        .header("content-type", "application/grpc")
                        .body(())
                        .expect("response");
                    let mut body = respond.send_response(head, false).expect("head");
                    body.send_data(framed.clone(), false).expect("data");
                    streams.push(body);
                }
            });
        }
    });
    socket.to_str().expect("a UTF-8 path").to_owned()
}

#[cfg(feature = "testkit")]
#[tokio::test]
async fn a_transport_at_a_socket_calls_with_the_identity_served_there() {
    const ID: &str = "spiffe://prod/svc/lane";
    let socket = workload_api(ID);
    let transport = HttpTransport::ambient_at(&socket, Arc::new(Refusing));
    let own = transport.own_spiffe_id().await.expect("own id");
    assert_eq!(own.as_deref(), Some(ID));
    std::fs::remove_file(socket).expect("unlink");
}

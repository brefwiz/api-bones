// SPDX-License-Identifier: MIT
//! What `HttpTransport::ambient_with` refuses before it dials, and whose
//! connections it shares.

use std::collections::BTreeSet;

use api_bones::connect::error_info;
use bytes::Bytes;
use connectrpc::client::full_body;
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};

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

fn presentation() -> ClientPresentation {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca = ca.self_signed(&ca_key).expect("ca");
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

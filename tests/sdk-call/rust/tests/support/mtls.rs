// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Certificates made when a scenario runs, and a server that requires one.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use api_bones_sdk_call_fixture::mutual::serve_named;
use connectrpc::rustls::crypto::aws_lc_rs::default_provider;
use connectrpc::rustls::pki_types::PrivatePkcs8KeyDer;
use connectrpc::rustls::server::WebPkiClientVerifier;
use connectrpc::rustls::{RootCertStore, ServerConfig};
use http::HeaderMap;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose, SanType,
};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// The authorities and servers of one scenario, by the names its contract
/// gives them.
#[derive(Default)]
pub struct Network<L> {
    pub authorities: BTreeMap<String, Authority>,
    pub servers: BTreeMap<String, Server<L>>,
}

impl<L> Network<L> {
    pub fn authority(&self, name: &str) -> &Authority {
        self.authorities
            .get(name)
            .unwrap_or_else(|| panic!("the contract names no authority {name:?}"))
    }

    pub fn server(&self, name: &str) -> &Server<L> {
        self.servers
            .get(name)
            .unwrap_or_else(|| panic!("the contract names no server {name:?}"))
    }
}

/// A certificate authority of one scenario.
pub struct Authority {
    pub cert: Certificate,
    key: KeyPair,
}

impl Authority {
    pub fn new(name: &str) -> Self {
        let key = KeyPair::generate().expect("an authority key");
        let mut params = CertificateParams::new(Vec::new()).expect("authority params");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        params.distinguished_name.push(DnType::CommonName, name);
        let cert = params.self_signed(&key).expect("an authority");
        Self { cert, key }
    }

    /// A leaf of `usage` named `names`, and its key.
    pub fn leaf(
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

/// The address of the interface the default route leaves by: a certificate is
/// presented only to a destination that may be dialed, which loopback is not.
fn routable_ip() -> IpAddr {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").expect("a udp socket");
    probe
        .connect("192.0.2.1:9")
        .expect("a route to a public address");
    probe.local_addr().expect("a local address").ip()
}

/// A server that requires a client certificate, keeping what reached it in
/// `log`. It stops when dropped.
pub struct Server<L> {
    pub authority: String,
    pub log: L,
    task: tokio::task::JoinHandle<()>,
}

impl<L> Drop for Server<L> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl<L> Server<L> {
    /// Serves the session service of `name` under a certificate of `issuer`,
    /// to callers holding one of `callers`. `accepted` is told of each TCP
    /// connection; `observer`, given the caller's leaf after a handshake,
    /// answers what is told the headers of each of its requests.
    pub async fn serve<O>(
        name: &str,
        issuer: &Authority,
        callers: &Authority,
        id: Option<&str>,
        log: L,
        accepted: impl Fn() + Send + 'static,
        observer: impl Fn(Vec<u8>) -> O + Send + Sync + 'static,
    ) -> Self
    where
        O: Fn(&HeaderMap) + Send + 'static,
    {
        let ip = routable_ip();
        let mut names = vec![SanType::IpAddress(ip)];
        if let Some(id) = id {
            names.push(SanType::URI(id.try_into().expect("an IA5 identity")));
        }
        let (leaf, key) = issuer.leaf(name, names, ExtendedKeyUsagePurpose::ServerAuth);
        let mut roots = RootCertStore::empty();
        roots.add(callers.cert.der().clone()).expect("a root");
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
        let observer = Arc::new(observer);
        let served = name.to_owned();
        let task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                accepted();
                let acceptor = acceptor.clone();
                let (observer, served) = (Arc::clone(&observer), served.clone());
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
                    serve_named(tls, served, observer(leaf)).await;
                });
            }
        });
        Self {
            authority,
            log,
            task,
        }
    }
}

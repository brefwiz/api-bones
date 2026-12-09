// SPDX-License-Identifier: MIT
//! A real TLS HTTP/2 peer that fails calls on the wire in a stated way.
//!
//! Its CA, server leaf and the caller's client certificate are minted when
//! [`Pki::mint`] runs; no key material is committed. Any method path is
//! answered, with the request's own content type.

use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use h2::server::SendResponse;
use h2::{Reason, RecvStream};
use http::{Request, Response, StatusCode, header};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, SanType,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::server::WebPkiClientVerifier;
use tokio_rustls::rustls::{RootCertStore, ServerConfig, crypto, version};

/// The SPIFFE ID of the caller's client certificate.
pub const CALLER_SPIFFE_ID: &str = "spiffe://test.local/caller";

/// The year the caller's client certificate expires, on its first day.
const CALLER_EXPIRY_YEAR: i32 = 2090;

/// How long the peer waits, after what it sent, before it resets: long enough
/// for the client to have received it over loopback.
const SETTLE: Duration = Duration::from_millis(250);

/// How long a refused handshake's socket is drained, so that closing it does
/// not reset the connection before the client reads the alert.
const DRAIN: Duration = Duration::from_secs(5);

/// How the peer fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Answers `answered` calls on a connection, then resets TCP once it has
    /// read the next request.
    ResetConnection {
        /// The calls answered before the reset one.
        answered: usize,
    },
    /// Refuses the client certificate during a TLS 1.2 handshake.
    RefuseCertificateTls12,
    /// Refuses the client certificate under TLS 1.3, after its own Finished.
    RefuseCertificateTls13,
    /// Sends the response head and one stream item, then resets the stream.
    ResetStreamAfterItem,
    /// Sends the response head, then resets the stream before the body ends.
    ResetStreamAfterHead,
    /// Answers every call `permission_denied`.
    Deny,
    /// Reads the request and never answers.
    Hang,
    /// Presents a certificate that names another address than its own.
    MisnamedCertificate,
    /// Answers every call as a proxy that gave up: HTTP 504, not Connect,
    /// with hop headers and credential headers.
    GatewayTimeout,
}

/// A certificate and its key.
#[derive(Debug, Clone)]
pub struct Credential {
    /// The certificate, DER.
    pub cert_der: Vec<u8>,
    /// The certificate, PEM.
    pub cert_pem: String,
    /// The private key, PKCS#8 DER.
    pub key_der: Vec<u8>,
    /// The private key, PKCS#8 PEM.
    pub key_pem: String,
}

/// The certificates of one peer set, minted at run time.
#[derive(Debug, Clone)]
pub struct Pki {
    /// The CA that issued the server leaf and the caller's certificate, DER.
    pub ca_der: Vec<u8>,
    /// The same CA, PEM.
    pub ca_pem: String,
    /// The server leaf, naming `127.0.0.1` and the address given to
    /// [`Pki::mint`].
    pub server: Credential,
    /// The caller's client certificate, naming [`CALLER_SPIFFE_ID`].
    pub caller: Credential,
    /// When the caller's certificate expires, in seconds since the epoch.
    pub caller_not_after: i64,
    /// A CA that issued nothing, which a refusing peer trusts alone, DER.
    pub stranger_der: Vec<u8>,
    /// The same CA, PEM.
    pub stranger_pem: String,
    /// A server leaf of the issuing CA naming only a documentation address.
    misnamed: Credential,
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn authority(name: &str) -> io::Result<(rcgen::Certificate, KeyPair)> {
    let key = KeyPair::generate().map_err(invalid)?;
    let mut params = CertificateParams::new(Vec::new()).map_err(invalid)?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params.distinguished_name.push(DnType::CommonName, name);
    let cert = params.self_signed(&key).map_err(invalid)?;
    Ok((cert, key))
}

fn leaf(
    ca: &(rcgen::Certificate, KeyPair),
    names: Vec<SanType>,
    usage: ExtendedKeyUsagePurpose,
    expiry_year: i32,
) -> io::Result<Credential> {
    let key = KeyPair::generate().map_err(invalid)?;
    let mut params = CertificateParams::new(Vec::new()).map_err(invalid)?;
    params.subject_alt_names = names;
    params.extended_key_usages = vec![usage];
    params.not_after = rcgen::date_time_ymd(expiry_year, 1, 1);
    let cert = params.signed_by(&key, &ca.0, &ca.1).map_err(invalid)?;
    Ok(Credential {
        cert_der: cert.der().to_vec(),
        cert_pem: cert.pem(),
        key_der: key.serialize_der(),
        key_pem: key.serialize_pem(),
    })
}

impl Pki {
    /// Mints a CA, a server leaf and the caller's client certificate. The
    /// leaf names `127.0.0.1` and `address`.
    ///
    /// # Errors
    /// When a key or certificate cannot be generated.
    pub fn mint(address: IpAddr) -> io::Result<Self> {
        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let mut leaf_names = vec![SanType::IpAddress(loopback)];
        if address != loopback {
            leaf_names.push(SanType::IpAddress(address));
        }
        let ca = authority("fault-peer-ca")?;
        let stranger = authority("fault-peer-stranger-ca")?;
        let server = leaf(
            &ca,
            leaf_names,
            ExtendedKeyUsagePurpose::ServerAuth,
            CALLER_EXPIRY_YEAR,
        )?;
        let caller = leaf(
            &ca,
            vec![SanType::URI(CALLER_SPIFFE_ID.try_into().map_err(invalid)?)],
            ExtendedKeyUsagePurpose::ClientAuth,
            CALLER_EXPIRY_YEAR,
        )?;
        let misnamed = leaf(
            &ca,
            vec![SanType::IpAddress(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)))],
            ExtendedKeyUsagePurpose::ServerAuth,
            CALLER_EXPIRY_YEAR,
        )?;
        Ok(Self {
            misnamed,
            stranger_pem: stranger.0.pem(),
            ca_der: ca.0.der().to_vec(),
            ca_pem: ca.0.pem(),
            server,
            caller,
            caller_not_after: rcgen::date_time_ymd(CALLER_EXPIRY_YEAR, 1, 1).unix_timestamp(),
            stranger_der: stranger.0.der().to_vec(),
        })
    }

    /// The acceptor of a peer failing as `fault`. Every peer asks for a client
    /// certificate; a refusing one trusts a CA that did not issue it.
    fn acceptor(&self, fault: Fault) -> io::Result<TlsAcceptor> {
        let provider = Arc::new(crypto::aws_lc_rs::default_provider());
        let refusing = matches!(
            fault,
            Fault::RefuseCertificateTls12 | Fault::RefuseCertificateTls13
        );
        let trusted = if refusing {
            &self.stranger_der
        } else {
            &self.ca_der
        };
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(trusted.clone()))
            .map_err(invalid)?;
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
                .build()
                .map_err(invalid)?;
        let spoken = if fault == Fault::RefuseCertificateTls12 {
            &version::TLS12
        } else {
            &version::TLS13
        };
        let server = if fault == Fault::MisnamedCertificate {
            &self.misnamed
        } else {
            &self.server
        };
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server.key_der.clone()));
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[spoken])
            .map_err(invalid)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![CertificateDer::from(server.cert_der.clone())], key)
            .map_err(invalid)?;
        config.alpn_protocols = vec![b"h2".to_vec()];
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

/// A listening fault peer on an ephemeral port.
#[derive(Debug)]
pub struct FaultPeer {
    /// Where it listens.
    pub addr: SocketAddr,
    read: mpsc::UnboundedReceiver<()>,
    task: tokio::task::JoinHandle<()>,
}

impl FaultPeer {
    /// Starts a peer failing as `fault` under the certificates of `pki`,
    /// listening on `address`.
    ///
    /// # Errors
    /// When the TLS configuration or the listener cannot be set up.
    pub async fn start(pki: &Pki, address: IpAddr, fault: Fault) -> io::Result<Self> {
        let acceptor = pki.acceptor(fault)?;
        let listener = TcpListener::bind(SocketAddr::new(address, 0)).await?;
        let addr = listener.local_addr()?;
        let (sender, read) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                tokio::spawn(connection(tcp, acceptor.clone(), fault, sender.clone()));
            }
        });
        Ok(Self { addr, read, task })
    }

    /// Resolves when the peer has read one more request to its end; `false`
    /// once the peer has stopped.
    pub async fn request_read(&mut self) -> bool {
        self.read.recv().await.is_some()
    }
}

impl Drop for FaultPeer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Serves one connection until it ends or the fault resets it.
async fn connection(
    tcp: TcpStream,
    acceptor: TlsAcceptor,
    fault: Fault,
    read: mpsc::UnboundedSender<()>,
) {
    // A zero linger makes closing the socket send a reset.
    if matches!(fault, Fault::ResetConnection { .. }) && tcp.set_zero_linger().is_err() {
        return;
    }
    let tls = match acceptor.accept(tcp).into_fallible().await {
        Ok(tls) => tls,
        Err((_, mut tcp)) => {
            let mut sink = tokio::io::sink();
            let drained = tokio::io::copy(&mut tcp, &mut sink);
            let _ = tokio::time::timeout(DRAIN, drained).await;
            return;
        }
    };
    let Ok(mut h2) = h2::server::handshake(tls).await else {
        return;
    };
    let (reset, mut resets) = mpsc::unbounded_channel::<Infallible>();
    let mut reset = Some(reset);
    let mut calls = 0_usize;
    loop {
        tokio::select! {
            accepted = h2.accept() => {
                let Some(Ok((request, respond))) = accepted else {
                    return;
                };
                // The reset call takes the only sender: dropping it ends this
                // loop, and with it the connection.
                let hold = match fault {
                    Fault::ResetConnection { answered } if calls == answered => reset.take(),
                    _ => None,
                };
                calls += 1;
                tokio::spawn(call(request, respond, fault, hold, read.clone()));
            }
            // Resolves only when every sender is gone.
            _ = resets.recv(), if reset.is_none() => return,
        }
    }
}

/// Reads one request to its end and answers it as `fault` says.
async fn call(
    request: Request<RecvStream>,
    mut respond: SendResponse<Bytes>,
    fault: Fault,
    reset: Option<mpsc::UnboundedSender<Infallible>>,
    read: mpsc::UnboundedSender<()>,
) {
    let (parts, mut body) = request.into_parts();
    while let Some(chunk) = body.data().await {
        let Ok(chunk) = chunk else {
            return;
        };
        if body.flow_control().release_capacity(chunk.len()).is_err() {
            return;
        }
    }
    // The receiver is gone only when nobody waits for the request.
    let _ = read.send(());
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/proto")
        .to_owned();
    if let Some(reset) = reset {
        tokio::time::sleep(SETTLE).await;
        drop(reset);
        // The stream stays open until the connection is gone, so the client
        // sees the TCP reset and no stream reset before it.
        std::future::pending::<()>().await;
    }
    // A send that fails means the client already left; there is no one to tell.
    let _ = answer(&mut respond, fault, &content_type).await;
}

async fn answer(
    respond: &mut SendResponse<Bytes>,
    fault: Fault,
    content_type: &str,
) -> Result<(), h2::Error> {
    let head = |status: StatusCode, content_type: &str| {
        let mut response = Response::new(());
        *response.status_mut() = status;
        if let Ok(value) = content_type.parse() {
            response.headers_mut().insert(header::CONTENT_TYPE, value);
        }
        response
    };
    let json = content_type.ends_with("json");
    match fault {
        Fault::Hang
        | Fault::MisnamedCertificate
        | Fault::RefuseCertificateTls12
        | Fault::RefuseCertificateTls13 => {
            // Held open: dropping the responder would reset the stream.
            std::future::pending::<()>().await;
        }
        Fault::GatewayTimeout => {
            let mut answer = head(StatusCode::GATEWAY_TIMEOUT, "text/html");
            for (name, value) in [
                ("server", "envoy"),
                ("via", "1.1 fault-gateway"),
                ("x-request-id", "req-504"),
                ("x-envoy-upstream-service-time", "15000"),
                ("authorization", "Bearer echoed-secret"),
                ("cookie", "session=echoed-secret"),
                ("set-cookie", "session=echoed-secret"),
            ] {
                answer
                    .headers_mut()
                    .append(name, http::HeaderValue::from_static(value));
            }
            let mut send = respond.send_response(answer, false)?;
            send.send_data(Bytes::from_static(b"upstream request timeout"), true)?;
        }
        Fault::Deny => {
            let mut send =
                respond.send_response(head(StatusCode::FORBIDDEN, "application/json"), false)?;
            send.send_data(
                Bytes::from_static(
                    br#"{"code":"permission_denied","message":"the fault peer denies every call"}"#,
                ),
                true,
            )?;
        }
        Fault::ResetConnection { .. } => {
            let mut send = respond.send_response(head(StatusCode::OK, content_type), false)?;
            let empty: &'static [u8] = if json { b"{}" } else { b"" };
            send.send_data(Bytes::from_static(empty), true)?;
        }
        Fault::ResetStreamAfterItem => {
            let mut send = respond.send_response(head(StatusCode::OK, content_type), false)?;
            // One envelope: no flags, the length, an empty message.
            let item: &'static [u8] = if json {
                b"\0\0\0\0\x02{}"
            } else {
                b"\0\0\0\0\0"
            };
            send.send_data(Bytes::from_static(item), false)?;
            tokio::time::sleep(SETTLE).await;
            send.send_reset(Reason::INTERNAL_ERROR);
        }
        Fault::ResetStreamAfterHead => {
            let mut send = respond.send_response(head(StatusCode::OK, content_type), false)?;
            tokio::time::sleep(SETTLE).await;
            send.send_reset(Reason::INTERNAL_ERROR);
        }
    }
    Ok(())
}

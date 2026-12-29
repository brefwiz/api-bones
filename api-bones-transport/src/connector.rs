// SPDX-License-Identifier: MIT
//! The connector: DNS, TCP and TLS under the establishment bounds, handing
//! back one erased I/O type whether the connection is cleartext or TLS.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use connectrpc::ConnectError;
use connectrpc::rustls::client::Resumption;
use connectrpc::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use connectrpc::rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
#[cfg(feature = "ambient")]
use connectrpc::rustls::pki_types::alg_id;
use connectrpc::rustls::pki_types::{
    CertificateDer, PrivateKeyDer, ServerName, SignatureVerificationAlgorithm, UnixTime,
};
use connectrpc::rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, OtherError, RootCertStore,
    SignatureScheme,
};
use http::Uri;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::anchor::{self, LiveAnchor, ServerAnchor};
use crate::client_identity::{ClientIdentity, ClientIdentityError};
use crate::identity::{self, Refusal};
use crate::path;
use crate::policy::Policed;
use crate::socket::{Socket, Tap};

/// What an HTTP/2 connection runs over.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// A connection's byte stream, cleartext or TLS.
pub(crate) type Io = Box<dyn Stream>;

/// A boxed future, as the pool awaits a dial.
pub(crate) type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What opens the byte stream of one connection: the [`Connector`] for real
/// peers, an in-memory peer in the pool's tests.
pub(crate) trait Dial: Send + Sync {
    /// Opens a stream to the peer `uri` names, recording it in `socket`.
    fn connect<'a>(
        &'a self,
        uri: &'a Uri,
        socket: &'a Socket,
    ) -> BoxFuture<'a, Result<Io, ConnectError>>;
}

impl Dial for Connector {
    fn connect<'a>(
        &'a self,
        uri: &'a Uri,
        socket: &'a Socket,
    ) -> BoxFuture<'a, Result<Io, ConnectError>> {
        Box::pin(self.connect_recording(uri, socket))
    }
}

/// The one place a stream becomes an [`Io`].
pub(crate) fn erase(stream: impl Stream + 'static) -> Io {
    Box::new(stream)
}

/// The three phases of establishing a connection, in the order they run.
#[derive(Clone, Copy)]
enum Phase {
    Dns,
    Tcp,
    Tls,
}

impl Phase {
    const ALL: [Self; 3] = [Self::Dns, Self::Tcp, Self::Tls];

    const fn name(self) -> &'static str {
        match self {
            Self::Dns => "dns",
            Self::Tcp => "tcp",
            Self::Tls => "tls",
        }
    }
}

/// What each phase of one establishment cost, readable while the establishment
/// is still running so a tripped bound can say where the time went.
struct Phases {
    started: Instant,
    /// Index into [`Phase::ALL`] of the phase running or last run.
    current: AtomicU8,
    /// Microseconds each phase took; zero while it has not finished.
    finished_us: [AtomicU64; 3],
    /// Microseconds from the start of the establishment to the first poll of
    /// its work; zero until it is first polled.
    polled_us: AtomicU64,
}

impl Phases {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            current: AtomicU8::new(0),
            finished_us: Default::default(),
            polled_us: AtomicU64::new(0),
        }
    }

    /// Notes that the establishment's work is being polled; only the first
    /// call counts.
    fn first_polled(&self) {
        let micros = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let _ =
            self.polled_us
                .compare_exchange(0, micros.max(1), Ordering::SeqCst, Ordering::SeqCst);
    }

    /// `first polled after 0.020ms, driver runtime 3 tasks alive, queue depth 0`:
    /// how long the establishment waited to be scheduled and how loaded the
    /// driver runtime is, to tell a starved handshake from a slow one.
    fn scheduling(&self, driver: &tokio::runtime::RuntimeMetrics) -> String {
        let polled = self.polled_us.load(Ordering::SeqCst);
        let polled = if polled == 0 {
            "never polled".to_owned()
        } else {
            format!("first polled after {}", millis(polled))
        };
        format!(
            "{polled}, driver runtime {} tasks alive, queue depth {}",
            driver.num_alive_tasks(),
            driver.global_queue_depth()
        )
    }

    /// Runs `work` as `phase` and records how long it took.
    async fn run<T>(&self, phase: Phase, work: impl Future<Output = T>) -> T {
        self.current.store(phase as u8, Ordering::SeqCst);
        let began = Instant::now();
        let output = work.await;
        let micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.finished_us[phase as usize].store(micros.max(1), Ordering::SeqCst);
        output
    }

    /// `dns 0.300ms, tcp 0.100ms, tls running for 249.600ms`: each phase that
    /// started, with its cost or, for the one still running, its time so far.
    fn report(&self) -> String {
        let current = usize::from(self.current.load(Ordering::SeqCst));
        let mut finished = 0_u64;
        let mut report = String::new();
        for phase in Phase::ALL.into_iter().take(current + 1) {
            let micros = self.finished_us[phase as usize].load(Ordering::SeqCst);
            finished += micros;
            if !report.is_empty() {
                report.push_str(", ");
            }
            let _ = if micros == 0 {
                let total = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
                write!(
                    report,
                    "{} running for {}",
                    phase.name(),
                    millis(total.saturating_sub(finished))
                )
            } else {
                write!(report, "{} {}", phase.name(), millis(micros))
            };
        }
        report
    }
}

fn millis(micros: u64) -> String {
    format!("{}.{:03}ms", micros / 1000, micros % 1000)
}

/// The operator rule of a dial, holding the SPIFFE ID that alone admits the
/// peer; `None` admits by host name.
#[cfg(feature = "operator-credential")]
#[derive(Clone)]
struct OperatorRule(Option<Arc<str>>);

/// Opens byte streams to peers: cleartext when it holds no TLS config,
/// ALPN-checked TLS when it does.
#[derive(Clone)]
pub(crate) struct Connector {
    tls: Option<TlsConnector>,
    anchor: Option<Arc<ServerAnchor>>,
    /// What an anchored dial presents of its own, when anything.
    identity: Option<ClientIdentity>,
    /// What an anchored dial further requires of its peer, when anything.
    policed: Option<Policed>,
    /// Set, the dial admits its peer by the operator rule.
    #[cfg(feature = "operator-credential")]
    operator: Option<OperatorRule>,
    /// Set, a dial under `tls` is held to an anchored dial's destination check
    /// and refusal codes.
    guarded: bool,
    /// Where an ambient dial takes its identity and trust from.
    #[cfg(feature = "ambient")]
    ambient: Option<crate::ambient::Dialer>,
    tcp: Duration,
    establishment: Duration,
}

impl Connector {
    /// `tls` must offer `h2` alone in its ALPN list. `tcp` bounds each TCP
    /// connect attempt, `establishment` the whole of DNS, TCP and TLS.
    pub(crate) fn new(
        tls: Option<Arc<ClientConfig>>,
        tcp: Duration,
        establishment: Duration,
    ) -> Self {
        Self {
            tls: tls.map(TlsConnector::from),
            anchor: None,
            identity: None,
            policed: None,
            #[cfg(feature = "operator-credential")]
            operator: None,
            guarded: false,
            #[cfg(feature = "ambient")]
            ambient: None,
            tcp,
            establishment,
        }
    }

    /// A connector for an anchored peer: server-only TLS against the live
    /// certificates of `anchor`, a destination check before the handshake, no
    /// session resumption.
    pub(crate) fn anchored(
        anchor: Arc<ServerAnchor>,
        tcp: Duration,
        establishment: Duration,
    ) -> Self {
        Self {
            anchor: Some(anchor),
            ..Self::new(None, tcp, establishment)
        }
    }

    /// [`anchored`](Self::anchored), admitting the peer by the operator rule
    /// for the optional `server_id`: see [`path::names_operator_peer`].
    #[cfg(feature = "operator-credential")]
    pub(crate) fn operator(
        anchor: Arc<ServerAnchor>,
        server_id: Option<&str>,
        tcp: Duration,
        establishment: Duration,
    ) -> Self {
        Self {
            operator: Some(OperatorRule(server_id.map(Arc::from))),
            ..Self::anchored(anchor, tcp, establishment)
        }
    }

    /// A connector of a server-only transport: the platform's roots, the peer
    /// admitted by [`path::names_rooted_host`], under an anchored dial's
    /// destination check.
    pub(crate) fn server_only(tcp: Duration, establishment: Duration) -> Self {
        Self {
            tls: Some(server_only_tls()),
            guarded: true,
            ..Self::new(None, tcp, establishment)
        }
    }

    /// A connector whose identity, trust and peer rule come from `dialer`,
    /// under an anchored dial's destination check.
    #[cfg(feature = "ambient")]
    pub(crate) fn ambient(
        dialer: crate::ambient::Dialer,
        tcp: Duration,
        establishment: Duration,
    ) -> Self {
        Self {
            ambient: Some(dialer),
            ..Self::new(None, tcp, establishment)
        }
    }

    /// Whether the connector dials only the destinations an anchored peer may
    /// be at, and trusts only the certificates of an anchor.
    fn is_anchored(&self) -> bool {
        #[cfg(feature = "ambient")]
        if self.ambient.is_some() {
            return true;
        }
        self.anchor.is_some() || self.guarded
    }

    /// Opens a stream to the peer `uri` names. A bound that elapses surfaces
    /// as an `Unavailable` [`ConnectError`] caused by
    /// `tokio::time::error::Elapsed`, the shape [`crate::failed_to_connect`]
    /// recognizes.
    #[cfg(test)]
    pub(crate) async fn connect(&self, uri: &Uri) -> Result<Io, ConnectError> {
        self.connect_recording(uri, &Socket::default()).await
    }

    async fn connect_recording(&self, uri: &Uri, socket: &Socket) -> Result<Io, ConnectError> {
        #[cfg(feature = "operator-credential")]
        if let Some(OperatorRule(Some(server_id))) = &self.operator
            && let Some(refusal) = crate::refuse_operator_id(server_id)
        {
            return Err(refusal);
        }
        // Taken before the bound starts: the bound is on reaching the peer,
        // and a first dial also starts the watch on the Workload API.
        #[cfg(feature = "ambient")]
        let workload = match &self.ambient {
            Some(dialer) => Some(dialer.tls().await?),
            None => None,
        };
        #[cfg(not(feature = "ambient"))]
        let workload = None;
        let phases = Phases::new();
        let establishing = self.establish(uri, workload, &phases, socket);
        match tokio::time::timeout(self.establishment, establishing).await {
            Ok(established) => {
                tracing::debug!(
                    target: "api_bones_transport",
                    event = "connection_established",
                    peer = %crate::peer::name(uri),
                    phases = %phases.report(),
                );
                established
            }
            Err(elapsed) => {
                let report = phases.report();
                let scheduling = phases.scheduling(&crate::driver::handle().metrics());
                tracing::warn!(
                    target: "api_bones_transport",
                    event = "connection_establishment_bound_exceeded",
                    peer = %crate::peer::name(uri),
                    bound_ms = u64::try_from(self.establishment.as_millis()).unwrap_or(u64::MAX),
                    phases = %report,
                    scheduling = %scheduling,
                );
                Err(ConnectError::unavailable(format!(
                    "connection establishment did not complete within {:?} ({report}; {scheduling})",
                    self.establishment
                ))
                .with_source(elapsed))
            }
        }
    }

    async fn establish(
        &self,
        uri: &Uri,
        workload: Option<TlsConnector>,
        phases: &Phases,
        socket: &Socket,
    ) -> Result<Io, ConnectError> {
        phases.first_polled();
        let Some(host) = uri.host() else {
            return Err(ConnectError::invalid_argument("request URI has no host"));
        };
        // `Uri::host` keeps an IPv6 literal's brackets.
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let default_port = if uri.scheme_str() == Some("https") {
            443
        } else {
            80
        };
        // An anchor with no live certificate refuses the call before any socket
        // is opened, so the peer never sees a connection it cannot serve.
        let tls = match &self.anchor {
            Some(anchor) => Some(self.anchor_tls(anchor)?),
            None => workload.or_else(|| self.tls.clone()),
        };
        let port = crate::dialed_port(uri, default_port)
            .ok_or_else(|| ConnectError::invalid_argument("the URL states no port number"))?;
        let tcp = self.tcp_connect(host, port, phases, socket).await?;
        let tcp = Tap::socket(tcp, socket.clone());
        let Some(tls) = tls else {
            return Ok(erase(tcp));
        };
        let name = ServerName::try_from(host.to_owned()).map_err(|_| {
            ConnectError::invalid_argument(format!("{host} is not a valid TLS server name"))
        })?;
        let tls = TlsConnector::from(socket.recording(tls.config()));
        socket.tls_started();
        let stream = phases
            .run(Phase::Tls, tls.connect(name, tcp))
            .await
            .map_err(|e| {
                if let Some(refusal) = policy_refusal(&e) {
                    refusal.caused_by("the peer was refused by the caller's peer policy", e)
                } else if self.is_anchored() && is_identity_refusal(&e) {
                    Refusal::PeerIdentityRefused
                        .caused_by("the peer did not present the expected identity", e)
                } else if self.is_anchored() && is_certificate_refusal(&e) {
                    Refusal::PeerAnchorRefused.caused_by(
                        "the peer's chain is not vouched for by the anchor, or does not name the expected peer",
                        e,
                    )
                } else {
                    ConnectError::unavailable_from_transport("TLS handshake failed", e)
                }
            })?;
        let session = stream.get_ref().1;
        socket.tls_completed(session.protocol_version(), session.alpn_protocol());
        if session.alpn_protocol() != Some(&b"h2"[..]) {
            return Err(ConnectError::unavailable(
                "the peer did not negotiate h2 through ALPN",
            ));
        }
        Ok(erase(Tap::session(stream, socket.clone())))
    }

    /// The TLS client of one dial that trusts `anchor` alone.
    fn anchor_tls(&self, anchor: &ServerAnchor) -> Result<TlsConnector, ConnectError> {
        #[cfg(feature = "operator-credential")]
        if let Some(rule) = &self.operator {
            return operator_tls(anchor, rule.clone());
        }
        anchored_tls(anchor, self.identity.as_ref(), self.policed.as_ref())
    }

    async fn tcp_connect(
        &self,
        host: &str,
        port: u16,
        phases: &Phases,
        socket: &Socket,
    ) -> Result<TcpStream, ConnectError> {
        socket.dialing();
        let addresses = phases
            .run(Phase::Dns, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|e| ConnectError::unavailable_from_transport("DNS lookup failed", e))?;
        let addresses: Vec<_> = addresses.collect();
        if self.is_anchored() {
            for address in &addresses {
                // The refused address is stated: resolution succeeded.
                refuse_destination(address.ip()).inspect_err(|_| socket.connecting(*address))?;
            }
        }
        phases
            .run(Phase::Tcp, self.dial_any(addresses.into_iter(), socket))
            .await
    }

    async fn dial_any(
        &self,
        addresses: impl Iterator<Item = std::net::SocketAddr>,
        socket: &Socket,
    ) -> Result<TcpStream, ConnectError> {
        let mut last = None;
        for address in addresses {
            socket.connecting(address);
            match tokio::time::timeout(self.tcp, TcpStream::connect(address)).await {
                Ok(Ok(stream)) => {
                    if self.is_anchored() {
                        let connected = stream.peer_addr().map_err(|e| {
                            ConnectError::unavailable_from_transport("peer address unreadable", e)
                        })?;
                        refuse_destination(connected.ip())?;
                    }
                    stream.set_nodelay(true).map_err(|e| {
                        ConnectError::unavailable_from_transport("TCP_NODELAY failed", e)
                    })?;
                    socket.connected();
                    return Ok(stream);
                }
                Ok(Err(e)) => {
                    tracing::debug!(target: "api_bones_transport", %address, error = %e, "tcp_connect_failed");
                    last = Some(ConnectError::unavailable_from_transport(
                        "TCP connect failed",
                        e,
                    ));
                }
                Err(elapsed) => {
                    tracing::debug!(target: "api_bones_transport", %address, timeout = ?self.tcp, "tcp_connect_timed_out");
                    last = Some(
                        ConnectError::unavailable(format!(
                            "TCP connect did not complete within {:?}",
                            self.tcp
                        ))
                        .with_source(elapsed),
                    );
                }
            }
        }
        Err(last.unwrap_or_else(|| ConnectError::unavailable("DNS lookup returned no address")))
    }

    /// The same anchored connector presenting `identity`.
    pub(crate) fn presenting(mut self, identity: ClientIdentity) -> Self {
        self.identity = Some(identity);
        self
    }

    /// The same anchored connector requiring `policed` of its peer too.
    pub(crate) fn policed(mut self, policed: Policed) -> Self {
        self.policed = Some(policed);
        self
    }
}

/// Refuses a destination an anchored peer never reaches.
fn refuse_destination(ip: std::net::IpAddr) -> Result<(), ConnectError> {
    match anchor::destination_refusal(ip) {
        None => Ok(()),
        Some(kind) => {
            Err(Refusal::PeerDestinationRefused.into_error(&format!("the peer resolves to {kind}")))
        }
    }
}

/// The TLS client of one anchored dial: only the anchor's live self-signed
/// certificates are trust anchors, its live intermediates are path elements the
/// verifier adds to what the peer presents, no client certificate is offered,
/// resumption is off and ALPN is `h2` alone. The protocol floor is TLS 1.2 with
/// AEAD suites, rustls' own.
fn anchored_tls(
    anchor: &ServerAnchor,
    identity: Option<&ClientIdentity>,
    policed: Option<&Policed>,
) -> Result<TlsConnector, ConnectError> {
    let provider = Arc::new(connectrpc::rustls::crypto::aws_lc_rs::default_provider());
    let mut verifier = anchored_verifier(anchor, &provider)?;
    verifier.peers = identity.map_or_else(Arc::default, |identity| Arc::clone(identity.peers()));
    verifier.policed = policed.cloned();
    let presented = identity.map(|identity| (identity.certificates(), identity.private_key()));
    verified_client(provider, verifier, presented, || {
        ClientIdentityError::MalformedKey.into_error()
    })
}

/// The TLS client of one operator dial: the trust of [`anchored_tls`], no
/// client certificate, and the peer admitted by `rule`.
#[cfg(feature = "operator-credential")]
fn operator_tls(anchor: &ServerAnchor, rule: OperatorRule) -> Result<TlsConnector, ConnectError> {
    let provider = Arc::new(connectrpc::rustls::crypto::aws_lc_rs::default_provider());
    let mut verifier = anchored_verifier(anchor, &provider)?;
    verifier.operator = Some(rule);
    verified_client(provider, verifier, None, || {
        Refusal::UnusableAnchor.into_error("no client certificate is presented")
    })
}

/// The TLS client of one ambient dial: [`anchored_tls`] over the SVID's bundle,
/// presenting the SVID, with the peer admitted by `policed` alone and the path
/// proof held to the certificate signatures the Node lane verifies.
#[cfg(feature = "ambient")]
pub(crate) fn workload_tls(
    anchor: &ServerAnchor,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    policed: Policed,
) -> Result<TlsConnector, ConnectError> {
    let provider = Arc::new(connectrpc::rustls::crypto::aws_lc_rs::default_provider());
    let mut verifier = anchored_verifier(anchor, &provider)?;
    verifier.proof.retain(|algorithm| node_verifies(*algorithm));
    verifier.policed = Some(policed);
    verified_client(provider, verifier, Some((chain, key)), || {
        Refusal::WorkloadIdentityUnavailable.into_error("the SVID's private key is not usable")
    })
}

/// Whether `algorithm` is Ed25519 or ECDSA P-256 with SHA-256.
#[cfg(feature = "ambient")]
fn node_verifies(algorithm: &dyn SignatureVerificationAlgorithm) -> bool {
    let key = algorithm.public_key_alg_id();
    let signature = algorithm.signature_alg_id();
    (key == alg_id::ED25519 && signature == alg_id::ED25519)
        || (key == alg_id::ECDSA_P256 && signature == alg_id::ECDSA_SHA256)
}

/// A TLS client over `verifier`, presenting `presented` when it holds one, with
/// resumption off and ALPN `h2` alone. `unusable_key` is the refusal of a
/// private key rustls cannot sign with.
fn verified_client(
    provider: Arc<CryptoProvider>,
    verifier: AnchoredVerifier,
    presented: Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>,
    unusable_key: impl FnOnce() -> ConnectError,
) -> Result<TlsConnector, ConnectError> {
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| Refusal::UnusableAnchor.into_error("no TLS protocol version is available"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    let mut config = match presented {
        None => builder.with_no_client_auth(),
        Some((chain, key)) => builder
            .with_client_auth_cert(chain, key)
            .map_err(|_| unusable_key())?,
    };
    config.resumption = Resumption::disabled();
    config.alpn_protocols = vec![b"h2".to_vec()];
    Ok(TlsConnector::from(Arc::new(config)))
}

/// The TLS client of every server-only dial, built once and held by nothing
/// else: the platform's root certificates, no client certificate, resumption
/// off and ALPN `h2` alone.
fn server_only_tls() -> TlsConnector {
    static TLS: std::sync::OnceLock<TlsConnector> = std::sync::OnceLock::new();
    TLS.get_or_init(|| {
        let roots = api_bones::connect::root_store().unwrap_or_else(|error| {
            tracing::error!(target: "api_bones_transport", %error, "no root certificates loaded; every server-only handshake will fail");
            RootCertStore::empty()
        });
        let provider = Arc::new(connectrpc::rustls::crypto::aws_lc_rs::default_provider());
        let verifier = RootedHostVerifier {
            roots,
            algorithms: provider.signature_verification_algorithms,
        };
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the aws-lc-rs provider supports rustls' default protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        config.resumption = Resumption::disabled();
        config.alpn_protocols = vec![b"h2".to_vec()];
        TlsConnector::from(Arc::new(config))
    })
    .clone()
}

/// The handshake signature checks of a verifier holding `algorithms`.
macro_rules! handshake_signatures {
    () => {
        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, connectrpc::rustls::Error> {
            verify_tls12_signature(message, cert, dss, &self.algorithms)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, connectrpc::rustls::Error> {
            verify_tls13_signature(message, cert, dss, &self.algorithms)
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.algorithms.supported_schemes()
        }
    };
}

/// [`path::names_rooted_host`] over a root store.
#[derive(Debug)]
struct RootedHostVerifier {
    roots: RootCertStore,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for RootedHostVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, connectrpc::rustls::Error> {
        path::names_rooted_host(
            end_entity,
            intermediates,
            &self.roots.roots,
            now,
            self.algorithms.all,
            server_name,
        )
        .map(|()| ServerCertVerified::assertion())
        .map_err(|unproven| {
            unproven.map_or_else(|| certificate_error(PeerNotNamed), certificate_refusal)
        })
    }

    handshake_signatures!();
}

/// The verifier of the anchor's certificates that are live now.
fn anchored_verifier(
    anchor: &ServerAnchor,
    provider: &CryptoProvider,
) -> Result<AnchoredVerifier, ConnectError> {
    let live = anchor
        .live_chain(anchor::now_unix())
        .map_err(anchor::AnchorError::into_error)?;
    for root in &live.roots {
        webpki::anchor_from_trusted_cert(&CertificateDer::from(root.der.as_slice())).map_err(
            |_| {
                Refusal::UnusableAnchor
                    .into_error("a certificate of the anchor is not a trust anchor")
            },
        )?;
    }
    Ok(AnchoredVerifier {
        live,
        algorithms: provider.signature_verification_algorithms,
        proof: provider.signature_verification_algorithms.all.to_vec(),
        peers: Arc::default(),
        policed: None,
        #[cfg(feature = "operator-credential")]
        operator: None,
    })
}

/// webpki verification against the anchor's self-signed roots, with the
/// anchor's intermediates available to complete the path. Every path element
/// is checked by webpki, so a name constraint of a root binds the chain and an
/// intermediate alone never ends a path. The proof is [`path::prove`].
struct AnchoredVerifier {
    live: LiveAnchor,
    algorithms: WebPkiSupportedAlgorithms,
    /// The certificate signature algorithms the path proof accepts.
    proof: Vec<&'static dyn SignatureVerificationAlgorithm>,
    /// The SPIFFE IDs one of which the leaf must present in place of a name of
    /// the host; empty when the host is what it must name.
    peers: Arc<BTreeSet<String>>,
    /// A policy the verified chain must pass too. With one, and no `peers`,
    /// the policy's `admits` stands in place of the host name.
    policed: Option<Policed>,
    /// The SPIFFE ID of an operator dial's peer. Set, the operator rule
    /// stands in place of `peers`, `policed` and the host name.
    #[cfg(feature = "operator-credential")]
    operator: Option<OperatorRule>,
}

impl std::fmt::Debug for AnchoredVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnchoredVerifier")
            .field("roots", &self.live.roots.len())
            .field("peers", &self.peers)
            .field("policed", &self.policed)
            .finish_non_exhaustive()
    }
}

/// A chain refusal, which [`is_certificate_refusal`] reads back.
fn certificate_refusal(error: webpki::Error) -> connectrpc::rustls::Error {
    certificate_error(error)
}

/// `cause` as the refusal of a certificate.
fn certificate_error(
    cause: impl std::error::Error + Send + Sync + 'static,
) -> connectrpc::rustls::Error {
    connectrpc::rustls::Error::InvalidCertificate(CertificateError::Other(OtherError(Arc::new(
        cause,
    ))))
}

/// A leaf of a chain the anchor vouches for that is not the expected peer's.
#[derive(Debug)]
struct PeerNotNamed;

impl std::fmt::Display for PeerNotNamed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the leaf does not present the expected identity")
    }
}

impl std::error::Error for PeerNotNamed {}

/// A peer the caller's policy refused.
#[derive(Debug)]
struct PolicyRefused(Refusal);

impl std::fmt::Display for PolicyRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.code())
    }
}

impl std::error::Error for PolicyRefused {}

/// The refusal of a handshake the caller's policy failed.
fn policy_refusal(error: &std::io::Error) -> Option<Refusal> {
    match error
        .get_ref()?
        .downcast_ref::<connectrpc::rustls::Error>()?
    {
        connectrpc::rustls::Error::InvalidCertificate(CertificateError::Other(OtherError(
            cause,
        ))) => cause
            .downcast_ref::<PolicyRefused>()
            .map(|refused| refused.0),
        _ => None,
    }
}

/// Whether a handshake failed because the peer is not the expected one.
fn is_identity_refusal(error: &std::io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<connectrpc::rustls::Error>())
        .is_some_and(|inner| {
            matches!(
                inner,
                connectrpc::rustls::Error::InvalidCertificate(CertificateError::Other(OtherError(
                    cause
                ))) if cause.is::<PeerNotNamed>()
            )
        })
}

impl ServerCertVerifier for AnchoredVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, connectrpc::rustls::Error> {
        let presented: Vec<Vec<u8>> = std::iter::once(end_entity)
            .chain(intermediates)
            .map(|der| der.to_vec())
            .collect();
        let chain = path::prove(&presented, &self.live, now, &self.proof)
            .map_err(|unproven| certificate_refusal(unproven.0))?;
        #[cfg(feature = "operator-credential")]
        if let Some(OperatorRule(server_id)) = &self.operator {
            return if path::names_operator_peer(
                &presented,
                &self.live,
                now,
                &self.proof,
                server_id.as_deref(),
                Some(server_name),
            ) {
                Ok(ServerCertVerified::assertion())
            } else {
                Err(certificate_error(PeerNotNamed))
            };
        }
        if !self.peers.is_empty() {
            identity::admits_any(&[end_entity.to_vec()], &self.peers)
                .map_err(|_| certificate_error(PeerNotNamed))?;
        } else if self.policed.is_none() {
            webpki::EndEntityCert::try_from(end_entity)
                .map_err(certificate_refusal)?
                .verify_is_valid_for_subject_name(server_name)
                .map_err(|_| {
                    connectrpc::rustls::Error::InvalidCertificate(CertificateError::NotValidForName)
                })?;
        }
        if let Some(policed) = &self.policed {
            policed
                .admit(&chain)
                .map_err(|refusal| certificate_error(PolicyRefused(refusal)))?;
        }
        Ok(ServerCertVerified::assertion())
    }

    handshake_signatures!();
}

/// Whether a handshake failed on the peer's certificate chain.
fn is_certificate_refusal(error: &std::io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<connectrpc::rustls::Error>())
        .is_some_and(|inner| matches!(inner, connectrpc::rustls::Error::InvalidCertificate(_)))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use crate::path::admits_path_len;

    use connectrpc::rustls::RootCertStore;
    use connectrpc::rustls::crypto::aws_lc_rs::default_provider;
    use tokio::net::TcpListener;

    use super::*;
    use crate::capture::Capture;

    struct Issued {
        cert: rcgen::Certificate,
        key: rcgen::KeyPair,
    }

    fn authority(name: &str, limit: Option<u8>, issuer: Option<&Issued>) -> Issued {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(limit.map_or(
            rcgen::BasicConstraints::Unconstrained,
            rcgen::BasicConstraints::Constrained,
        ));
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        let cert = match issuer {
            Some(issuer) => params.signed_by(&key, &issuer.cert, &issuer.key),
            None => params.self_signed(&key),
        }
        .expect("authority");
        Issued { cert, key }
    }

    const PEER: std::net::IpAddr = std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 7));

    fn leaf_under(issuer: &Issued) -> CertificateDer<'static> {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.subject_alt_names = vec![rcgen::SanType::IpAddress(PEER)];
        params
            .signed_by(&key, &issuer.cert, &issuer.key)
            .expect("leaf")
            .der()
            .clone()
    }

    fn verifier_over(held: &[&Issued]) -> AnchoredVerifier {
        let pem: String = held.iter().map(|held| held.cert.pem()).collect();
        let anchor = ServerAnchor::from_pem(pem.as_bytes()).expect("anchor");
        let provider = connectrpc::rustls::crypto::aws_lc_rs::default_provider();
        anchored_verifier(&anchor, &provider).expect("verifier")
    }

    fn verify(
        verifier: &AnchoredVerifier,
        leaf: &CertificateDer<'_>,
        presented: &[CertificateDer<'_>],
    ) -> Result<ServerCertVerified, connectrpc::rustls::Error> {
        verifier.verify_server_cert(
            leaf,
            presented,
            &ServerName::IpAddress(PEER.into()),
            &[],
            UnixTime::now(),
        )
    }

    /// A leaf under `issuer` that names [`PEER`] and the SPIFFE ID `id`.
    fn workload_under(issuer: &Issued, id: &str) -> CertificateDer<'static> {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.subject_alt_names = vec![
            rcgen::SanType::IpAddress(PEER),
            rcgen::SanType::URI(id.try_into().expect("ia5")),
        ];
        params
            .signed_by(&key, &issuer.cert, &issuer.key)
            .expect("leaf")
            .der()
            .clone()
    }

    fn expecting(verifier: &mut AnchoredVerifier, ids: &[&str]) {
        verifier.peers = Arc::new(ids.iter().map(|&id| id.to_owned()).collect());
    }

    #[test]
    fn a_leaf_presenting_any_one_expected_id_is_admitted_and_no_other() {
        let root = authority("root", None, None);
        let mut verifier = verifier_over(&[&root]);
        expecting(&mut verifier, &["spiffe://prod/a", "spiffe://prod/b"]);
        for id in ["spiffe://prod/a", "spiffe://prod/b"] {
            verify(&verifier, &workload_under(&root, id), &[]).expect(id);
        }
        for leaf in [workload_under(&root, "spiffe://prod/c"), leaf_under(&root)] {
            let refused = verify(&verifier, &leaf, &[]).expect_err("not expected");
            assert!(is_identity_refusal(&std::io::Error::other(refused)));
        }
    }

    #[cfg(feature = "operator-credential")]
    const SERVER_ID: &str = "spiffe://td/o/A/svc/peer";

    /// An intermediate under `issuer` naming the trust domain `id`.
    #[cfg(feature = "operator-credential")]
    fn workload_authority(id: &str, issuer: &Issued) -> Issued {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
        params.subject_alt_names = vec![rcgen::SanType::URI(id.try_into().expect("ia5"))];
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "workloads");
        let cert = params
            .signed_by(&key, &issuer.cert, &issuer.key)
            .expect("authority");
        Issued { cert, key }
    }

    /// A leaf under `issuer` that names `id` and no host.
    #[cfg(feature = "operator-credential")]
    fn id_only_under(issuer: &Issued, id: &str) -> CertificateDer<'static> {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.subject_alt_names = vec![rcgen::SanType::URI(id.try_into().expect("ia5"))];
        params
            .signed_by(&key, &issuer.cert, &issuer.key)
            .expect("leaf")
            .der()
            .clone()
    }

    #[cfg(feature = "operator-credential")]
    fn operator_over(root: &Issued) -> AnchoredVerifier {
        let mut verifier = verifier_over(&[root]);
        verifier.operator = Some(OperatorRule(Some(Arc::from(SERVER_ID))));
        verifier
    }

    #[cfg(feature = "operator-credential")]
    fn refused_as_unnamed(outcome: Result<ServerCertVerified, connectrpc::rustls::Error>) -> bool {
        is_identity_refusal(&std::io::Error::other(outcome.expect_err("refused")))
    }

    #[cfg(feature = "operator-credential")]
    #[test]
    fn an_operator_takes_a_host_name_only_off_a_path_without_workload_authorities() {
        let root = authority("root", None, None);
        let mut verifier = verifier_over(&[&root]);
        verifier.operator = Some(OperatorRule(None));
        verify(&verifier, &leaf_under(&root), &[]).expect("signed by the root");
        let plain = authority("issuing", None, Some(&root));
        verify(&verifier, &leaf_under(&plain), &[plain.cert.der().clone()])
            .expect("an intermediate that names no SPIFFE ID");
        let workloads = workload_authority("spiffe://td", &root);
        let held = [workloads.cert.der().clone()];
        assert!(refused_as_unnamed(verify(
            &verifier,
            &leaf_under(&workloads),
            &held
        )));
        assert!(refused_as_unnamed(verify(
            &verifier,
            &workload_under(&workloads, "spiffe://td/o/B/svc/peer"),
            &held
        )));
    }

    #[cfg(feature = "operator-credential")]
    #[test]
    fn an_operator_takes_the_server_id_only_through_authorities_that_hold_it() {
        let root = authority("root", None, None);
        let verifier = operator_over(&root);
        verify(&verifier, &id_only_under(&root, SERVER_ID), &[]).expect("signed by the root");
        assert!(refused_as_unnamed(verify(
            &verifier,
            &id_only_under(&root, "spiffe://td/o/A/svc/other"),
            &[]
        )));
        assert!(refused_as_unnamed(verify(
            &verifier,
            &leaf_under(&root),
            &[]
        )));
        let plain = authority("issuing", None, Some(&root));
        assert!(refused_as_unnamed(verify(
            &verifier,
            &id_only_under(&plain, SERVER_ID),
            &[plain.cert.der().clone()]
        )));
        let holding = workload_authority("spiffe://td", &root);
        verify(
            &verifier,
            &id_only_under(&holding, SERVER_ID),
            &[holding.cert.der().clone()],
        )
        .expect("an intermediate of the trust domain holds the ID");
    }

    #[cfg(feature = "operator-credential")]
    #[test]
    fn an_operator_refuses_the_host_name_and_server_id_below_an_intermediate() {
        let root = authority("root", None, None);
        let plain = authority("issuing", None, Some(&root));
        assert!(refused_as_unnamed(verify(
            &operator_over(&root),
            &workload_under(&plain, SERVER_ID),
            &[plain.cert.der().clone()]
        )));
    }

    #[cfg(feature = "operator-credential")]
    #[test]
    fn an_operator_with_no_server_id_admits_the_host_name_alone() {
        let root = authority("root", None, None);
        let mut verifier = verifier_over(&[&root]);
        verifier.operator = Some(OperatorRule(None));
        verify(&verifier, &leaf_under(&root), &[]).expect("names the host");
        assert!(refused_as_unnamed(verify(
            &verifier,
            &id_only_under(&root, SERVER_ID),
            &[]
        )));
    }

    #[cfg(feature = "operator-credential")]
    #[test]
    fn an_operator_refuses_a_chain_of_another_anchor_as_such() {
        let verifier = operator_over(&authority("root", None, None));
        let other = authority("root", None, None);
        let refused = verify(&verifier, &leaf_under(&other), &[]).expect_err("refused");
        let refused = std::io::Error::other(refused);
        assert!(is_certificate_refusal(&refused) && !is_identity_refusal(&refused));
    }

    #[test]
    fn no_expected_id_leaves_the_anchor_and_the_host_name_to_decide() {
        let (root, other) = (
            authority("root", None, None),
            authority("other", None, None),
        );
        let mut verifier = verifier_over(&[&root]);
        expecting(&mut verifier, &[]);
        verify(&verifier, &workload_under(&root, "spiffe://prod/c"), &[]).expect("any id");
        verify(&verifier, &leaf_under(&root), &[]).expect("no id");
        verify(&verifier, &leaf_under(&other), &[]).expect_err("another anchor");
    }

    /// A policy accepting `id` that records each chain it is asked to admit.
    struct Recording {
        id: &'static str,
        chains: Arc<Mutex<Vec<Vec<Vec<u8>>>>>,
    }

    impl crate::policy::PeerPolicy for Recording {
        fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
            Ok(BTreeSet::from([self.id.to_owned()]))
        }

        fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal> {
            self.chains.lock().expect("chains").push(chain.to_vec());
            Ok(())
        }
    }

    #[test]
    fn a_policy_sees_only_a_verified_chain_leaf_first_up_to_its_root() {
        let root = authority("root", None, None);
        let mid = authority("mid", None, Some(&root));
        let chains = Arc::new(Mutex::new(Vec::new()));
        let mut verifier = verifier_over(&[&root]);
        verifier.policed = Some(Policed::new(
            Arc::new(Recording {
                id: "spiffe://prod/a",
                chains: Arc::clone(&chains),
            }),
            None,
        ));

        let stranger = authority("stranger", None, None);
        let unvouched = workload_under(&stranger, "spiffe://prod/a");
        verify(&verifier, &unvouched, &[]).expect_err("another anchor");
        assert!(chains.lock().expect("chains").is_empty());

        let leaf = workload_under(&mid, "spiffe://prod/a");
        verify(&verifier, &leaf, &[mid.cert.der().clone()]).expect("admitted");
        let accepted: Vec<_> = [&leaf, mid.cert.der(), root.cert.der()]
            .map(|der| der.to_vec())
            .into();
        assert_eq!(*chains.lock().expect("chains"), [accepted]);
    }

    #[test]
    fn the_verifier_and_the_pure_algorithms_prove_the_same_chain() {
        use crate::path::fixtures::{INSIDE, OUTSIDE, Scoped, Tree};

        let provider = default_provider();
        let now = UnixTime::now();
        for algorithm in [&rcgen::PKCS_ED25519, &rcgen::PKCS_ECDSA_P256_SHA256] {
            let honest = Tree::new(algorithm);
            let expired = Tree::with(algorithm, None, true);
            let limited = Tree::with(algorithm, Some(0), false);
            let (decoy, mid, root) = (
                honest.decoy.der(),
                honest.intermediate.der(),
                honest.root.der(),
            );
            let mut cases = vec![
                (
                    &honest,
                    vec![honest.leaf(OUTSIDE), decoy.clone(), mid.clone()],
                ),
                (&honest, vec![honest.leaf(INSIDE), decoy.clone(), mid, root]),
                (&honest, vec![honest.leaf(OUTSIDE), decoy]),
                (
                    &expired,
                    vec![expired.leaf(INSIDE), expired.intermediate.der()],
                ),
                (
                    &limited,
                    vec![limited.leaf(INSIDE), limited.intermediate.der()],
                ),
            ];
            cases.extend(honest.forgeries().map(|presented| (&honest, presented)));
            for (tree, presented) in cases {
                let anchor =
                    ServerAnchor::from_pem(tree.root.cert.pem().as_bytes()).expect("anchor");
                let mut verifier = anchored_verifier(&anchor, &provider).expect("verifier");
                let scoped = Scoped::shared();
                verifier.policed = Some(Policed::new(
                    Arc::clone(&scoped) as Arc<dyn crate::policy::PeerPolicy>,
                    None,
                ));
                let pure = path::prove(&presented, &verifier.live, now, path::pure_algs()).ok();
                let ders: Vec<CertificateDer<'_>> = presented
                    .iter()
                    .map(|der| CertificateDer::from(der.as_slice()))
                    .collect();
                let native = verifier.verify_server_cert(
                    &ders[0],
                    &ders[1..],
                    &ServerName::IpAddress(PEER.into()),
                    &[],
                    now,
                );
                assert_eq!(scoped.chains(), Vec::from_iter(pure.clone()));
                let admitted = pure.is_some_and(|chain| {
                    crate::policy::PeerPolicy::admit_chain(&*Scoped::shared(), &chain).is_ok()
                });
                assert_eq!(native.is_ok(), admitted);
            }
        }
    }

    #[test]
    fn a_root_limited_to_no_intermediate_refuses_a_path_through_the_anchors_intermediate() {
        let root = authority("root", Some(0), None);
        let mid = authority("mid", None, Some(&root));
        let verifier = verifier_over(&[&mid, &root]);
        let refused = verify(&verifier, &leaf_under(&mid), &[]).expect_err("path length");
        assert!(matches!(
            refused,
            connectrpc::rustls::Error::InvalidCertificate(CertificateError::Other(_))
        ));
        // The same root directly under the leaf holds no intermediate.
        verify(&verifier, &leaf_under(&root), &[]).expect("no intermediate");
    }

    #[test]
    fn a_root_limited_to_one_intermediate_admits_one_and_refuses_two() {
        let root = authority("root", Some(1), None);
        let mid = authority("mid", None, Some(&root));
        let verifier = verifier_over(&[&mid, &root]);
        verify(&verifier, &leaf_under(&mid), &[]).expect("one intermediate");

        let deeper = authority("deeper", None, Some(&mid));
        let verifier = verifier_over(&[&deeper, &mid, &root]);
        verify(&verifier, &leaf_under(&deeper), &[]).expect_err("two intermediates");
    }

    #[test]
    fn an_intermediate_the_peer_presents_counts_against_the_root_limit() {
        let root = authority("root", Some(0), None);
        let mid = authority("mid", None, Some(&root));
        let leaf = leaf_under(&mid);
        let verifier = verifier_over(&[&root]);
        verify(&verifier, &leaf, &[mid.cert.der().clone()]).expect_err("path length");

        let roomy = authority("roomy", Some(1), None);
        let mid = authority("mid", None, Some(&roomy));
        let verifier = verifier_over(&[&roomy]);
        verify(&verifier, &leaf_under(&mid), &[mid.cert.der().clone()]).expect("within limit");
    }

    #[test]
    fn a_root_without_a_limit_admits_any_depth() {
        let root = authority("root", None, None);
        let mid = authority("mid", None, Some(&root));
        let deeper = authority("deeper", None, Some(&mid));
        let verifier = verifier_over(&[&deeper, &mid, &root]);
        verify(&verifier, &leaf_under(&deeper), &[]).expect("unlimited");
    }

    #[test]
    fn a_leaf_for_another_address_is_refused_for_its_name() {
        let root = authority("root", None, None);
        let verifier = verifier_over(&[&root]);
        let refused = verifier
            .verify_server_cert(
                &leaf_under(&root),
                &[],
                &ServerName::IpAddress(std::net::Ipv4Addr::new(192, 0, 2, 8).into()),
                &[],
                UnixTime::now(),
            )
            .expect_err("name");
        assert!(matches!(
            refused,
            connectrpc::rustls::Error::InvalidCertificate(CertificateError::NotValidForName)
        ));
    }

    #[test]
    fn a_limit_is_exceeded_only_by_more_intermediates_than_it_names() {
        assert_eq!(admits_path_len(None, 9), Ok(()));
        assert_eq!(admits_path_len(Some(2), 2), Ok(()));
        assert_eq!(
            admits_path_len(Some(2), 3),
            Err(webpki::Error::PathLenConstraintViolated)
        );
        assert_eq!(
            admits_path_len(Some(0), 1),
            Err(webpki::Error::PathLenConstraintViolated)
        );
    }

    #[tokio::test]
    async fn the_report_lists_each_started_phase_with_its_cost() {
        let phases = Phases::new();
        phases.run(Phase::Dns, std::future::ready(())).await;
        phases
            .run(Phase::Tcp, tokio::time::sleep(Duration::from_millis(2)))
            .await;
        let report = phases.report();
        assert!(
            report.starts_with("dns ") && report.contains(", tcp "),
            "{report}"
        );
        assert!(report.ends_with("ms"), "{report}");
        assert!(
            !report.contains("running") && !report.contains("tls"),
            "{report}"
        );
    }

    #[tokio::test]
    async fn the_report_shows_the_running_phase_with_its_time_so_far() {
        let phases = Phases::new();
        phases.run(Phase::Dns, std::future::ready(())).await;
        let outcome = tokio::time::timeout(
            Duration::from_millis(5),
            phases.run(Phase::Tcp, std::future::pending::<()>()),
        )
        .await;
        assert!(outcome.is_err());
        let report = phases.report();
        assert!(
            report.starts_with("dns ") && report.contains(", tcp running for "),
            "{report}"
        );
    }

    #[tokio::test]
    async fn the_scheduling_report_gives_the_first_poll_and_the_driver_load() {
        let phases = Phases::new();
        let metrics = crate::driver::handle().metrics();
        assert!(
            phases
                .scheduling(&metrics)
                .starts_with("never polled, driver runtime ")
        );
        phases.first_polled();
        phases.first_polled();
        let report = phases.scheduling(&metrics);
        assert!(
            report.starts_with("first polled after ")
                && report.contains(" tasks alive, queue depth "),
            "{report}"
        );
    }

    #[test]
    fn durations_render_in_milliseconds_with_microsecond_precision() {
        assert_eq!(millis(5), "0.005ms");
        assert_eq!(millis(1_500), "1.500ms");
        assert_eq!(millis(249_600), "249.600ms");
    }

    #[tokio::test]
    async fn a_tripped_bound_names_the_phase_still_running() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        // Accepts and then says nothing, so the TLS handshake never finishes.
        let silent = tokio::spawn(async move {
            let held = listener.accept().await.expect("accept");
            std::future::pending::<()>().await;
            drop(held);
        });
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth();
        let connector = Connector::new(
            Some(Arc::new(config)),
            Duration::from_secs(1),
            Duration::from_millis(100),
        );
        let uri: Uri = format!("https://127.0.0.1:{port}/").parse().expect("uri");

        let error = connector
            .connect(&uri)
            .await
            .err()
            .expect("the bound trips");
        let message = error.to_string();
        assert!(
            message.contains("did not complete within 100ms (dns ")
                && message.contains(", tls running for "),
            "{message}"
        );
        silent.abort();
    }

    #[tokio::test]
    async fn events_name_the_peer_without_its_userinfo_path_or_query() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let _guard = tracing::subscriber::set_default(Capture(Arc::clone(&events)));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let secret = format!("http://alice:hunter2@127.0.0.1:{port}/private/path?token=abc");
        let connector = Connector::new(None, Duration::from_secs(1), Duration::from_secs(5));
        let uri: Uri = secret.parse().expect("uri");

        connector.connect(&uri).await.expect("cleartext connect");
        let rejected = {
            let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
                .with_safe_default_protocol_versions()
                .expect("versions")
                .with_root_certificates(RootCertStore::empty())
                .with_no_client_auth();
            let tripping = Connector::new(
                Some(Arc::new(config)),
                Duration::from_secs(1),
                Duration::from_millis(50),
            );
            let uri: Uri = secret.replace("http:", "https:").parse().expect("uri");
            tripping
                .connect(&uri)
                .await
                .map(drop)
                .expect_err("the bound trips")
        };
        drop(rejected);

        let events = events.lock().expect("events");
        let established = events
            .iter()
            .find(|e| e.contains("connection_established"))
            .expect("the success event");
        let exceeded = events
            .iter()
            .find(|e| e.contains("connection_establishment_bound_exceeded"))
            .expect("the bound event");
        for event in [established, exceeded] {
            assert!(
                event.contains(&format!("peer=127.0.0.1:{port} ")),
                "{event}"
            );
            for leaked in ["alice", "hunter2", "private", "token"] {
                assert!(!event.contains(leaked), "{leaked} in {event}");
            }
        }
    }

    /// A certificate authority's parameters and key, naming `uri` when given.
    fn ca_params(uri: Option<&str>) -> (rcgen::CertificateParams, rcgen::KeyPair) {
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        if let Some(uri) = uri {
            params.subject_alt_names = vec![rcgen::SanType::URI(uri.try_into().expect("uri"))];
        }
        (params, rcgen::KeyPair::generate().expect("key"))
    }

    /// A root authority and, under it, an intermediate naming `uri` when given:
    /// the root store that trusts the root, the leaf for `name` and what a
    /// server presents beside it.
    fn rooted(name: &str, uri: Option<&str>) -> (RootCertStore, Vec<CertificateDer<'static>>) {
        let (params, root_key) = ca_params(None);
        let root = params.self_signed(&root_key).expect("root");
        let (params, mid_key) = ca_params(uri);
        let mid = params.signed_by(&mid_key, &root, &root_key).expect("mid");
        let leaf_key = rcgen::KeyPair::generate().expect("key");
        let leaf = rcgen::CertificateParams::new(vec![name.to_owned()])
            .expect("params")
            .signed_by(&leaf_key, &mid, &mid_key)
            .expect("leaf");
        let mut roots = RootCertStore::empty();
        roots.add(root.der().clone()).expect("anchor");
        (roots, vec![leaf.der().clone(), mid.der().clone()])
    }

    fn rooted_verdict(
        roots: RootCertStore,
        chain: &[CertificateDer<'static>],
        host: &str,
    ) -> Result<(), std::io::Error> {
        let verifier = RootedHostVerifier {
            roots,
            algorithms: connectrpc::rustls::crypto::aws_lc_rs::default_provider()
                .signature_verification_algorithms,
        };
        let name = ServerName::try_from(host.to_owned()).expect("name");
        verifier
            .verify_server_cert(&chain[0], &chain[1..], &name, &[], UnixTime::now())
            .map(|_| ())
            .map_err(std::io::Error::other)
    }

    #[test]
    fn a_server_only_dial_admits_a_host_name_off_a_path_without_workload_authorities() {
        const HOST: &str = "openbao.vault.svc";
        let (roots, chain) = rooted(HOST, None);
        rooted_verdict(roots.clone(), &chain, HOST).expect("admitted");

        let other = rooted_verdict(roots, &chain, "vault.vault.svc").expect_err("wrong host");
        assert!(is_identity_refusal(&other), "{other}");

        let (roots, spiffe) = rooted(HOST, Some("spiffe://td/o/A/svc/ca"));
        let issued = rooted_verdict(roots, &spiffe, HOST).expect_err("SPIFFE-issued");
        assert!(is_identity_refusal(&issued), "{issued}");

        let (foreign, _) = rooted(HOST, None);
        let unrooted = rooted_verdict(foreign, &chain, HOST).expect_err("another root");
        assert!(!is_identity_refusal(&unrooted), "{unrooted}");
        assert!(is_certificate_refusal(&unrooted), "{unrooted}");
    }

    #[test]
    fn a_server_only_dial_refuses_a_leaf_naming_a_spiffe_id() {
        const HOST: &str = "secrets-origin";
        let (params, root_key) = ca_params(None);
        let root = params.self_signed(&root_key).expect("root");
        let intermediate = |uri: Option<&str>| {
            let (params, key) = ca_params(uri);
            let cert = params.signed_by(&key, &root, &root_key).expect("mid");
            (cert, key)
        };
        let leaf = |issuer: &rcgen::Certificate, issuer_key: &rcgen::KeyPair| {
            let mut params = rcgen::CertificateParams::new(vec![HOST.to_owned()]).expect("params");
            params.subject_alt_names.push(rcgen::SanType::URI(
                "spiffe://td/o/A/svc/x".try_into().expect("uri"),
            ));
            let key = rcgen::KeyPair::generate().expect("key");
            let cert = params.signed_by(&key, issuer, issuer_key).expect("leaf");
            cert.der().clone()
        };
        let trusting = |certs: &[&rcgen::Certificate]| {
            let mut roots = RootCertStore::empty();
            for cert in certs {
                roots.add(cert.der().clone()).expect("anchor");
            }
            roots
        };
        let (named, named_key) = intermediate(Some("spiffe://td/o/A/svc/ca"));
        let (plain, plain_key) = intermediate(None);

        let cases = [
            (
                "signed by the root",
                trusting(&[&root]),
                vec![leaf(&root, &root_key)],
            ),
            (
                "issuer held as a root",
                trusting(&[&root, &named]),
                vec![leaf(&named, &named_key), named.der().clone()],
            ),
            (
                "under a plain intermediate",
                trusting(&[&root]),
                vec![leaf(&plain, &plain_key), plain.der().clone()],
            ),
        ];
        for (case, roots, chain) in cases {
            let refused = rooted_verdict(roots, &chain, HOST).expect_err(case);
            assert!(is_identity_refusal(&refused), "{case}: {refused}");
        }
    }
}

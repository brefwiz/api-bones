// SPDX-License-Identifier: MIT
//! What one connection's socket has done, recorded as it happens, so a failure
//! can state it. Recording never fails a call.

use std::error::Error;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use connectrpc::ConnectError;
use connectrpc::rustls::client::ResolvesClientCert;
use connectrpc::rustls::sign::CertifiedKey;
use connectrpc::rustls::{ClientConfig, ProtocolVersion, SignatureScheme};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::wire::{Carried, presented};
use crate::{
    CertificateFault, PresentedIdentity, TlsVersion, WireErrorCode, WireFacts, WireRecorder,
    WireStage,
};

#[derive(Debug, Default)]
struct State {
    dialed: bool,
    remote: Option<SocketAddr>,
    connected: bool,
    tls_started: bool,
    tls_version: Option<TlsVersion>,
    alpn: Option<String>,
    presented: Option<PresentedIdentity>,
    written: u64,
    read: u64,
    /// The first failure the byte stream itself reported.
    failed: Option<WireErrorCode>,
    /// The first certificate refusal seen on this connection.
    certificate: Option<CertificateFault>,
}

/// The record of one connection, shared by everything that observes it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Socket(Arc<Mutex<State>>);

impl Socket {
    fn state(&self) -> MutexGuard<'_, State> {
        // Every update is a single assignment, so a poisoned state is whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Name resolution started: from here a failure carries facts.
    pub(crate) fn dialing(&self) {
        self.state().dialed = true;
    }

    pub(crate) fn connecting(&self, remote: SocketAddr) {
        self.state().remote = Some(remote);
    }

    pub(crate) fn connected(&self) {
        self.state().connected = true;
    }

    pub(crate) fn tls_started(&self) {
        self.state().tls_started = true;
    }

    pub(crate) fn tls_completed(&self, version: Option<ProtocolVersion>, alpn: Option<&[u8]>) {
        let mut state = self.state();
        state.tls_version = match version {
            Some(ProtocolVersion::TLSv1_2) => Some(TlsVersion::Tls12),
            Some(ProtocolVersion::TLSv1_3) => Some(TlsVersion::Tls13),
            _ => None,
        };
        state.alpn = alpn.map(|alpn| String::from_utf8_lossy(alpn).into_owned());
    }

    /// `config` with its client certificate resolver recording what this
    /// connection's handshake sends.
    pub(crate) fn recording(&self, config: &ClientConfig) -> Arc<ClientConfig> {
        let mut config = config.clone();
        config.client_auth_cert_resolver = Arc::new(Recording {
            inner: Arc::clone(&config.client_auth_cert_resolver),
            socket: self.clone(),
        });
        Arc::new(config)
    }

    /// The code of `error`, keeping the certificate fault it names.
    fn io_code(&self, error: &io::Error) -> WireErrorCode {
        if let Some(fault) = CertificateFault::from_io(error) {
            self.state().certificate.get_or_insert(fault);
        }
        WireErrorCode::from_io(error)
    }

    pub(crate) fn facts(&self, stage: WireStage, error_code: WireErrorCode) -> WireFacts {
        let observed = self.state();
        WireFacts {
            remote: observed.remote,
            stage,
            tls_version: observed.tls_version,
            alpn: observed.alpn.clone(),
            bytes_written: observed.connected.then_some(observed.written),
            bytes_read: observed.connected.then_some(observed.read),
            error_code,
            presented: observed.presented.clone(),
            certificate: (error_code == WireErrorCode::CertificateRefused)
                .then(|| observed.certificate.unwrap_or(CertificateFault::Other)),
            hop_headers: Vec::new(),
        }
    }

    /// How far the dial got; `None` before it started.
    fn dial_stage(&self) -> Option<WireStage> {
        let state = self.state();
        if !state.dialed {
            return None;
        }
        Some(if state.remote.is_none() {
            WireStage::Dns
        } else if !state.connected {
            WireStage::TcpConnect
        } else if state.tls_started && state.tls_version.is_none() {
            WireStage::TlsHandshake
        } else {
            WireStage::BeforeRequestWrite
        })
    }

    /// The facts of a failed dial; `None` when it was refused before dialing.
    pub(crate) fn dial_failure(&self, error: &(dyn Error + 'static)) -> Option<WireFacts> {
        let stage = self.dial_stage()?;
        let noted = self.state().failed;
        let mut code = None;
        let mut current = Some(error);
        while let Some(link) = current {
            if let Some(io) = link.downcast_ref::<io::Error>() {
                code = Some(self.io_code(io));
                break;
            }
            if link.is::<tokio::time::error::Elapsed>() {
                code = Some(WireErrorCode::TimedOut);
                break;
            }
            if let Some(h2) = link.downcast_ref::<h2::Error>() {
                code = Some(self.h2_code(h2));
                break;
            }
            current = link.source();
        }
        Some(self.facts(stage, WireErrorCode::at(stage, code.or(noted))))
    }

    /// The code of a request's or response's h2 failure: the stream's own
    /// reset or GOAWAY code, else what broke the byte stream.
    fn h2_code(&self, error: &h2::Error) -> WireErrorCode {
        let noted = self.state().failed;
        if let Some(io) = error.get_io() {
            noted.unwrap_or_else(|| self.io_code(io))
        } else if let Some(reason) = error.reason() {
            WireErrorCode::from_h2_code(reason.into())
        } else {
            noted.unwrap_or(WireErrorCode::Other)
        }
    }

    /// The facts of a failure on an established connection.
    pub(crate) fn stream_failure(&self, stage: WireStage, error: Option<&h2::Error>) -> WireFacts {
        let code = match error {
            Some(error) => self.h2_code(error),
            None => self.state().failed.unwrap_or(WireErrorCode::Other),
        };
        self.facts(stage, code)
    }
}

/// The socket of the dial a peer's connection slot is running, shared with the
/// requests queued behind it.
pub(crate) type Dialing = Arc<Mutex<Option<Socket>>>;

#[derive(Debug, Default)]
enum Riding {
    /// No dial started and no connection picked.
    #[default]
    Nothing,
    /// Queued for the peer's connection, behind its dial when one runs.
    Queued(Dialing),
    /// Dialing a connection.
    Dialing(Socket),
    /// On a connection, up to the response head.
    Sending {
        socket: Socket,
        written: Arc<AtomicBool>,
        reused: bool,
    },
}

/// What a request's current attempt rides, held outside the attempt's future so
/// a failure that drops the future can still state its facts.
#[derive(Clone, Debug, Default)]
pub(crate) struct Probe(Arc<Mutex<Riding>>);

impl Probe {
    fn riding(&self) -> MutexGuard<'_, Riding> {
        // Every update is a single assignment, so a poisoned state is whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new attempt, queued for the peer's connection.
    pub(crate) fn queued(&self, dialing: &Dialing) {
        *self.riding() = Riding::Queued(Arc::clone(dialing));
    }

    /// The attempt dials for itself.
    pub(crate) fn dialing(&self, socket: &Socket) {
        *self.riding() = Riding::Dialing(socket.clone());
    }

    /// The attempt picked a connection; `written` turns true once its request
    /// has ended.
    pub(crate) fn sending(&self, socket: Socket, written: &Arc<AtomicBool>, reused: bool) {
        *self.riding() = Riding::Sending {
            socket,
            written: Arc::clone(written),
            reused,
        };
    }

    /// The facts of the attempt were it dropped now; `None` before a dial
    /// started or a connection was picked.
    fn dropped(&self) -> Option<WireFacts> {
        let dialed = |socket: &Socket| {
            socket
                .dial_stage()
                .map(|stage| socket.facts(stage, WireErrorCode::Canceled))
        };
        match &*self.riding() {
            Riding::Nothing => None,
            Riding::Queued(dialing) => dialing
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .and_then(dialed),
            Riding::Dialing(socket) => dialed(socket),
            Riding::Sending {
                socket,
                written,
                reused,
            } => {
                let stage = if written.load(Ordering::SeqCst) {
                    WireStage::AfterRequestWrite
                } else {
                    WireStage::BeforeRequestWrite
                };
                let stage = if *reused { stage.reused() } else { stage };
                Some(socket.facts(stage, WireErrorCode::Canceled))
            }
        }
    }

    /// `refusal`, which dropped the attempt, carrying what the attempt rode.
    pub(crate) fn attach(&self, refusal: ConnectError) -> ConnectError {
        match self.dropped() {
            Some(facts) => Carried::attach(refusal, facts),
            None => refusal,
        }
    }
}

/// Records what a request's attempt rode if its send is dropped unfinished.
pub(crate) struct Unfinished {
    probe: Probe,
    recorder: Option<WireRecorder>,
}

impl Unfinished {
    pub(crate) const fn new(probe: Probe, recorder: Option<WireRecorder>) -> Self {
        Self { probe, recorder }
    }

    /// The send finished, so its own outcome states what happened. Returns the
    /// recorder, for the response body.
    pub(crate) fn finished(mut self) -> Option<WireRecorder> {
        self.recorder.take()
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        if let Some(facts) = self.probe.dropped() {
            recorder.record(facts);
        }
    }
}

/// A byte stream that records its failures, and its byte counts when it is the
/// socket itself.
pub(crate) struct Tap<T> {
    inner: T,
    socket: Socket,
    counts: bool,
}

impl<T> Tap<T> {
    /// Over the socket: counts what crosses it.
    pub(crate) fn socket(inner: T, socket: Socket) -> Self {
        Self {
            inner,
            socket,
            counts: true,
        }
    }

    /// Over TLS: sees the alerts the socket cannot.
    pub(crate) fn session(inner: T, socket: Socket) -> Self {
        Self {
            inner,
            socket,
            counts: false,
        }
    }

    fn note<V>(&self, polled: &Poll<io::Result<V>>) {
        if let Poll::Ready(Err(error)) = polled {
            if error.kind() != io::ErrorKind::Interrupted {
                let code = self.socket.io_code(error);
                self.socket.state().failed.get_or_insert(code);
            }
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Tap<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        if self.counts {
            self.socket.state().read += (buf.filled().len() - before) as u64;
        }
        self.note(&polled);
        polled
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Tap<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let polled = Pin::new(&mut self.inner).poll_write(cx, buf);
        if self.counts {
            if let Poll::Ready(Ok(written)) = &polled {
                self.socket.state().written += *written as u64;
            }
        }
        self.note(&polled);
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let polled = Pin::new(&mut self.inner).poll_flush(cx);
        self.note(&polled);
        polled
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[derive(Debug)]
struct Recording {
    inner: Arc<dyn ResolvesClientCert>,
    socket: Socket,
}

impl ResolvesClientCert for Recording {
    fn resolve(
        &self,
        root_hint_subjects: &[&[u8]],
        sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        let resolved = self.inner.resolve(root_hint_subjects, sigschemes);
        // A key that fits no offered scheme is not sent.
        if let Some(certified) = resolved
            .as_ref()
            .filter(|certified| certified.key.choose_scheme(sigschemes).is_some())
        {
            self.socket.state().presented = certified.cert.first().and_then(|leaf| presented(leaf));
        }
        resolved
    }

    fn only_raw_public_keys(&self) -> bool {
        self.inner.only_raw_public_keys()
    }

    fn has_certs(&self) -> bool {
        self.inner.has_certs()
    }
}

#[cfg(test)]
mod tests {
    use connectrpc::ErrorCode;

    use super::*;
    use crate::identity::Refusal;
    use crate::wire_facts;

    fn address() -> SocketAddr {
        "192.0.2.7:443".parse().expect("address")
    }

    fn dropped(probe: &Probe) -> Option<(WireStage, WireErrorCode)> {
        probe.dropped().map(|facts| (facts.stage, facts.error_code))
    }

    #[test]
    fn a_probe_states_nothing_until_a_dial_starts() {
        let probe = Probe::default();
        assert_eq!(dropped(&probe), None);
        let slot = Dialing::default();
        probe.queued(&slot);
        assert_eq!(dropped(&probe), None);
        let socket = Socket::default();
        probe.dialing(&socket);
        assert_eq!(dropped(&probe), None);
        let refusal = probe.attach(ConnectError::deadline_exceeded("passed"));
        assert!(wire_facts(&refusal).is_none());
    }

    #[test]
    fn a_dropped_dial_is_canceled_at_the_stage_it_reached() {
        let socket = Socket::default();
        let slot = Dialing::default();
        let queued = Probe::default();
        queued.queued(&slot);
        let dialer = Probe::default();
        dialer.dialing(&socket);
        *slot.lock().expect("slot") = Some(socket.clone());

        socket.dialing();
        for probe in [&queued, &dialer] {
            assert_eq!(
                dropped(probe),
                Some((WireStage::Dns, WireErrorCode::Canceled))
            );
        }
        socket.connecting(address());
        assert_eq!(
            dropped(&dialer),
            Some((WireStage::TcpConnect, WireErrorCode::Canceled))
        );
        socket.connected();
        socket.tls_started();
        assert_eq!(
            dropped(&queued),
            Some((WireStage::TlsHandshake, WireErrorCode::Canceled))
        );
    }

    #[test]
    fn a_dropped_send_states_the_write_and_the_reuse() {
        let socket = Socket::default();
        socket.dialing();
        socket.connecting(address());
        socket.connected();
        let written = Arc::new(AtomicBool::new(false));
        let probe = Probe::default();
        probe.sending(socket, &written, true);
        assert_eq!(
            dropped(&probe),
            Some((WireStage::ReusedBeforeRequestWrite, WireErrorCode::Canceled))
        );
        written.store(true, Ordering::SeqCst);
        let refusal = probe.attach(ConnectError::deadline_exceeded("passed"));
        assert_eq!(refusal.code, ErrorCode::DeadlineExceeded);
        let facts = wire_facts(&refusal).expect("facts");
        assert_eq!(facts.stage, WireStage::ReusedAfterRequestWrite);
        assert_eq!(facts.remote, Some(address()));
    }

    #[test]
    fn only_an_unfinished_send_fills_its_recorder() {
        let socket = Socket::default();
        socket.dialing();
        let probe = Probe::default();
        probe.dialing(&socket);
        let recorder = WireRecorder::default();

        let finished = Unfinished::new(probe.clone(), Some(recorder.clone()));
        assert!(finished.finished().is_some());
        assert_eq!(recorder.take(), None);

        drop(Unfinished::new(Probe::default(), Some(recorder.clone())));
        assert_eq!(recorder.take(), None, "nothing was dialed");

        drop(Unfinished::new(probe, Some(recorder.clone())));
        let facts = recorder.take().expect("facts");
        assert_eq!(facts.stage, WireStage::Dns);
        assert_eq!(facts.error_code, WireErrorCode::Canceled);
        assert_eq!(recorder.take(), None, "taken once");
    }

    #[test]
    fn a_refused_destination_is_not_a_dns_failure() {
        let socket = Socket::default();
        socket.dialing();
        let unresolved = socket
            .dial_failure(&io::Error::other("no such host"))
            .expect("facts");
        assert_eq!(unresolved.stage, WireStage::Dns);
        assert_eq!(unresolved.error_code, WireErrorCode::DnsFailed);

        socket.connecting(address());
        let refused = Refusal::PeerDestinationRefused.into_error("never dialed");
        let facts = socket.dial_failure(&refused).expect("facts");
        assert_eq!(facts.stage, WireStage::TcpConnect);
        assert_eq!(facts.error_code, WireErrorCode::Other);
        assert_eq!(facts.remote, Some(address()));
    }
}

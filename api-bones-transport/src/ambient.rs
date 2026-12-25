// SPDX-License-Identifier: MIT
//! The workload identity of an ambient transport, taken from the SPIFFE
//! Workload API: where each dial gets its certificate and trust, and the
//! connections of the identity current now.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use connectrpc::ConnectError;
use connectrpc::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use quorumauth_spiffe_client::{
    Freshness, SvidWatcher, ValidatedSvid, WORKLOAD_API_SOCKET_DEFAULT,
};
use tokio::sync::OnceCell;
use tokio_rustls::TlsConnector;
use x509_parser::prelude::{FromDer as _, X509Certificate};

use crate::anchor::{self, AnchorError, ServerAnchor};
use crate::conn::Lifecycle;
use crate::connector::{self, Connector};
use crate::identity::Refusal;
use crate::policy::{PeerPolicy, Policed};
use crate::pool::Pool;

/// The watch on the Workload API, started by the first dial that asks for it.
pub(crate) struct Source {
    socket: String,
    watcher: OnceCell<Arc<SvidWatcher>>,
    /// The trust bundle the last dial read, with the anchor built of it.
    anchored: Mutex<Option<(Vec<u8>, Arc<ServerAnchor>)>>,
    /// Reports the watch as live and last synced at this instant.
    #[cfg(test)]
    synced: Option<std::time::Instant>,
}

impl Source {
    /// The Workload API the platform projects into the workload.
    pub(crate) fn platform() -> Self {
        Self::at(WORKLOAD_API_SOCKET_DEFAULT.to_owned())
    }

    pub(crate) fn at(socket: String) -> Self {
        Self {
            socket,
            watcher: OnceCell::new(),
            anchored: Mutex::default(),
            #[cfg(test)]
            synced: None,
        }
    }

    /// A source over the Workload API at `socket`.
    #[cfg(test)]
    pub(crate) fn at_for_test(socket: &str) -> Self {
        Self::at(socket.to_owned())
    }

    async fn watcher(&self) -> Result<&Arc<SvidWatcher>, ConnectError> {
        self.watcher
            .get_or_try_init(|| async {
                // A zero window is one attempt: an absent Workload API refuses
                // the dial at once, and the next dial asks again.
                SvidWatcher::start_within(&self.socket, Duration::ZERO)
                    .await
                    .map(Arc::new)
                    .map_err(|error| {
                        tracing::warn!(
                            target: "api_bones_transport",
                            event = "workload_identity_unavailable",
                            socket = %self.socket,
                            error = %format!("{error:#}"),
                        );
                        Refusal::WorkloadIdentityUnavailable
                            .into_error("no SPIFFE Workload API answered")
                    })
            })
            .await
    }

    /// How current the view of the watch is, once it has started.
    fn freshness(&self) -> Option<Freshness> {
        #[cfg(test)]
        if let Some(synced) = self.synced {
            return Some(Freshness {
                last_synced: Some(synced),
                source: quorumauth_spiffe_client::SourceKind::Live,
            });
        }
        self.watcher.get().map(|watcher| watcher.freshness())
    }

    /// The identity to call with now, starting the watch if none runs. Refused
    /// without a Workload API, once the view of the watch is stale and once the
    /// certificate expired.
    async fn svid(&self) -> Result<Arc<ValidatedSvid>, ConnectError> {
        let svid = self.watcher().await?.current();
        self.usable(&svid)?;
        Ok(svid)
    }

    /// Refuses `svid` once the view of the watch is stale or the certificate
    /// expired.
    fn usable(&self, svid: &ValidatedSvid) -> Result<(), ConnectError> {
        let freshness = self.freshness();
        let current = max_age(&svid.leaf_der)
            .zip(freshness.as_ref())
            .is_some_and(|(max_age, freshness)| !freshness.is_stale(max_age));
        if !current {
            tracing::warn!(
                target: "api_bones_transport",
                event = "workload_identity_stale",
                age_secs = freshness
                    .as_ref()
                    .and_then(Freshness::age)
                    .map(|age| age.as_secs()),
            );
            return Err(Refusal::WorkloadIdentityUnavailable
                .into_error("the workload identity is no longer current"));
        }
        if anchor::now_unix() >= svid.not_after.unix_timestamp() {
            tracing::warn!(
                target: "api_bones_transport",
                event = "workload_identity_expired",
                not_after = svid.not_after.unix_timestamp(),
            );
            return Err(
                Refusal::WorkloadIdentityUnavailable.into_error("the workload identity expired")
            );
        }
        Ok(())
    }

    /// The anchor of `bundle`, built again only when the bundle's bytes change.
    fn anchor(&self, bundle: &[u8]) -> Result<Arc<ServerAnchor>, AnchorError> {
        // A single assignment, so a poisoned state is whole.
        let mut held = self.anchored.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, anchor)) = held.as_ref().filter(|(of, _)| of == bundle) {
            return Ok(Arc::clone(anchor));
        }
        let anchor = Arc::new(ServerAnchor::from_der_bundle(bundle)?);
        *held = Some((bundle.to_vec(), Arc::clone(&anchor)));
        Ok(anchor)
    }

    /// The identity the watch holds, once it has started.
    fn current(&self) -> Option<Arc<ValidatedSvid>> {
        self.watcher.get().map(|watcher| watcher.current())
    }
}

/// What a connector asks for the TLS client of its next dial.
#[derive(Clone)]
pub(crate) struct Dialer {
    source: Arc<Source>,
    policy: Arc<dyn PeerPolicy>,
    /// The identity of the first dial of the pool this belongs to.
    dialed: Arc<OnceLock<Arc<ValidatedSvid>>>,
}

impl Dialer {
    /// A TLS client presenting the identity current now and trusting its bundle
    /// alone.
    pub(crate) async fn tls(&self) -> Result<TlsConnector, ConnectError> {
        let svid = self.source.svid().await?;
        let anchor = self
            .source
            .anchor(&svid.bundle_der)
            .map_err(AnchorError::into_error)?;
        let chain = std::iter::once(&svid.leaf_der)
            .chain(&svid.intermediates_der)
            .map(|der| CertificateDer::from(der.clone()))
            .collect();
        let key = PrivatePkcs8KeyDer::from(svid.private_key_der().to_vec()).into();
        let policed = Policed::new(Arc::clone(&self.policy), Some(svid.spiffe_id.clone()));
        let tls = connector::workload_tls(&anchor, chain, key, policed)?;
        self.dialed.get_or_init(|| svid);
        Ok(tls)
    }
}

/// The connections of one identity.
struct Generation {
    dialed: Arc<OnceLock<Arc<ValidatedSvid>>>,
    pool: Arc<Pool>,
}

/// The connections of an ambient transport and its clones. A new identity opens
/// new connections; the ones of the identity before finish their requests and
/// close.
pub(crate) struct Ambient {
    source: Arc<Source>,
    policy: Arc<dyn PeerPolicy>,
    bounds: (Duration, Duration),
    lifecycle: Lifecycle,
    held: Mutex<Generation>,
}

impl Ambient {
    /// `bounds` are the `(TCP connect, whole establishment)` bounds of a dial.
    pub(crate) fn new(
        source: Source,
        policy: Arc<dyn PeerPolicy>,
        bounds: (Duration, Duration),
        lifecycle: Lifecycle,
    ) -> Self {
        let source = Arc::new(source);
        let held = Mutex::new(generation(&source, &policy, bounds, lifecycle));
        Self {
            source,
            policy,
            bounds,
            lifecycle,
            held,
        }
    }

    /// The SPIFFE ID of the identity a dial would present now.
    pub(crate) async fn own_spiffe_id(&self) -> Result<String, ConnectError> {
        Ok(self.source.svid().await?.spiffe_id.clone())
    }

    /// Refuses a request once the identity of the watch may no longer be used,
    /// which an open connection would carry unasked. Before the watch starts
    /// there is no identity to judge: the first dial asks.
    pub(crate) fn admit(&self) -> Result<(), ConnectError> {
        self.source
            .current()
            .map_or(Ok(()), |svid| self.source.usable(&svid))
    }

    /// The pool of the identity current now.
    pub(crate) fn pool(&self) -> Arc<Pool> {
        // A single assignment, so a poisoned state is whole.
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let rotated = held
            .dialed
            .get()
            .zip(self.source.current())
            .is_some_and(|(dialed, current)| !same_identity(dialed, &current));
        if rotated {
            *held = generation(&self.source, &self.policy, self.bounds, self.lifecycle);
        }
        Arc::clone(&held.pool)
    }
}

fn generation(
    source: &Arc<Source>,
    policy: &Arc<dyn PeerPolicy>,
    (tcp, establishment): (Duration, Duration),
    lifecycle: Lifecycle,
) -> Generation {
    let first_dial = Arc::new(OnceLock::new());
    let dialer = Dialer {
        source: Arc::clone(source),
        policy: Arc::clone(policy),
        dialed: Arc::clone(&first_dial),
    };
    Generation {
        dialed: first_dial,
        pool: Arc::new(Pool::new(
            Connector::ambient(dialer, tcp, establishment),
            lifecycle,
        )),
    }
}

/// How long a view holding this leaf may go without a delivery.
/// Three quarters of the leaf's lifetime: the agent renews at half of it, so an older view missed a renewal.
fn max_age(leaf_der: &[u8]) -> Option<Duration> {
    let (_, leaf) = X509Certificate::from_der(leaf_der).ok()?;
    let validity = leaf.validity();
    let lifetime = validity.not_after.timestamp() - validity.not_before.timestamp();
    Some(Duration::from_secs(u64::try_from(lifetime).ok()?) * 3 / 4)
}

/// Whether two SVIDs present the same certificates and trust the same bundle.
fn same_identity(one: &ValidatedSvid, other: &ValidatedSvid) -> bool {
    one.leaf_der == other.leaf_der
        && one.intermediates_der == other.intermediates_der
        && one.bundle_der == other.bundle_der
}

#[cfg(test)]
#[path = "ambient_tests.rs"]
mod tests;

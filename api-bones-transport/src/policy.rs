// SPDX-License-Identifier: MIT
//! [`PeerPolicy`]: what a caller adds to the checks of a peer. It only
//! refuses: the transport's own checks run first and stand whatever the policy
//! answers.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::identity::{self, Refusal};

/// A caller's own rule over the peer of a connection.
///
/// The transport asks it after its own checks passed (the chain leads to the
/// anchor, the destination is one it dials), and still requires of the leaf
/// exactly one URI subjectAltName and no CA basic constraint. Any error
/// refuses the connection; nothing falls back to matching the URL host.
pub trait PeerPolicy: Send + Sync {
    /// The SPIFFE IDs one of which the peer must present, for a caller whose
    /// own SPIFFE ID is `own` (`None` when it presents none). An empty set
    /// refuses every peer, unless [`admits`](Self::admits) is overridden.
    ///
    /// # Errors
    /// The [`Refusal`] the connection fails with.
    fn accepted(&self, own: Option<&str>) -> Result<BTreeSet<String>, Refusal>;

    /// Whether `presented`, the one URI subjectAltName of a proven leaf that
    /// is not a CA, is a peer this caller accepts. The default is membership in
    /// [`accepted`](Self::accepted). A policy whose rule is no closed set
    /// overrides it; the transport then decides by this answer alone.
    ///
    /// # Errors
    /// The [`Refusal`] the connection fails with.
    fn admits(&self, own: Option<&str>, presented: &str) -> Result<bool, Refusal> {
        Ok(self.accepted(own)?.contains(presented))
    }

    /// A further check of the verified chain (DER, leaf first), asked only for
    /// a peer [`admits`](Self::admits) answers `true` for.
    ///
    /// # Errors
    /// The [`Refusal`] the connection fails with.
    fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal>;
}

/// Admits a verified chain under `policy`: the policy admits the one URI name
/// of a non-CA leaf, then the chain. A leaf without exactly one such name
/// never reaches the policy.
pub(crate) fn admit(
    policy: &dyn PeerPolicy,
    own: Option<&str>,
    chain: &[Vec<u8>],
) -> Result<(), Refusal> {
    let presented = identity::presented_uri(chain)?;
    if !policy.admits(own, &presented)? {
        return Err(Refusal::PeerIdentityRefused);
    }
    policy.admit_chain(chain)
}

/// The policy of a bootstrap transport: one SPIFFE ID, matched exactly. A
/// string that is no SPIFFE ID admits no peer.
#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
pub(crate) struct ExactPeer(pub(crate) String);

#[cfg(any(not(target_arch = "wasm32"), feature = "node-exchange"))]
impl PeerPolicy for ExactPeer {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(self
            .0
            .starts_with("spiffe://")
            .then(|| self.0.clone())
            .into_iter()
            .collect())
    }

    fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
        Ok(())
    }
}

/// A pinned set required on top of the caller's own policy, when it has one:
/// the peer passes both.
#[cfg(target_arch = "wasm32")]
pub(crate) struct Pinning {
    pub(crate) pin: crate::PeerPin,
    pub(crate) policy: Option<Arc<dyn PeerPolicy>>,
}

#[cfg(target_arch = "wasm32")]
impl PeerPolicy for Pinning {
    fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
        Ok(self.pin.ids().as_ref().clone())
    }

    fn admits(&self, own: Option<&str>, presented: &str) -> Result<bool, Refusal> {
        if !self.pin.ids().contains(presented) {
            return Ok(false);
        }
        self.policy
            .as_ref()
            .map_or(Ok(true), |policy| policy.admits(own, presented))
    }

    fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal> {
        self.policy
            .as_ref()
            .map_or(Ok(()), |policy| policy.admit_chain(chain))
    }
}

/// A policy and the SPIFFE ID its transport presents.
#[derive(Clone)]
pub(crate) struct Policed {
    policy: Arc<dyn PeerPolicy>,
    own: Option<String>,
}

impl Policed {
    pub(crate) fn new(policy: Arc<dyn PeerPolicy>, own: Option<String>) -> Self {
        Self { policy, own }
    }

    /// Whether this is `policy` itself.
    pub(crate) fn enforces(&self, policy: &Arc<dyn PeerPolicy>) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.policy), Arc::as_ptr(policy))
    }

    pub(crate) fn admit(&self, chain: &[Vec<u8>]) -> Result<(), Refusal> {
        admit(self.policy.as_ref(), self.own.as_deref(), chain)
    }
}

impl std::fmt::Debug for Policed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Policed")
            .field("own", &self.own)
            .finish_non_exhaustive()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rcgen::{BasicConstraints, CertificateParams, Ia5String, IsCa, KeyPair, SanType};

    use super::*;

    const PEER: &str = "spiffe://prod/svc/origin";

    struct Fixed {
        accepted: Result<Vec<&'static str>, Refusal>,
        chain: Result<(), Refusal>,
    }

    impl PeerPolicy for Fixed {
        fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
            self.accepted
                .clone()
                .map(|ids| ids.into_iter().map(str::to_owned).collect())
        }

        fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
            self.chain
        }
    }

    fn leaf(uris: &[&str]) -> Vec<Vec<u8>> {
        certificate(uris, IsCa::NoCa)
    }

    fn certificate(uris: &[&str], is_ca: IsCa) -> Vec<Vec<u8>> {
        let key = KeyPair::generate().expect("key");
        let mut params = CertificateParams::default();
        params.subject_alt_names = uris
            .iter()
            .map(|&uri| SanType::URI(Ia5String::try_from(uri).expect("ia5")))
            .collect();
        params.is_ca = is_ca;
        vec![
            params
                .self_signed(&key)
                .expect("certificate")
                .der()
                .to_vec(),
        ]
    }

    fn verdict(
        accepted: Result<Vec<&'static str>, Refusal>,
        chain_check: Result<(), Refusal>,
        chain: &[Vec<u8>],
    ) -> Result<(), Refusal> {
        let policy = Fixed {
            accepted,
            chain: chain_check,
        };
        admit(&policy, None, chain)
    }

    #[test]
    fn a_peer_is_admitted_only_when_every_check_passes() {
        let one = leaf(&[PEER]);
        assert_eq!(verdict(Ok(vec![PEER]), Ok(()), &one), Ok(()));
        let refused = Err(Refusal::PeerIdentityRefused);
        assert_eq!(verdict(Ok(vec![]), Ok(()), &one), refused);
        assert_eq!(
            verdict(Ok(vec!["spiffe://prod/svc/other"]), Ok(()), &one),
            refused
        );
        let two = leaf(&[PEER, "spiffe://prod/svc/other"]);
        assert_eq!(verdict(Ok(vec![PEER]), Ok(()), &two), refused);
    }

    /// Admits any SPIFFE ID under a prefix and names no closed set.
    #[derive(Default)]
    struct Under {
        asked: AtomicUsize,
    }

    impl PeerPolicy for Under {
        fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
            Ok(BTreeSet::new())
        }

        fn admits(&self, _own: Option<&str>, presented: &str) -> Result<bool, Refusal> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(presented.starts_with("spiffe://prod/svc/"))
        }

        fn admit_chain(&self, _chain: &[Vec<u8>]) -> Result<(), Refusal> {
            Ok(())
        }
    }

    #[test]
    fn a_predicate_decides_in_place_of_the_set() {
        let policy = Under::default();
        assert_eq!(admit(&policy, None, &leaf(&[PEER])), Ok(()));
        assert_eq!(
            admit(&policy, None, &leaf(&["spiffe://other/svc/origin"])),
            Err(Refusal::PeerIdentityRefused)
        );
        assert_eq!(policy.asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_predicate_is_never_asked_about_an_unfit_leaf() {
        let policy = Under::default();
        let unfit = [
            Vec::new(),
            leaf(&[]),
            leaf(&[PEER, "spiffe://prod/svc/other"]),
            certificate(&[PEER], IsCa::Ca(BasicConstraints::Unconstrained)),
        ];
        for chain in unfit {
            assert_eq!(
                admit(&policy, None, &chain),
                Err(Refusal::PeerIdentityRefused)
            );
        }
        assert_eq!(policy.asked.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_bootstrap_policy_admits_its_one_spiffe_id_exactly() {
        let exact = ExactPeer(PEER.to_owned());
        assert_eq!(admit(&exact, None, &leaf(&[PEER])), Ok(()));
        let refused = Err(Refusal::PeerIdentityRefused);
        for other in ["spiffe://prod/svc/origin/x", "spiffe://prod/svc/Origin"] {
            assert_eq!(admit(&exact, None, &leaf(&[other])), refused, "{other}");
        }
        let two = leaf(&[PEER, "spiffe://prod/svc/other"]);
        assert_eq!(admit(&exact, None, &two), refused);
        let bare = ExactPeer("https://origin.test".to_owned());
        let named = leaf(&["https://origin.test"]);
        assert_eq!(admit(&bare, None, &named), refused);
    }

    #[test]
    fn a_policy_error_is_the_refusal() {
        let one = leaf(&[PEER]);
        let failed = Err(Refusal::UnusableAnchor);
        assert_eq!(verdict(Err(Refusal::UnusableAnchor), Ok(()), &one), failed);
        assert_eq!(
            verdict(Ok(vec![PEER]), Err(Refusal::UnusableAnchor), &one),
            failed
        );
    }
}

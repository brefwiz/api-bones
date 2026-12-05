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
    /// refuses every peer.
    ///
    /// # Errors
    /// The [`Refusal`] the connection fails with.
    fn accepted(&self, own: Option<&str>) -> Result<BTreeSet<String>, Refusal>;

    /// A further check of the verified chain (DER, leaf first), asked only for
    /// a peer [`accepted`](Self::accepted) names.
    ///
    /// # Errors
    /// The [`Refusal`] the connection fails with.
    fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal>;
}

/// Admits a verified chain under `policy`: the one URI name of a non-CA leaf
/// is one the policy accepts, and the policy admits the chain.
pub(crate) fn admit(
    policy: &dyn PeerPolicy,
    own: Option<&str>,
    chain: &[Vec<u8>],
) -> Result<(), Refusal> {
    identity::admits_any(chain, &policy.accepted(own)?)?;
    policy.admit_chain(chain)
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
    use rcgen::{CertificateParams, Ia5String, KeyPair, SanType};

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
        let key = KeyPair::generate().expect("key");
        let mut params = CertificateParams::default();
        params.subject_alt_names = uris
            .iter()
            .map(|&uri| SanType::URI(Ia5String::try_from(uri).expect("ia5")))
            .collect();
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

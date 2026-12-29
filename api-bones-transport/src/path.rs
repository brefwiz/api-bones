// SPDX-License-Identifier: MIT
//! The path proof: what a peer presented, verified by webpki up to the live
//! certificates of an anchor.
//!
//! A host TLS stack's chain is what its issuer lookup walked, by name and key
//! identifier, and need not be the chain whose signatures verified. A peer
//! policy is therefore only ever shown a chain built here: leaf first, every
//! certificate signed by the next, ending at a self-signed certificate of the
//! anchor.

#[cfg(any(not(target_arch = "wasm32"), feature = "operator-credential"))]
use pki_types::ServerName;
use pki_types::{CertificateDer, SignatureVerificationAlgorithm, UnixTime};
#[cfg(feature = "operator-credential")]
use quorumauth_spiffe_client::chain_rule::{Route, path_rule};
use x509_parser::extensions::KeyUsage;
use x509_parser::prelude::{FromDer as _, X509Certificate};

use crate::anchor::LiveAnchor;

/// What a refused proof states.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) const UNPROVEN: &str = "the chain does not verify to the anchor";

/// What a proof refused for a signature algorithm Rust does not verify states.
#[cfg(any(target_arch = "wasm32", test))]
const UNSUPPORTED_ALGORITHM: &str = "the chain does not verify to the anchor: a peer policy under Node takes Ed25519 and ECDSA P-256 with SHA-256 certificate signatures only";

/// Why a presented chain was not proven to the anchor.
#[derive(Debug)]
pub(crate) struct Unproven(pub(crate) webpki::Error);

#[cfg(any(target_arch = "wasm32", test))]
impl Unproven {
    /// What the refusal of the connection states.
    pub(crate) fn detail(&self) -> &'static str {
        match self.0 {
            webpki::Error::UnsupportedSignatureAlgorithmContext(_)
            | webpki::Error::UnsupportedSignatureAlgorithmForPublicKeyContext(_) => {
                UNSUPPORTED_ALGORITHM
            }
            _ => UNPROVEN,
        }
    }
}

/// Proves `presented` (DER, leaf first) to `anchor` at `now` for server
/// authentication. Everything after the leaf is only a candidate path element,
/// beside the anchor's intermediates; a presented copy of an anchor root is
/// dropped. Answers the path whose signatures verified: the leaf, the
/// intermediates used and the root reached.
///
/// # Errors
///
/// [`Unproven`] when no path verifies within the root's path length.
pub(crate) fn prove(
    presented: &[Vec<u8>],
    anchor: &LiveAnchor,
    now: UnixTime,
    algorithms: &[&dyn SignatureVerificationAlgorithm],
) -> Result<Vec<Vec<u8>>, Unproven> {
    prove_through(presented, anchor, now, algorithms, &|_| true)
}

/// [`prove`], over paths whose every intermediate (DER) `admits_intermediate`
/// accepts. A path holding a refused one is passed over for the next.
///
/// # Errors
///
/// [`Unproven`] when no such path verifies.
pub(crate) fn prove_through(
    presented: &[Vec<u8>],
    anchor: &LiveAnchor,
    now: UnixTime,
    algorithms: &[&dyn SignatureVerificationAlgorithm],
    admits_intermediate: &dyn Fn(&[u8]) -> bool,
) -> Result<Vec<Vec<u8>>, Unproven> {
    let (leaf, rest) = presented
        .split_first()
        .ok_or(Unproven(webpki::Error::UnknownIssuer))?;
    if !key_usage_admits(leaf, KeyUsage::digital_signature) {
        return Err(Unproven(webpki::Error::UnknownIssuer));
    }
    let leaf_der = CertificateDer::from(leaf.as_slice());
    let cert = webpki::EndEntityCert::try_from(&leaf_der).map_err(Unproven)?;
    let root_ders: Vec<CertificateDer<'_>> = anchor
        .roots
        .iter()
        .map(|root| CertificateDer::from(root.der.as_slice()))
        .collect();
    let mut roots = Vec::with_capacity(root_ders.len());
    for der in &root_ders {
        roots.push(webpki::anchor_from_trusted_cert(der).map_err(Unproven)?);
    }
    let pool: Vec<CertificateDer<'_>> = rest
        .iter()
        .filter(|der| anchor.roots.iter().all(|root| root.der != **der))
        .chain(&anchor.intermediates)
        .map(|der| CertificateDer::from(der.as_slice()))
        .collect();
    let reached = |path: &webpki::VerifiedPath<'_>| {
        roots
            .iter()
            .zip(&anchor.roots)
            .find(|(root, _)| *root == path.anchor())
            .map(|(_, held)| held)
    };
    // A root's own path length is not in the trust anchor webpki keeps, so it
    // is enforced on each candidate path.
    let within_root_path_len = |path: &webpki::VerifiedPath<'_>| -> Result<(), webpki::Error> {
        let limit = reached(path).map_or(Some(0), |root| root.path_len);
        admits_path_len(limit, path.intermediate_certificates().count())?;
        path.intermediate_certificates()
            .all(|cert| {
                let der = cert.der();
                key_usage_admits(der.as_ref(), KeyUsage::key_cert_sign)
                    && admits_intermediate(der.as_ref())
            })
            .then_some(())
            .ok_or(webpki::Error::UnknownIssuer)
    };
    let verified = cert
        .verify_for_usage(
            algorithms,
            &roots,
            &pool,
            now,
            webpki::KeyUsage::server_auth(),
            None,
            Some(&within_root_path_len),
        )
        .map_err(Unproven)?;
    let mut chain = vec![leaf.clone()];
    chain.extend(
        verified
            .intermediate_certificates()
            .map(|cert| cert.der().to_vec()),
    );
    chain.extend(reached(&verified).map(|root| root.der.clone()));
    Ok(chain)
}

/// Whether `certificate` (DER) may be used as `usage` asks: it carries no
/// `keyUsage`, or one that states that use. webpki reads no `keyUsage`.
fn key_usage_admits(certificate: &[u8], usage: fn(&KeyUsage) -> bool) -> bool {
    X509Certificate::from_der(certificate)
        .ok()
        .and_then(|(_, cert)| {
            cert.key_usage()
                .ok()
                .map(|found| found.is_none_or(|found| usage(found.value)))
        })
        .unwrap_or(false)
}

/// Whether a chain already proven to `anchor` is an operator's peer. With a
/// `server_id`, the leaf's one URI subjectAltName is it and every intermediate
/// of the path may vouch for it by the fleet's chain rule ([`path_rule`]): one
/// naming the bare trust domain, or the organization that holds the ID. Origin's
/// reserved names pass no intermediate, and the edge's only trust domain ones.
/// A name of the host admits nothing. With no `server_id`, the
/// leaf names `server_name` and a path to the anchor passes no intermediate
/// that names a SPIFFE ID, so a CA of a workload trust domain cannot vouch for
/// the host by name.
#[cfg(feature = "operator-credential")]
pub(crate) fn names_operator_peer(
    presented: &[Vec<u8>],
    anchor: &LiveAnchor,
    now: UnixTime,
    algorithms: &[&dyn SignatureVerificationAlgorithm],
    server_id: Option<&str>,
    server_name: Option<&ServerName<'_>>,
) -> bool {
    let Some(leaf) = presented.first() else {
        return false;
    };
    let proven = |admits: &dyn Fn(&[u8]) -> bool| {
        prove_through(presented, anchor, now, algorithms, admits).is_ok()
    };
    if let Some(id) = server_id {
        return id.starts_with("spiffe://")
            && crate::identity::admits(std::slice::from_ref(leaf), id).is_ok()
            && proven(&|der: &[u8]| path_rule(leaf, &[der], Route::SpiffeId).is_ok());
    }
    let leaf_der = CertificateDer::from(leaf.as_slice());
    let names_host = server_name.is_some_and(|name| {
        webpki::EndEntityCert::try_from(&leaf_der)
            .is_ok_and(|leaf| leaf.verify_is_valid_for_subject_name(name).is_ok())
    });
    names_host && proven(&|der: &[u8]| !crate::identity::may_name_spiffe_id(der))
}

/// The operator rule by host name, over the trust anchors of a root store:
/// `leaf` names `server_name`, a path leads to `roots`, and neither the leaf
/// nor an intermediate names a SPIFFE ID. The leaf is checked too because a
/// root store may hold the CA that issued a workload's certificate.
///
/// # Errors
///
/// `Some` when no path verifies to `roots`; `None` when one does and the peer
/// is not the host.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn names_rooted_host(
    leaf: &CertificateDer<'_>,
    intermediates: &[CertificateDer<'_>],
    roots: &[pki_types::TrustAnchor<'_>],
    now: UnixTime,
    algorithms: &[&dyn SignatureVerificationAlgorithm],
    server_name: &ServerName<'_>,
) -> Result<(), Option<webpki::Error>> {
    if !key_usage_admits(leaf, KeyUsage::digital_signature) {
        return Err(Some(webpki::Error::UnknownIssuer));
    }
    let cert = webpki::EndEntityCert::try_from(leaf).map_err(Some)?;
    let proven = |admits: fn(&[u8]) -> bool| {
        let signs_and_is_admitted = |path: &webpki::VerifiedPath<'_>| {
            path.intermediate_certificates()
                .all(|cert| {
                    let der = cert.der();
                    key_usage_admits(der.as_ref(), KeyUsage::key_cert_sign) && admits(der.as_ref())
                })
                .then_some(())
                .ok_or(webpki::Error::UnknownIssuer)
        };
        cert.verify_for_usage(
            algorithms,
            roots,
            intermediates,
            now,
            webpki::KeyUsage::server_auth(),
            None,
            Some(&signs_and_is_admitted),
        )
        .map(|_| ())
    };
    proven(|_| true).map_err(Some)?;
    if crate::identity::may_name_spiffe_id(leaf) {
        return Err(None);
    }
    proven(|der| !crate::identity::may_name_spiffe_id(der)).map_err(|_| None)?;
    cert.verify_is_valid_for_subject_name(server_name)
        .map_err(|_| None)
}

/// Whether a root limited to `limit` intermediates admits a path of `held`.
pub(crate) fn admits_path_len(limit: Option<u32>, held: usize) -> Result<(), webpki::Error> {
    match limit {
        Some(limit) if usize::try_from(limit).is_ok_and(|limit| held > limit) => {
            Err(webpki::Error::PathLenConstraintViolated)
        }
        _ => Ok(()),
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use pure::pure_algs;

/// Signature verification without a TLS backend, for `wasm32`.
#[cfg(any(target_arch = "wasm32", test))]
mod pure {
    use pki_types::{
        AlgorithmIdentifier, InvalidSignature, SignatureVerificationAlgorithm, alg_id,
    };

    /// The signature algorithms a proof under Node accepts: Ed25519 and ECDSA
    /// on P-256 with SHA-256. Nothing else verifies.
    pub(crate) fn pure_algs() -> &'static [&'static dyn SignatureVerificationAlgorithm] {
        &[&Ed25519, &EcdsaP256Sha256]
    }

    #[derive(Debug)]
    struct Ed25519;

    impl SignatureVerificationAlgorithm for Ed25519 {
        fn verify_signature(
            &self,
            public_key: &[u8],
            message: &[u8],
            signature: &[u8],
        ) -> Result<(), InvalidSignature> {
            let public_key: &[u8; 32] = public_key.try_into().map_err(|_| InvalidSignature)?;
            let public_key = ed25519_dalek::VerifyingKey::from_bytes(public_key)
                .map_err(|_| InvalidSignature)?;
            let signature =
                ed25519_dalek::Signature::from_slice(signature).map_err(|_| InvalidSignature)?;
            public_key
                .verify_strict(message, &signature)
                .map_err(|_| InvalidSignature)
        }

        fn public_key_alg_id(&self) -> AlgorithmIdentifier {
            alg_id::ED25519
        }

        fn signature_alg_id(&self) -> AlgorithmIdentifier {
            alg_id::ED25519
        }
    }

    #[derive(Debug)]
    struct EcdsaP256Sha256;

    impl SignatureVerificationAlgorithm for EcdsaP256Sha256 {
        fn verify_signature(
            &self,
            public_key: &[u8],
            message: &[u8],
            signature: &[u8],
        ) -> Result<(), InvalidSignature> {
            use p256::ecdsa::signature::Verifier as _;

            let public_key = p256::ecdsa::VerifyingKey::from_sec1_bytes(public_key)
                .map_err(|_| InvalidSignature)?;
            let signature =
                p256::ecdsa::Signature::from_der(signature).map_err(|_| InvalidSignature)?;
            public_key
                .verify(message, &signature)
                .map_err(|_| InvalidSignature)
        }

        fn public_key_alg_id(&self) -> AlgorithmIdentifier {
            alg_id::ECDSA_P256
        }

        fn signature_alg_id(&self) -> AlgorithmIdentifier {
            alg_id::ECDSA_SHA256
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod fixtures {
    use std::collections::BTreeSet;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::{Arc, Mutex};

    use rcgen::{
        BasicConstraints, CertificateParams, DnType, IsCa, KeyIdMethod, KeyPair, KeyUsagePurpose,
        SanType, SignatureAlgorithm,
    };
    use x509_parser::prelude::{FromDer as _, GeneralName, X509Certificate};

    use crate::identity::Refusal;
    use crate::policy::PeerPolicy;

    /// The address every leaf names.
    pub(crate) const PEER: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7));
    /// A workload within the scope of the issuing intermediate.
    pub(crate) const INSIDE: &str = "spiffe://td/o/A/w";
    /// A workload outside it, within the scope the decoy claims.
    pub(crate) const OUTSIDE: &str = "spiffe://td/o/B/w";

    const ISSUER_NAME: &str = "X";
    const ISSUER_KEY_ID: &[u8] = b"K";

    pub(crate) struct Issued {
        pub(crate) cert: rcgen::Certificate,
        key: KeyPair,
    }

    impl Issued {
        pub(crate) fn der(&self) -> Vec<u8> {
            self.cert.der().to_vec()
        }
    }

    pub(super) fn authority_params(
        name: &str,
        uri: Option<&str>,
        limit: Option<u8>,
    ) -> CertificateParams {
        let mut params = CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = IsCa::Ca(limit.map_or(
            BasicConstraints::Unconstrained,
            BasicConstraints::Constrained,
        ));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        params.distinguished_name.push(DnType::CommonName, name);
        params.subject_alt_names = uri
            .map(|uri| SanType::URI(uri.try_into().expect("ia5")))
            .into_iter()
            .collect();
        params
    }

    pub(super) fn issue(
        algorithm: &'static SignatureAlgorithm,
        params: CertificateParams,
        issuer: Option<&Issued>,
    ) -> Issued {
        let key = KeyPair::generate_for(algorithm).expect("key");
        let cert = match issuer {
            Some(issuer) => params.signed_by(&key, &issuer.cert, &issuer.key),
            None => params.self_signed(&key),
        }
        .expect("certificate");
        Issued { cert, key }
    }

    /// A root, the intermediate under it, and a decoy that carries the
    /// intermediate's subject name and key identifier under a key of its own.
    pub(crate) struct Tree {
        algorithm: &'static SignatureAlgorithm,
        pub(crate) root: Issued,
        pub(crate) intermediate: Issued,
        pub(crate) decoy: Issued,
    }

    impl Tree {
        pub(crate) fn new(algorithm: &'static SignatureAlgorithm) -> Self {
            Self::with(algorithm, None, false)
        }

        /// A tree whose root allows `root_limit` intermediates and whose
        /// intermediate is expired when `expired`.
        pub(crate) fn with(
            algorithm: &'static SignatureAlgorithm,
            root_limit: Option<u8>,
            expired: bool,
        ) -> Self {
            let root = issue(algorithm, authority_params("R", None, root_limit), None);
            let named = |uri: &str| {
                let mut params = authority_params(ISSUER_NAME, Some(uri), None);
                params.key_identifier_method = KeyIdMethod::PreSpecified(ISSUER_KEY_ID.to_vec());
                params.use_authority_key_identifier_extension = true;
                params
            };
            let mut params = named("spiffe://td/o/A");
            if expired {
                params.not_after = rcgen::date_time_ymd(2001, 1, 1);
            }
            let intermediate = issue(algorithm, params, Some(&root));
            let mut params = named("spiffe://td/o/B");
            params.not_after = rcgen::date_time_ymd(2001, 1, 1);
            let decoy = issue(algorithm, params, None);
            Self {
                algorithm,
                root,
                intermediate,
                decoy,
            }
        }

        /// A leaf of the intermediate naming [`PEER`] and `id`.
        pub(crate) fn leaf(&self, id: &str) -> Vec<u8> {
            let mut params = CertificateParams::new(Vec::new()).expect("params");
            params.subject_alt_names = vec![
                SanType::IpAddress(PEER),
                SanType::URI(id.try_into().expect("ia5")),
            ];
            params.use_authority_key_identifier_extension = true;
            issue(self.algorithm, params, Some(&self.intermediate)).der()
        }

        /// Chains whose names, validity and key identifiers match this tree and
        /// one of whose signatures does not verify: a tampered leaf, a leaf
        /// signed by another key, and an intermediate signed by another key.
        pub(crate) fn forgeries(&self) -> [Vec<Vec<u8>>; 3] {
            let other = Self::new(self.algorithm);
            let mut tampered = self.leaf(INSIDE);
            *tampered.last_mut().expect("a signature") ^= 1;
            [
                vec![tampered, self.intermediate.der()],
                vec![other.leaf(INSIDE), self.intermediate.der()],
                vec![other.leaf(INSIDE), other.intermediate.der()],
            ]
        }
    }

    fn uris(der: &[u8]) -> Vec<String> {
        let (_, cert) = X509Certificate::from_der(der).expect("certificate");
        let names = cert.subject_alternative_name().expect("one extension");
        names
            .into_iter()
            .flat_map(|names| &names.value.general_names)
            .filter_map(|name| match name {
                GeneralName::URI(uri) => Some((*uri).to_owned()),
                _ => None,
            })
            .collect()
    }

    /// A rule of scope: every certificate above the leaf that names a SPIFFE ID
    /// must cover the leaf's. It records each chain it is asked about.
    #[derive(Default)]
    pub(crate) struct Scoped {
        chains: Mutex<Vec<Vec<Vec<u8>>>>,
    }

    impl Scoped {
        pub(crate) fn shared() -> Arc<Self> {
            Arc::default()
        }

        pub(crate) fn chains(&self) -> Vec<Vec<Vec<u8>>> {
            self.chains.lock().expect("chains").clone()
        }
    }

    impl PeerPolicy for Scoped {
        fn accepted(&self, _own: Option<&str>) -> Result<BTreeSet<String>, Refusal> {
            Ok([INSIDE, OUTSIDE].map(str::to_owned).into())
        }

        fn admit_chain(&self, chain: &[Vec<u8>]) -> Result<(), Refusal> {
            self.chains.lock().expect("chains").push(chain.to_vec());
            let leaf = uris(&chain[0]);
            let covered = chain[1..]
                .iter()
                .flat_map(|der| uris(der))
                .all(|scope| leaf.iter().all(|id| id.starts_with(&format!("{scope}/"))));
            if covered {
                Ok(())
            } else {
                Err(Refusal::PeerIdentityRefused)
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use rcgen::{PKCS_ECDSA_P256_SHA256, PKCS_ECDSA_P384_SHA384, PKCS_ED25519};

    use super::fixtures::{INSIDE, Issued, OUTSIDE, Scoped, Tree};
    use super::*;
    use crate::anchor::{self, ServerAnchor};
    use crate::identity::Refusal;
    use crate::policy::Policed;

    fn proof(presented: &[Vec<u8>], root: &Issued) -> Result<Vec<Vec<u8>>, Unproven> {
        let now = anchor::now_unix();
        let live = ServerAnchor::from_pem(root.cert.pem().as_bytes())
            .expect("anchor")
            .live_chain(now)
            .expect("a live root");
        let at = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(now).expect("now")));
        prove(presented, &live, at, pure_algs())
    }

    fn scoped() -> (Arc<Scoped>, Policed) {
        let scoped = Scoped::shared();
        (Arc::clone(&scoped), Policed::new(scoped, None))
    }

    #[test]
    fn a_decoy_named_like_the_issuer_is_not_in_the_proven_chain() {
        let tree = Tree::new(&PKCS_ED25519);
        let leaf = tree.leaf(OUTSIDE);
        let presented = [leaf.clone(), tree.decoy.der(), tree.intermediate.der()];
        let chain = proof(&presented, &tree.root).expect("proven");
        assert_eq!(chain, [leaf, tree.intermediate.der(), tree.root.der()]);
        let (scoped, policed) = scoped();
        assert_eq!(policed.admit(&chain), Err(Refusal::PeerIdentityRefused));
        assert_eq!(scoped.chains(), [chain]);
    }

    #[test]
    fn a_chain_holding_only_the_decoy_never_reaches_the_policy() {
        let tree = Tree::new(&PKCS_ED25519);
        let presented = [tree.leaf(OUTSIDE), tree.decoy.der()];
        let (scoped, policed) = scoped();
        let asked = proof(&presented, &tree.root).map(|chain| policed.admit(&chain));
        assert_eq!(asked.expect_err("unproven").detail(), UNPROVEN);
        assert_eq!(scoped.chains(), [] as [Vec<Vec<u8>>; 0]);
    }

    #[test]
    fn an_honest_chain_is_proven_with_a_presented_copy_of_the_root() {
        for algorithm in [&PKCS_ED25519, &PKCS_ECDSA_P256_SHA256] {
            let tree = Tree::new(algorithm);
            let leaf = tree.leaf(INSIDE);
            let presented = [leaf.clone(), tree.intermediate.der(), tree.root.der()];
            let chain = proof(&presented, &tree.root).expect("proven");
            assert_eq!(chain, [leaf, tree.intermediate.der(), tree.root.der()]);
            let (_, policed) = scoped();
            assert_eq!(policed.admit(&chain), Ok(()));
        }
    }

    #[test]
    fn a_signature_that_does_not_verify_ends_the_proof_under_either_algorithm() {
        for algorithm in [&PKCS_ED25519, &PKCS_ECDSA_P256_SHA256] {
            let tree = Tree::new(algorithm);
            for presented in tree.forgeries() {
                let refused = proof(&presented, &tree.root).expect_err("forged");
                assert!(
                    matches!(refused.0, webpki::Error::InvalidSignatureForPublicKey),
                    "{refused:?}"
                );
                assert_eq!(refused.detail(), UNPROVEN);
            }
        }
    }

    #[test]
    fn an_algorithm_rust_does_not_verify_is_refused_by_name() {
        let tree = Tree::new(&PKCS_ECDSA_P384_SHA384);
        let presented = [tree.leaf(INSIDE), tree.intermediate.der()];
        let refused = proof(&presented, &tree.root).expect_err("P-384");
        assert_eq!(refused.detail(), UNSUPPORTED_ALGORITHM);
    }

    #[test]
    fn an_expired_intermediate_and_a_roots_path_length_end_the_proof() {
        for tree in [
            Tree::with(&PKCS_ED25519, None, true),
            Tree::with(&PKCS_ED25519, Some(0), false),
        ] {
            let presented = [tree.leaf(INSIDE), tree.intermediate.der()];
            let refused = proof(&presented, &tree.root).expect_err("refused");
            assert_eq!(refused.detail(), UNPROVEN);
        }
    }

    #[test]
    fn a_key_usage_that_omits_the_use_is_refused() {
        use rcgen::KeyUsagePurpose as Purpose;
        let certificate = |usages: &[Purpose]| {
            let key = rcgen::KeyPair::generate().expect("key");
            let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
            params.key_usages = usages.to_vec();
            // rcgen writes no extension at all for `key_usages` alone.
            params.is_ca = rcgen::IsCa::ExplicitNoCa;
            params
                .self_signed(&key)
                .expect("certificate")
                .der()
                .to_vec()
        };
        let signs: fn(&KeyUsage) -> bool = KeyUsage::digital_signature;
        let issues: fn(&KeyUsage) -> bool = KeyUsage::key_cert_sign;
        for (usages, may_sign, may_issue) in [
            (&[][..], true, true),
            (&[Purpose::DigitalSignature], true, false),
            (&[Purpose::KeyCertSign], false, true),
            (&[Purpose::KeyEncipherment], false, false),
        ] {
            let der = certificate(usages);
            assert_eq!(key_usage_admits(&der, signs), may_sign, "{usages:?}");
            assert_eq!(key_usage_admits(&der, issues), may_issue, "{usages:?}");
        }
        assert!(!key_usage_admits(b"no certificate", signs));
    }

    /// The operator rule for a named server, over certificates issued here.
    #[cfg(feature = "operator-credential")]
    mod named_server {
        use quorumauth_spiffe_client::pattern::{
            EDGE_SPIFFE_PATH, ORIGIN_APPLICATION_HOST, ORIGIN_SPIFFE_PATH,
        };
        use rcgen::{CertificateParams, PKCS_ED25519, SanType};

        use super::super::fixtures::{Issued, authority_params, issue};
        use super::*;

        const DOMAIN: &str = "spiffe://td";
        const ORG: &str = "spiffe://td/o/acme";
        const SERVER: &str = "spiffe://td/o/acme/svc/api";

        fn authority(name: &str, uri: Option<&str>, issuer: Option<&Issued>) -> Issued {
            issue(&PKCS_ED25519, authority_params(name, uri, None), issuer)
        }

        fn leaf(issuer: &Issued, id: &str) -> Vec<u8> {
            let mut params = CertificateParams::new(Vec::new()).expect("params");
            params.subject_alt_names = vec![SanType::URI(id.try_into().expect("ia5"))];
            issue(&PKCS_ED25519, params, Some(issuer)).der()
        }

        fn admits(presented: &[Vec<u8>], anchors: &[&Issued], id: &str) -> bool {
            let now = anchor::now_unix();
            let pem: String = anchors.iter().map(|each| each.cert.pem()).collect();
            let live = ServerAnchor::from_pem(pem.as_bytes())
                .expect("anchor")
                .live_chain(now)
                .expect("a live root");
            let at =
                UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(now).expect("now")));
            names_operator_peer(presented, &live, at, pure_algs(), Some(id), None)
        }

        /// Whether `id` is admitted below an intermediate naming `scope`, both
        /// when the peer presents it and when the anchor holds it.
        fn below(scope: Option<&str>, id: &str) -> bool {
            let root = authority("root", None, None);
            let issuing = authority("issuing", scope, Some(&root));
            let presented = admits(&[leaf(&issuing, id), issuing.der()], &[&root], id);
            let held = admits(&[leaf(&issuing, id)], &[&root, &issuing], id);
            assert_eq!(presented, held, "{scope:?} {id}");
            presented
        }

        fn direct(id: &str) -> bool {
            let root = authority("root", None, None);
            admits(&[leaf(&root, id)], &[&root], id)
        }

        #[test]
        fn an_intermediate_of_the_trust_domain_or_the_servers_organization_is_accepted() {
            assert!(direct(SERVER));
            assert!(below(Some(ORG), SERVER));
            assert!(below(Some(DOMAIN), SERVER));
        }

        #[test]
        fn an_intermediate_that_does_not_hold_the_server_id_is_refused() {
            for scope in [
                Some("spiffe://td/o/other"),
                Some("spiffe://td/o/acm"),
                Some("spiffe://elsewhere"),
                Some("spiffe://td/svc/ca"),
                None,
            ] {
                assert!(!below(scope, SERVER), "{scope:?}");
            }
        }

        #[test]
        fn an_origin_name_is_accepted_from_a_root_alone() {
            for id in [
                format!("{DOMAIN}{ORIGIN_SPIFFE_PATH}"),
                format!("{DOMAIN}/svc/{ORIGIN_APPLICATION_HOST}"),
                format!("{ORG}{ORIGIN_SPIFFE_PATH}"),
            ] {
                assert!(direct(&id), "{id}");
                assert!(!below(Some(DOMAIN), &id), "{id}");
                assert!(!below(Some(ORG), &id), "{id}");
            }
        }

        #[test]
        fn the_edge_name_passes_a_trust_domain_intermediate_alone() {
            for id in [
                format!("{DOMAIN}{EDGE_SPIFFE_PATH}"),
                format!("{ORG}{EDGE_SPIFFE_PATH}"),
            ] {
                assert!(below(Some(DOMAIN), &id), "{id}");
                assert!(!below(Some(ORG), &id), "{id}");
            }
        }

        #[test]
        fn another_id_or_a_stranger_ca_is_refused() {
            let root = authority("root", None, None);
            let issuing = authority("issuing", Some(ORG), Some(&root));
            let other = leaf(&issuing, &format!("{SERVER}-other"));
            assert!(!admits(&[other, issuing.der()], &[&root], SERVER));
            let stranger = authority("stranger", None, None);
            let theirs = authority("theirs", Some(ORG), Some(&stranger));
            let presented = [leaf(&theirs, SERVER), theirs.der(), stranger.der()];
            assert!(!admits(&presented, &[&root], SERVER));
        }
    }
}

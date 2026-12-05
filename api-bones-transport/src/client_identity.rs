// SPDX-License-Identifier: MIT
//! A certificate of the caller's own: [`ClientIdentity`], and the
//! [`ClientPresentation`] that names the one trust it is presented under.
//!
//! The identity is presented only to a server a closed CA set
//! ([`ServerAnchor`]) vouches for, never over a default root store. It
//! replaces the ambient workload identity and nothing is fallen back to: a
//! host that cannot present it refuses the call.

use std::collections::BTreeSet;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::OnceLock;

use connectrpc::ConnectError;
#[cfg(not(target_arch = "wasm32"))]
use connectrpc::rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
};
use sha2::{Digest, Sha256};
use x509_parser::pem::Pem;
use x509_parser::prelude::{FromDer, X509Certificate};
use zeroize::Zeroizing;

#[cfg(not(target_arch = "wasm32"))]
use crate::HttpTransport;
use crate::anchor::{self, AnchorError, ServerAnchor};
use crate::identity::{self, Refusal};

/// The most certificates a client chain holds.
pub const MAX_CLIENT_CHAIN_CERTIFICATES: usize = 16;
/// The most bytes of a client chain PEM, and of a client key PEM.
pub const MAX_CLIENT_PEM: usize = 64 << 10;
const MAX_SPIFFE_ID: usize = 2048;

/// Why a chain, a key or an expected peer is not a usable client identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientIdentityError {
    /// No certificate in the chain.
    EmptyChain,
    /// A PEM over [`MAX_CLIENT_PEM`] bytes, or a chain of more than
    /// [`MAX_CLIENT_CHAIN_CERTIFICATES`] certificates.
    TooLarge,
    /// A block of the chain that is not a parsable X.509 certificate.
    MalformedChain,
    /// A leaf that is a CA, or whose extended key usage omits client
    /// authentication.
    NotAClientLeaf,
    /// Not exactly one unencrypted private key block that can be loaded.
    MalformedKey,
    /// A key that does not state its public half, so it cannot be matched.
    UnverifiableKey,
    /// The key is not the leaf's.
    KeyMismatch,
    /// An expected peer that is not a SPIFFE ID.
    MalformedPeer,
}

impl ClientIdentityError {
    const fn reason(self) -> &'static str {
        match self {
            Self::EmptyChain => "the client chain holds no certificate",
            Self::TooLarge => "the client identity is over the size or certificate count cap",
            Self::MalformedChain => {
                "the client chain holds a block that is not an X.509 certificate"
            }
            Self::NotAClientLeaf => {
                "the first certificate of the client chain must be a leaf that may authenticate a client"
            }
            Self::MalformedKey => "the client key must be one unencrypted private key",
            Self::UnverifiableKey => {
                "the client key does not state its public half: supply one that does"
            }
            Self::KeyMismatch => "the client key is not the key of the chain's leaf",
            Self::MalformedPeer => "the expected peer is not a SPIFFE ID",
        }
    }

    /// The error a call surfaces: `invalid_argument`, naming no PEM byte.
    #[must_use]
    pub fn into_error(self) -> ConnectError {
        ConnectError::invalid_argument(self.reason())
    }
}

impl std::fmt::Display for ClientIdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for ClientIdentityError {}

#[derive(Debug, Clone, Copy)]
enum KeyFormat {
    Pkcs8,
    Sec1,
    Pkcs1,
}

impl KeyFormat {
    fn of(label: &str) -> Option<Self> {
        match label {
            "PRIVATE KEY" => Some(Self::Pkcs8),
            "EC PRIVATE KEY" => Some(Self::Sec1),
            "RSA PRIVATE KEY" => Some(Self::Pkcs1),
            _ => None,
        }
    }

    #[cfg(target_arch = "wasm32")]
    const fn label(self) -> &'static str {
        match self {
            Self::Pkcs8 => "PRIVATE KEY",
            Self::Sec1 => "EC PRIVATE KEY",
            Self::Pkcs1 => "RSA PRIVATE KEY",
        }
    }
}

/// A client certificate chain and the private key of its leaf, and optionally
/// the SPIFFE IDs one of which the server must present. The key is wiped when the last
/// clone is dropped and never shows in `Debug` output. Rotation is a new
/// identity and a new transport.
#[derive(Clone)]
pub struct ClientIdentity {
    chain: Arc<Vec<Vec<u8>>>,
    format: KeyFormat,
    key: Arc<Zeroizing<Vec<u8>>>,
    peers: Arc<BTreeSet<String>>,
    fingerprint: Arc<str>,
}

impl std::fmt::Debug for ClientIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientIdentity")
            .field("fingerprint", &self.fingerprint)
            .field("peers", &self.peers)
            .field("key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl ClientIdentity {
    /// The identity of `chain` (PEM certificates, leaf first) and `key` (one
    /// PEM private key: PKCS#8, SEC1 or PKCS#1), checked to belong together.
    ///
    /// # Errors
    /// The [`ClientIdentityError`] naming what is unusable.
    pub fn from_pem(chain: &[u8], key: &[u8]) -> Result<Self, ClientIdentityError> {
        if chain.len() > MAX_CLIENT_PEM || key.len() > MAX_CLIENT_PEM {
            return Err(ClientIdentityError::TooLarge);
        }
        let mut certificates = Vec::new();
        for block in Pem::iter_from_buffer(chain) {
            let block = block.map_err(|_| ClientIdentityError::MalformedChain)?;
            if block.label != "CERTIFICATE" || X509Certificate::from_der(&block.contents).is_err() {
                return Err(ClientIdentityError::MalformedChain);
            }
            certificates.push(block.contents);
        }
        if certificates.len() > MAX_CLIENT_CHAIN_CERTIFICATES {
            return Err(ClientIdentityError::TooLarge);
        }
        let first = certificates
            .first()
            .ok_or(ClientIdentityError::EmptyChain)?
            .clone();
        let (_, leaf) =
            X509Certificate::from_der(&first).map_err(|_| ClientIdentityError::MalformedChain)?;
        check_leaf(&leaf)?;

        let mut blocks = Vec::new();
        for block in Pem::iter_from_buffer(key) {
            let block = block.map_err(|_| ClientIdentityError::MalformedKey)?;
            blocks.push((block.label, Zeroizing::new(block.contents)));
        }
        let Ok([(label, der)]) = <[_; 1]>::try_from(blocks) else {
            return Err(ClientIdentityError::MalformedKey);
        };
        let format = KeyFormat::of(&label).ok_or(ClientIdentityError::MalformedKey)?;
        matches_leaf(
            format,
            &der,
            leaf.public_key().subject_public_key.data.as_ref(),
        )?;

        let mut digest = Sha256::new();
        for certificate in &certificates {
            digest.update(
                u64::try_from(certificate.len())
                    .unwrap_or(u64::MAX)
                    .to_be_bytes(),
            );
            digest.update(certificate);
        }
        let identity = Self {
            fingerprint: identity::owner_id(digest.finalize().as_slice()).into(),
            chain: Arc::new(certificates),
            format,
            key: Arc::new(der),
            peers: Arc::default(),
        };
        #[cfg(not(target_arch = "wasm32"))]
        connectrpc::rustls::crypto::aws_lc_rs::default_provider()
            .key_provider
            .load_private_key(identity.private_key())
            .map_err(|_| ClientIdentityError::MalformedKey)?;
        Ok(identity)
    }

    /// The same identity for a server that must present exactly `spiffe_id`
    /// as the one URI subjectAltName of its leaf, in place of a name of the
    /// URL host: [`ClientIdentity::expecting_peers`] of that one ID.
    ///
    /// # Errors
    /// [`ClientIdentityError::MalformedPeer`].
    pub fn expecting_peer(self, spiffe_id: &str) -> Result<Self, ClientIdentityError> {
        self.expecting_peers(&[spiffe_id])
    }

    /// The same identity for a server whose leaf must present, as its one URI
    /// subjectAltName, any one of `spiffe_ids`, in place of a name of the URL
    /// host. The set replaces whatever was expected before; an empty one
    /// expects no SPIFFE ID, and the leaf must then name the URL host.
    ///
    /// # Errors
    /// [`ClientIdentityError::MalformedPeer`] when any entry is not a SPIFFE
    /// ID.
    pub fn expecting_peers(mut self, spiffe_ids: &[&str]) -> Result<Self, ClientIdentityError> {
        if !spiffe_ids.iter().all(|id| is_spiffe_id(id)) {
            return Err(ClientIdentityError::MalformedPeer);
        }
        self.peers = Arc::new(spiffe_ids.iter().map(|&id| id.to_owned()).collect());
        Ok(self)
    }

    /// The SPIFFE IDs one of which the server must present; empty when none
    /// was named.
    pub(crate) fn peers(&self) -> &Arc<BTreeSet<String>> {
        &self.peers
    }

    /// The SPIFFE ID the leaf presents, when it presents exactly one.
    pub(crate) fn spiffe_id(&self) -> Option<String> {
        identity::spiffe_id_of(self.chain.first()?)
    }

    /// What tells one presented identity and peer expectation from another.
    pub(crate) fn fingerprint(&self) -> String {
        let mut digest = Sha256::new();
        for peer in self.peers.iter() {
            digest.update(u64::try_from(peer.len()).unwrap_or(u64::MAX).to_be_bytes());
            digest.update(peer);
        }
        format!(
            "{} {}",
            self.fingerprint,
            identity::owner_id(digest.finalize().as_slice())
        )
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn chain_pem(&self) -> String {
        self.chain
            .iter()
            .map(|der| identity::pem("CERTIFICATE", der))
            .collect()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn key_pem(&self) -> Zeroizing<String> {
        Zeroizing::new(identity::pem(self.format.label(), &self.key))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn certificates(&self) -> Vec<CertificateDer<'static>> {
        self.chain
            .iter()
            .map(|der| CertificateDer::from(der.clone()))
            .collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn private_key(&self) -> PrivateKeyDer<'static> {
        let der = self.key.to_vec();
        match self.format {
            KeyFormat::Pkcs8 => PrivatePkcs8KeyDer::from(der).into(),
            KeyFormat::Sec1 => PrivateSec1KeyDer::from(der).into(),
            KeyFormat::Pkcs1 => PrivatePkcs1KeyDer::from(der).into(),
        }
    }
}

fn is_spiffe_id(id: &str) -> bool {
    id.len() <= MAX_SPIFFE_ID
        && id
            .strip_prefix("spiffe://")
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
        && id
            .chars()
            .all(|c| c.is_ascii_graphic() && c != '?' && c != '#')
}

fn check_leaf(leaf: &X509Certificate<'_>) -> Result<(), ClientIdentityError> {
    let is_ca = leaf
        .basic_constraints()
        .map_err(|_| ClientIdentityError::MalformedChain)?
        .is_some_and(|found| found.value.ca);
    let authenticates = leaf
        .extended_key_usage()
        .map_err(|_| ClientIdentityError::MalformedChain)?
        .is_none_or(|found| found.value.client_auth);
    if is_ca || !authenticates {
        return Err(ClientIdentityError::NotAClientLeaf);
    }
    Ok(())
}

const RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const RSA_PSS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0a];
const EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const ED25519: &[u8] = &[0x2b, 0x65, 0x70];

const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const OCTET_STRING: u8 = 0x04;
const OBJECT_IDENTIFIER: u8 = 0x06;
const SEQUENCE: u8 = 0x30;

/// The public half a private key states.
enum Public<'a> {
    /// The modulus and public exponent of an RSA key.
    Rsa(&'a [u8], &'a [u8]),
    /// The bytes of an EC point or an Ed25519 key.
    Bits(&'a [u8]),
}

/// The one rule both lanes apply: what the key states as its public half is
/// what the leaf certifies.
fn matches_leaf(
    format: KeyFormat,
    key: &[u8],
    certified: &[u8],
) -> Result<(), ClientIdentityError> {
    let stated = match format {
        KeyFormat::Pkcs8 => pkcs8_public(key),
        KeyFormat::Sec1 => ec_public(key).map(Public::Bits),
        KeyFormat::Pkcs1 => rsa_private(key),
    };
    let same = match stated.ok_or(ClientIdentityError::UnverifiableKey)? {
        Public::Rsa(modulus, exponent) => expect(certified, SEQUENCE)
            .and_then(|(body, _)| two_integers(body))
            .is_some_and(|found| found == (modulus, exponent)),
        Public::Bits(bits) => bits == certified,
    };
    if same {
        Ok(())
    } else {
        Err(ClientIdentityError::KeyMismatch)
    }
}

/// The tag and content of the first DER element of `input`, and what follows.
fn element(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let length = if first < 0x80 {
        usize::from(first)
    } else {
        let octets = usize::from(first & 0x7f);
        if octets == 0 || octets > 3 || rest.len() < octets {
            return None;
        }
        let (length, after) = rest.split_at(octets);
        rest = after;
        length
            .iter()
            .fold(0, |sum, &byte| (sum << 8) | usize::from(byte))
    };
    if rest.len() < length {
        return None;
    }
    let (content, after) = rest.split_at(length);
    Some((tag, content, after))
}

fn expect(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (found, content, after) = element(input)?;
    (found == tag).then_some((content, after))
}

/// The content of the first element tagged `tag` among those of `input`.
fn find(mut input: &[u8], tag: u8) -> Option<&[u8]> {
    while let Some((found, content, after)) = element(input) {
        if found == tag {
            return Some(content);
        }
        input = after;
    }
    None
}

/// The bytes of a bit string content with no unused bits.
fn whole_bits(content: &[u8]) -> Option<&[u8]> {
    content
        .split_first()
        .filter(|(unused, _)| **unused == 0)
        .map(|(_, bits)| bits)
}

fn two_integers(input: &[u8]) -> Option<(&[u8], &[u8])> {
    let (first, rest) = expect(input, INTEGER)?;
    let (second, _) = expect(rest, INTEGER)?;
    Some((first, second))
}

fn rsa_private(key: &[u8]) -> Option<Public<'_>> {
    let (body, _) = expect(key, SEQUENCE)?;
    let (_version, rest) = expect(body, INTEGER)?;
    two_integers(rest).map(|(modulus, exponent)| Public::Rsa(modulus, exponent))
}

fn ec_public(key: &[u8]) -> Option<&[u8]> {
    let (body, _) = expect(key, SEQUENCE)?;
    let (_version, rest) = expect(body, INTEGER)?;
    let (_scalar, rest) = expect(rest, OCTET_STRING)?;
    let (bits, _) = expect(find(rest, 0xa1)?, BIT_STRING)?;
    whole_bits(bits)
}

fn pkcs8_public(key: &[u8]) -> Option<Public<'_>> {
    let (body, _) = expect(key, SEQUENCE)?;
    let (_version, rest) = expect(body, INTEGER)?;
    let (algorithm, rest) = expect(rest, SEQUENCE)?;
    let (kind, _) = expect(algorithm, OBJECT_IDENTIFIER)?;
    let (private, rest) = expect(rest, OCTET_STRING)?;
    match kind {
        RSA_ENCRYPTION | RSA_PSS => rsa_private(private),
        EC_PUBLIC_KEY => ec_public(private).map(Public::Bits),
        ED25519 => find(rest, 0x81).and_then(whole_bits).map(Public::Bits),
        _ => None,
    }
}

/// A [`ClientIdentity`] and the anchor of the server it is presented to. In
/// the extensions of a request, natively or under Node, the request is sent as
/// [`HttpTransport::presenting`](crate::HttpTransport::presenting) would send
/// it. A transport with an anchor of its own sends it only when its anchor and
/// identity are the presentation's, and otherwise refuses it with
/// `failed_precondition` before any connection. Natively the clones of one
/// presentation share its connections.
#[derive(Clone, Debug)]
pub struct ClientPresentation {
    anchor: Arc<ServerAnchor>,
    identity: ClientIdentity,
    /// The transport of the native requests carrying this presentation, made
    /// by the first of them.
    #[cfg(not(target_arch = "wasm32"))]
    transport: Arc<OnceLock<HttpTransport>>,
}

impl ClientPresentation {
    /// `identity`, presented only to a server `anchor` vouches for.
    #[must_use]
    pub fn new(anchor: &ServerAnchor, identity: &ClientIdentity) -> Self {
        Self {
            anchor: Arc::new(anchor.clone()),
            identity: identity.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            transport: Arc::default(),
        }
    }

    /// The presenting transport every clone of this presentation sends over.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn transport(&self) -> &HttpTransport {
        self.transport
            .get_or_init(|| HttpTransport::presenting(&self.anchor, &self.identity))
    }

    /// The presentation a host language describes in PEM text: `trust` is the
    /// closed CA set of the server, `peers` the SPIFFE IDs one of which it must
    /// present; with none it must name the URL host.
    ///
    /// # Errors
    /// `UNUSABLE_ANCHOR` for a trust that is not a usable anchor, otherwise
    /// the `invalid_argument` of the [`ClientIdentityError`].
    pub fn from_pem(
        trust: &[u8],
        chain: &[u8],
        key: Vec<u8>,
        peers: &[&str],
    ) -> Result<Self, ConnectError> {
        let key = Zeroizing::new(key);
        let anchor = ServerAnchor::from_pem(trust).map_err(AnchorError::into_error)?;
        let identity = ClientIdentity::from_pem(chain, &key)
            .and_then(|identity| identity.expecting_peers(peers))
            .map_err(ClientIdentityError::into_error)?;
        Ok(Self::new(&anchor, &identity))
    }

    /// Refuses a server address, or a host, a client identity cannot be
    /// presented to or from.
    ///
    /// # Errors
    /// `invalid_argument` in a browser; `INSECURE_ANCHORED_PEER` for an
    /// address that is not `https` or carries userinfo.
    pub fn admit(&self, base: &http::Uri) -> Result<(), ConnectError> {
        #[cfg(target_arch = "wasm32")]
        if !crate::node::is_node() {
            return Err(browser_refusal());
        }
        let authority = base.authority().map_or("", |authority| authority.as_str());
        anchor::check_anchored_url(base.scheme_str().unwrap_or(""), authority).map_err(
            |refusal: Refusal| {
                refusal.into_error("an anchored peer is reached over https without userinfo")
            },
        )
    }

    /// Refuses a transport that keeps to `anchor` and `identity` when this
    /// presentation names other ones.
    pub(crate) fn agrees_with(
        &self,
        anchor: &ServerAnchor,
        identity: Option<&ClientIdentity>,
    ) -> Result<(), ConnectError> {
        let same_identity =
            identity.is_some_and(|own| own.fingerprint() == self.identity.fingerprint());
        if *self.anchor == *anchor && same_identity {
            return Ok(());
        }
        Err(ConnectError::failed_precondition(
            "the transport keeps to its own anchor and client identity: the request presents others",
        ))
    }

    /// The trust of the server the identity is presented to.
    #[must_use]
    pub fn anchor(&self) -> &Arc<ServerAnchor> {
        &self.anchor
    }

    /// The identity presented.
    #[must_use]
    pub fn identity(&self) -> &ClientIdentity {
        &self.identity
    }
}

/// The refusal of a host whose connections, and certificates, are not the
/// core's to make.
#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_refusal() -> ConnectError {
    ConnectError::invalid_argument(
        "a browser presents its own certificates: a client identity is for a host that is not one",
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use connectrpc::ErrorCode;
    use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair};

    use super::*;

    fn issued(change: impl FnOnce(&mut CertificateParams)) -> (String, String) {
        let key = KeyPair::generate().expect("key");
        let mut params = CertificateParams::new(vec!["client.test".to_owned()]).expect("params");
        change(&mut params);
        let certificate = params.self_signed(&key).expect("certificate");
        (certificate.pem(), key.serialize_pem())
    }

    fn authority() -> String {
        issued(|params| params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained)).0
    }

    fn refusal(chain: &str, key: &str) -> ClientIdentityError {
        ClientIdentity::from_pem(chain.as_bytes(), key.as_bytes()).expect_err("refused")
    }

    #[test]
    fn a_chain_and_its_key_are_an_identity_whose_debug_hides_the_key() {
        let (chain, key) = issued(|_| {});
        let identity = ClientIdentity::from_pem(chain.as_bytes(), key.as_bytes()).expect("usable");
        let shown = format!("{identity:?}");
        assert!(shown.contains("<redacted>"), "{shown}");
        assert!(!shown.contains("PRIVATE"), "{shown}");
    }

    #[test]
    fn an_unusable_chain_is_refused_with_its_reason() {
        let (chain, key) = issued(|_| {});
        assert_eq!(refusal("", &key), ClientIdentityError::EmptyChain);
        assert_eq!(refusal(&key, &key), ClientIdentityError::MalformedChain);
        let many = chain.repeat(MAX_CLIENT_CHAIN_CERTIFICATES + 1);
        assert_eq!(refusal(&many, &key), ClientIdentityError::TooLarge);
        let long = " ".repeat(MAX_CLIENT_PEM + 1);
        assert_eq!(refusal(&long, &key), ClientIdentityError::TooLarge);
        assert_eq!(refusal(&chain, &long), ClientIdentityError::TooLarge);
    }

    #[test]
    fn a_ca_or_a_server_only_leaf_is_refused() {
        let (chain, key) =
            issued(|params| params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained));
        assert_eq!(refusal(&chain, &key), ClientIdentityError::NotAClientLeaf);
        let (chain, key) = issued(|params| {
            params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        });
        assert_eq!(refusal(&chain, &key), ClientIdentityError::NotAClientLeaf);
    }

    #[test]
    fn a_key_that_is_not_one_matching_private_key_is_refused() {
        let (chain, key) = issued(|_| {});
        assert_eq!(refusal(&chain, ""), ClientIdentityError::MalformedKey);
        assert_eq!(refusal(&chain, &chain), ClientIdentityError::MalformedKey);
        assert_eq!(
            refusal(&chain, &key.repeat(2)),
            ClientIdentityError::MalformedKey
        );
        let other = issued(|_| {}).1;
        assert_eq!(refusal(&chain, &other), ClientIdentityError::KeyMismatch);
        let silent = identity::pem("PRIVATE KEY", &[0x30, 0x03, 0x02, 0x01, 0x00]);
        assert_eq!(
            refusal(&chain, &silent),
            ClientIdentityError::UnverifiableKey
        );
    }

    #[test]
    fn an_rsa_key_matches_by_modulus_and_exponent() {
        let key = [
            0x30, 0x0a, 0x02, 0x01, 0x00, 0x02, 0x02, 0x01, 0x01, 0x02, 0x01, 0x03,
        ];
        let certified = [0x30, 0x07, 0x02, 0x02, 0x01, 0x01, 0x02, 0x01, 0x03];
        assert_eq!(matches_leaf(KeyFormat::Pkcs1, &key, &certified), Ok(()));
        let other = [0x30, 0x07, 0x02, 0x02, 0x01, 0x02, 0x02, 0x01, 0x03];
        assert_eq!(
            matches_leaf(KeyFormat::Pkcs1, &key, &other),
            Err(ClientIdentityError::KeyMismatch)
        );
    }

    #[test]
    fn only_a_spiffe_id_names_an_expected_peer() {
        let (chain, key) = issued(|_| {});
        let identity = ClientIdentity::from_pem(chain.as_bytes(), key.as_bytes()).expect("usable");
        let named = identity.clone().expecting_peer("spiffe://prod/ns/a/svc/b");
        assert_eq!(
            held(&named.expect("a SPIFFE ID")),
            ["spiffe://prod/ns/a/svc/b"]
        );
        for peer in [
            "",
            "spiffe://",
            "spiffe:///a",
            "https://a",
            "spiffe://a b",
            "spiffe://a?q",
        ] {
            let refused = identity.clone().expecting_peer(peer).expect_err(peer);
            assert_eq!(refused, ClientIdentityError::MalformedPeer, "{peer}");
            let refused = identity
                .clone()
                .expecting_peers(&["spiffe://prod/a", peer])
                .expect_err(peer);
            assert_eq!(refused, ClientIdentityError::MalformedPeer, "{peer}");
        }
    }

    fn held(identity: &ClientIdentity) -> Vec<&str> {
        identity.peers().iter().map(String::as_str).collect()
    }

    #[test]
    fn a_new_peer_set_clears_what_was_expected_before() {
        let (chain, key) = issued(|_| {});
        let identity = ClientIdentity::from_pem(chain.as_bytes(), key.as_bytes()).expect("usable");
        let old = identity.expecting_peer("spiffe://prod/old").expect("one");
        let new = old
            .clone()
            .expecting_peers(&["spiffe://prod/b", "spiffe://prod/a"])
            .expect("two");
        assert_eq!(held(&new), ["spiffe://prod/a", "spiffe://prod/b"]);
        let one = new.expecting_peer("spiffe://prod/c").expect("one");
        assert_eq!(held(&one), ["spiffe://prod/c"]);
        assert_eq!(
            held(&old.expecting_peers(&[]).expect("none")),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn the_fingerprint_tells_peer_sets_apart_and_ignores_their_order() {
        let (chain, key) = issued(|_| {});
        let identity = ClientIdentity::from_pem(chain.as_bytes(), key.as_bytes()).expect("usable");
        let expecting = |peers: &[&str]| {
            identity
                .clone()
                .expecting_peers(peers)
                .expect("SPIFFE IDs")
                .fingerprint()
        };
        let (a, b) = ("spiffe://prod/a", "spiffe://prod/b");
        assert_eq!(expecting(&[a, b]), expecting(&[b, a, b]));
        assert_eq!(expecting(&[]), identity.fingerprint());
        for other in [expecting(&[]), expecting(&[a]), expecting(&[b])] {
            assert_ne!(expecting(&[a, b]), other);
        }
    }

    #[test]
    fn a_presentation_needs_a_closed_ca_set_and_a_usable_identity() {
        let (chain, key) = issued(|_| {});
        let from = |trust: &str, key: &str, peers: &[&str]| {
            ClientPresentation::from_pem(trust.as_bytes(), chain.as_bytes(), key.into(), peers)
        };
        for trust in ["", chain.as_str()] {
            let error = from(trust, &key, &[]).expect_err("no trust");
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert!(
                error
                    .message
                    .as_deref()
                    .is_some_and(|m| m.starts_with("UNUSABLE_ANCHOR"))
            );
        }
        let trust = authority();
        for refused in [
            from(&trust, "", &[]),
            from(&trust, &key, &["nobody"]),
            from(&trust, &key, &["spiffe://prod/a", "nobody"]),
        ] {
            assert_eq!(
                refused.expect_err("unusable").code,
                ErrorCode::InvalidArgument
            );
        }
        let (a, b) = ("spiffe://prod/a", "spiffe://prod/b");
        let named = from(&trust, &key, &[b, a]).expect("a set of SPIFFE IDs");
        assert_eq!(held(&named.identity), [a, b]);
        let presentation = from(&trust, &key, &[]).expect("usable");
        assert_eq!(held(&presentation.identity), Vec::<&str>::new());
        let https = "https://peer.example".parse().expect("uri");
        presentation.admit(&https).expect("https");
        for base in ["http://peer.example", "https://user@peer.example"] {
            let error = presentation
                .admit(&base.parse().expect("uri"))
                .expect_err(base);
            assert!(
                error
                    .message
                    .as_deref()
                    .is_some_and(|m| m.starts_with("INSECURE_ANCHORED_PEER")),
                "{base}"
            );
        }
    }
}

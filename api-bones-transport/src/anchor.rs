// SPDX-License-Identifier: MIT
//! The anchored-peer profile: server-only TLS rooted in a set of CA
//! certificates a Rust caller supplies, the one rule native and wasm share.
//!
//! Nothing here touches a socket or a host. It parses and checks the anchor,
//! matches a presented leaf against the URL host (RFC 6125), and classifies a
//! destination address. The native connector and the wasm Node transport call
//! these functions; the host's TLS stack only verifies the chain against the
//! anchor this module hands over.
//!
//! Anchor rule: every certificate is a CA (`cA=TRUE`, plus `keyCertSign` when
//! `keyUsage` is present), and the set is closed: each certificate is
//! self-signed or issued by another certificate of the set, by name and by a
//! signature that verifies under that certificate's key, and every chain of
//! issuers ends at a self-signed certificate of the set. A leaf, an orphan
//! intermediate and a decoy root that only carries an issuer's name are refused
//! when the anchor is built. Only self-signed certificates are trust anchors;
//! an intermediate is a path element, so a chain is checked up to a live
//! self-signed root and never ends at an intermediate. Natively the signature of every link is verified
//! here; on the Node lane the link is checked by name and OpenSSL verifies every
//! signature on each handshake, so a decoy builds there and its connections are
//! refused. A call with a peer policy also proves the presented chain to the
//! anchor in Rust, on both lanes, before the policy sees it (see `path.rs`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use connectrpc::ConnectError;
use sha2::{Digest as _, Sha256};
use x509_parser::extensions::GeneralName;
use x509_parser::pem::Pem;
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::identity::{self, Refusal};

/// The most certificates a caller-supplied anchor may hold.
pub const MAX_ANCHOR_CERTIFICATES: usize = 16;
/// The largest caller-supplied anchor PEM accepted, in bytes.
pub const MAX_ANCHOR_PEM: usize = 64 << 10;
/// The most certificates the trust bundle of a workload identity may hold. A
/// bundle keeps every authority of a trust domain that may still have signed a
/// live certificate, so it outgrows what a caller states.
pub const MAX_BUNDLE_CERTIFICATES: usize = 1024;
/// The most DER a trust bundle may hold, in bytes.
pub const MAX_BUNDLE_DER: usize = 1 << 20;
/// The largest trust bundle PEM accepted, in bytes: room for [`MAX_BUNDLE_DER`]
/// in base64 with its line breaks and [`MAX_BUNDLE_CERTIFICATES`] block markers.
pub const MAX_BUNDLE_PEM: usize = 2 << 20;

/// What a set of certificates may hold.
#[derive(Clone, Copy)]
struct Bound {
    certificates: usize,
    der: usize,
    pem: usize,
}

/// The bound of an anchor a caller states.
const CALLER: Bound = Bound {
    certificates: MAX_ANCHOR_CERTIFICATES,
    der: MAX_ANCHOR_PEM,
    pem: MAX_ANCHOR_PEM,
};

/// The bound of the trust bundle of a workload identity.
const BUNDLE: Bound = Bound {
    certificates: MAX_BUNDLE_CERTIFICATES,
    der: MAX_BUNDLE_DER,
    pem: MAX_BUNDLE_PEM,
};

fn within(found: usize, limit: usize, unit: &'static str) -> Result<(), AnchorError> {
    if found > limit {
        Err(AnchorError::TooLarge { found, limit, unit })
    } else {
        Ok(())
    }
}

/// Why a PEM is not a usable anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorError {
    /// No certificate in the PEM.
    Empty,
    /// Over a cap of its kind: [`MAX_ANCHOR_PEM`] and
    /// [`MAX_ANCHOR_CERTIFICATES`] for a caller's anchor, [`MAX_BUNDLE_PEM`],
    /// [`MAX_BUNDLE_DER`] and [`MAX_BUNDLE_CERTIFICATES`] for a trust bundle.
    TooLarge {
        /// How many of `unit` were stated.
        found: usize,
        /// The most of `unit` accepted.
        limit: usize,
        /// What is counted: certificates, PEM bytes or DER bytes.
        unit: &'static str,
    },
    /// A block that is not a parsable X.509 certificate.
    Malformed,
    /// A certificate that is not a CA allowed to sign certificates.
    NotCa,
    /// A certificate that is neither self-signed nor issued, by name and by a
    /// verifying signature, by another certificate of the set.
    NotClosed,
    /// No self-signed certificate of the anchor is within its validity period
    /// now with an unbroken, live chain of issuers below it.
    Expired,
}

impl AnchorError {
    fn reason(self) -> Cow<'static, str> {
        match self {
            Self::Empty => "the anchor holds no certificate".into(),
            Self::TooLarge { found, limit, unit } => {
                format!("the anchor is over its cap: {found} {unit}, at most {limit}").into()
            }
            Self::Malformed => "the anchor holds a block that is not an X.509 certificate".into(),
            Self::NotCa => {
                "every anchor certificate must be a CA that may sign certificates".into()
            }
            Self::NotClosed => {
                "every anchor certificate must be self-issued or issued by another one".into()
            }
            Self::Expired => {
                "no anchor certificate chains to a self-signed one within its validity period"
                    .into()
            }
        }
    }

    /// The error a call surfaces: `UNUSABLE_ANCHOR`, naming no PEM byte.
    #[must_use]
    pub fn into_error(self) -> ConnectError {
        Refusal::UnusableAnchor.into_error(&self.reason())
    }
}

impl std::fmt::Display for AnchorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason())
    }
}

impl std::error::Error for AnchorError {}

/// The CA certificates that are the only trust of an anchored peer. Built by
/// Rust code from PEM; never part of a consumer-facing option.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerAnchor {
    /// DER, sorted and without duplicates, so equal sets compare equal.
    certs: Vec<Vec<u8>>,
    /// For each certificate, the indices of the certificates that issued it
    /// (by name and by a verifying signature); its own index alone when
    /// self-signed.
    issuers: Vec<Vec<usize>>,
    fingerprint: String,
}

/// Where a certificate stands in the live part of an anchor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// Not live, or no unbroken live chain of issuers leads to a live
    /// self-signed certificate.
    Orphan,
    /// A live self-signed certificate: the only kind of trust anchor.
    Root,
    /// A live certificate chaining to a live root.
    Intermediate,
}

/// The live certificates of an anchor, split by what they may be to a verifier.
pub(crate) struct LiveAnchor {
    /// Self-signed: the trust anchors.
    pub(crate) roots: Vec<LiveRoot>,
    /// Issued by a certificate of the set: path elements, never trust anchors.
    pub(crate) intermediates: Vec<Vec<u8>>,
}

/// A live self-signed certificate and the path length its basicConstraints
/// allow below it. A verifier that keeps only a root's name and key never sees
/// the limit, so it is carried beside the certificate.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LiveRoot {
    pub(crate) der: Vec<u8>,
    /// The `pathLenConstraint`: the most intermediates a path may hold between
    /// this root and its leaf. `None` when the root sets no limit.
    pub(crate) path_len: Option<u32>,
}

/// Classifies the certificates marked `live`: a root is live and self-signed,
/// an intermediate is live and issued by a root or by another intermediate.
fn standing(issuers: &[Vec<usize>], live: &[bool]) -> Vec<Standing> {
    let mut standing: Vec<Standing> = issuers
        .iter()
        .zip(live)
        .enumerate()
        .map(|(index, (by, live))| {
            if *live && by.contains(&index) {
                Standing::Root
            } else {
                Standing::Orphan
            }
        })
        .collect();
    loop {
        let chained: Vec<usize> = issuers
            .iter()
            .enumerate()
            .filter(|(index, by)| {
                live[*index]
                    && standing[*index] == Standing::Orphan
                    && by
                        .iter()
                        .any(|issuer| standing[*issuer] != Standing::Orphan)
            })
            .map(|(index, _)| index)
            .collect();
        if chained.is_empty() {
            return standing;
        }
        for index in chained {
            standing[index] = Standing::Intermediate;
        }
    }
}

impl std::fmt::Debug for ServerAnchor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerAnchor")
            .field("certificates", &self.certs.len())
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

impl ServerAnchor {
    /// Parses one or more PEM certificates a caller states into an anchor.
    ///
    /// # Errors
    ///
    /// [`AnchorError`] for an empty, oversize, unparsable, non-CA or non-closed set.
    pub fn from_pem(pem: &[u8]) -> Result<Self, AnchorError> {
        Self::from_pem_within(pem, CALLER)
    }

    /// Parses the trust bundle of a workload identity, in PEM, into an anchor,
    /// under the rules of [`from_pem`](Self::from_pem) and the caps of a bundle.
    /// Not for a set a caller states: that one is held to
    /// [`from_pem`](Self::from_pem).
    ///
    /// # Errors
    ///
    /// [`AnchorError`] for an empty, oversize, unparsable, non-CA or non-closed set.
    pub fn from_pem_bundle(pem: &[u8]) -> Result<Self, AnchorError> {
        Self::from_pem_within(pem, BUNDLE)
    }

    fn from_pem_within(pem: &[u8], bound: Bound) -> Result<Self, AnchorError> {
        within(pem.len(), bound.pem, "PEM bytes")?;
        let mut certs: Vec<Vec<u8>> = Vec::new();
        for block in Pem::iter_from_buffer(pem) {
            let block = block.map_err(|_| AnchorError::Malformed)?;
            if block.label != "CERTIFICATE" {
                return Err(AnchorError::Malformed);
            }
            certs.push(block.contents);
        }
        Self::from_certs(certs, bound)
    }

    /// An anchor of the certificates a trust bundle holds back to back in DER,
    /// as [`from_pem_bundle`](Self::from_pem_bundle) reads them from PEM.
    #[cfg(all(feature = "ambient", not(target_arch = "wasm32")))]
    pub(crate) fn from_der_bundle(mut bundle: &[u8]) -> Result<Self, AnchorError> {
        let mut certs = Vec::new();
        while !bundle.is_empty() {
            let (rest, _) =
                X509Certificate::from_der(bundle).map_err(|_| AnchorError::Malformed)?;
            certs.push(bundle[..bundle.len() - rest.len()].to_vec());
            bundle = rest;
        }
        Self::from_certs(certs, BUNDLE)
    }

    /// The one constructor of an anchor, over certificates in DER.
    fn from_certs(mut certs: Vec<Vec<u8>>, bound: Bound) -> Result<Self, AnchorError> {
        if certs.is_empty() {
            return Err(AnchorError::Empty);
        }
        certs.sort();
        certs.dedup();
        within(certs.len(), bound.certificates, "certificates")?;
        within(certs.iter().map(Vec::len).sum(), bound.der, "DER bytes")?;
        let parsed = certs
            .iter()
            .map(|der| {
                X509Certificate::from_der(der)
                    .map(|(_, cert)| cert)
                    .map_err(|_| AnchorError::Malformed)
            })
            .collect::<Result<Vec<_>, _>>()?;
        for cert in &parsed {
            check_ca(cert)?;
        }
        let issuers = issuers_of(&parsed);
        if standing(&issuers, &vec![true; parsed.len()]).contains(&Standing::Orphan) {
            return Err(AnchorError::NotClosed);
        }
        let mut digest = Sha256::new();
        for der in &certs {
            digest.update(u64::try_from(der.len()).unwrap_or(u64::MAX).to_be_bytes());
            digest.update(der);
        }
        let fingerprint = identity::owner_id(digest.finalize().as_slice());
        Ok(Self {
            certs,
            issuers,
            fingerprint,
        })
    }

    /// The SHA-256 of the sorted certificate set, as hex. Equal sets have equal
    /// fingerprints; it is the only thing an error or a log names of an anchor.
    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// The number of certificates.
    #[must_use]
    pub fn len(&self) -> usize {
        self.certs.len()
    }

    /// Always false: an anchor holds at least one certificate.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.certs.is_empty()
    }

    /// Where each certificate stands at `now` (unix seconds): the closure of
    /// the set is checked again over the certificates still within their
    /// validity period, so an expired root takes its intermediates with it.
    fn live_standing(&self, now: i64) -> Result<Vec<Standing>, AnchorError> {
        let live: Vec<bool> = self
            .certs
            .iter()
            .map(|der| {
                X509Certificate::from_der(der).is_ok_and(|(_, cert)| {
                    let validity = cert.validity();
                    validity.not_before.timestamp() <= now && now <= validity.not_after.timestamp()
                })
            })
            .collect();
        let placed = standing(&self.issuers, &live);
        if placed.contains(&Standing::Root) {
            Ok(placed)
        } else {
            Err(AnchorError::Expired)
        }
    }

    /// The DER of every certificate that is within its validity period at
    /// `now` (unix seconds) and chains to a live self-signed certificate of the
    /// set.
    ///
    /// # Errors
    ///
    /// [`AnchorError::Expired`] when no self-signed certificate is live.
    pub fn live_ders(&self, now: i64) -> Result<Vec<&[u8]>, AnchorError> {
        Ok(self
            .certs
            .iter()
            .zip(self.live_standing(now)?)
            .filter(|(_, place)| *place != Standing::Orphan)
            .map(|(der, _)| der.as_slice())
            .collect())
    }

    /// The live certificates at `now`, the self-signed ones apart from the
    /// rest.
    ///
    /// # Errors
    ///
    /// [`AnchorError::Expired`] when no self-signed certificate is live.
    pub(crate) fn live_chain(&self, now: i64) -> Result<LiveAnchor, AnchorError> {
        let mut live = LiveAnchor {
            roots: Vec::new(),
            intermediates: Vec::new(),
        };
        for (der, place) in self.certs.iter().zip(self.live_standing(now)?) {
            match place {
                Standing::Root => live.roots.push(LiveRoot {
                    der: der.clone(),
                    path_len: path_len_of(der),
                }),
                Standing::Intermediate => live.intermediates.push(der.clone()),
                Standing::Orphan => {}
            }
        }
        Ok(live)
    }

    /// The live certificates as PEM text, for a host TLS stack.
    ///
    /// # Errors
    ///
    /// [`AnchorError::Expired`] when no self-signed certificate is live at `now`.
    pub fn live_pem(&self, now: i64) -> Result<String, AnchorError> {
        Ok(self
            .live_ders(now)?
            .into_iter()
            .map(|der| identity::pem("CERTIFICATE", der))
            .collect())
    }
}

/// The `pathLenConstraint` of an anchor certificate, which `from_pem` has
/// already parsed.
fn path_len_of(der: &[u8]) -> Option<u32> {
    let (_, cert) = X509Certificate::from_der(der).ok()?;
    cert.basic_constraints()
        .ok()
        .flatten()
        .and_then(|found| found.value.path_len_constraint)
}

/// For each certificate, the certificates of `certs` that carry its issuer's
/// name and whose key verifies its signature. A self-signed certificate is its
/// own issuer and no other is looked for: it is a root by itself. Candidates are
/// indexed by subject, so a set of roots costs one verification each.
fn issuers_of(certs: &[X509Certificate<'_>]) -> Vec<Vec<usize>> {
    let mut named: HashMap<&[u8], Vec<usize>> = HashMap::new();
    for (index, cert) in certs.iter().enumerate() {
        named
            .entry(cert.subject().as_raw())
            .or_default()
            .push(index);
    }
    certs
        .iter()
        .enumerate()
        .map(|(index, cert)| {
            let issuer = cert.issuer().as_raw();
            if issuer == cert.subject().as_raw() && signed_by(cert, cert) {
                return vec![index];
            }
            named
                .get(issuer)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&other| other != index && signed_by(cert, &certs[other]))
                .collect()
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn signed_by(cert: &X509Certificate<'_>, issuer: &X509Certificate<'_>) -> bool {
    cert.verify_signature(Some(issuer.public_key())).is_ok()
}

/// The Node lane's OpenSSL verifies every link on the handshake.
#[cfg(target_arch = "wasm32")]
fn signed_by(_cert: &X509Certificate<'_>, _issuer: &X509Certificate<'_>) -> bool {
    true
}

fn check_ca(cert: &X509Certificate<'_>) -> Result<(), AnchorError> {
    let is_ca = cert
        .basic_constraints()
        .map_err(|_| AnchorError::Malformed)?
        .is_some_and(|found| found.value.ca);
    let may_sign = cert
        .key_usage()
        .map_err(|_| AnchorError::Malformed)?
        .is_none_or(|found| found.value.key_cert_sign());
    if is_ca && may_sign {
        Ok(())
    } else {
        Err(AnchorError::NotCa)
    }
}

/// The current time in unix seconds, from the host clock.
#[must_use]
pub fn now_unix() -> i64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            })
    }
    #[cfg(target_arch = "wasm32")]
    {
        i64::try_from(std::time::Duration::from_secs_f64(js_sys::Date::now() / 1000.0).as_secs())
            .unwrap_or(i64::MAX)
    }
}

/// Why a URL is not an anchored peer: not `https:`, or it carries userinfo.
///
/// # Errors
///
/// [`Refusal::InsecureAnchoredPeer`].
pub fn check_anchored_url(scheme: &str, authority: &str) -> Result<(), Refusal> {
    if scheme == "https" && !authority.contains('@') {
        Ok(())
    } else {
        Err(Refusal::InsecureAnchoredPeer)
    }
}

/// Admits a presented chain (leaf first, DER) for `host` under RFC 6125: the
/// leaf is not a CA, its extended key usage is absent or includes server
/// authentication (`anyExtendedKeyUsage` alone does not, as in webpki), and one of its subjectAltNames names `host`. Only SAN
/// entries count (no common-name fallback). A DNS name matches ASCII
/// case-insensitively with a trailing dot ignored, and a wildcard only as the
/// whole left-most label with at least two labels after it. An IP-literal host
/// matches an iPAddress entry exactly and never a DNS one. Chain validity is
/// the TLS stack's, against the anchor.
///
/// # Errors
///
/// [`Refusal::PeerAnchorRefused`].
pub fn admits_host(chain: &[Vec<u8>], host: &str) -> Result<(), Refusal> {
    let leaf = chain.first().ok_or(Refusal::PeerAnchorRefused)?;
    let (_, cert) = X509Certificate::from_der(leaf).map_err(|_| Refusal::PeerAnchorRefused)?;
    let is_ca = cert
        .basic_constraints()
        .map_err(|_| Refusal::PeerAnchorRefused)?
        .is_some_and(|found| found.value.ca);
    let serves = cert
        .extended_key_usage()
        .map_err(|_| Refusal::PeerAnchorRefused)?
        .is_none_or(|found| found.value.server_auth);
    let names = cert
        .subject_alternative_name()
        .map_err(|_| Refusal::PeerAnchorRefused)?
        .ok_or(Refusal::PeerAnchorRefused)?;
    if is_ca || !serves {
        return Err(Refusal::PeerAnchorRefused);
    }
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    let found = match literal.parse::<IpAddr>() {
        Ok(ip) => {
            let octets = match ip {
                IpAddr::V4(v4) => v4.octets().to_vec(),
                IpAddr::V6(v6) => v6.octets().to_vec(),
            };
            names.value.general_names.iter().any(
                |name| matches!(name, GeneralName::IPAddress(bytes) if *bytes == octets.as_slice()),
            )
        }
        Err(_) => names.value.general_names.iter().any(
            |name| matches!(name, GeneralName::DNSName(pattern) if dns_matches(pattern, host)),
        ),
    };
    if found {
        Ok(())
    } else {
        Err(Refusal::PeerAnchorRefused)
    }
}

fn normalized(name: &str) -> Option<String> {
    let name = name.strip_suffix('.').unwrap_or(name);
    (name.is_ascii() && !name.is_empty() && !name.contains(char::is_whitespace))
        .then(|| name.to_ascii_lowercase())
}

fn dns_matches(pattern: &str, host: &str) -> bool {
    let (Some(pattern), Some(host)) = (normalized(pattern), normalized(host)) else {
        return false;
    };
    if !pattern.contains('*') {
        return pattern == host;
    }
    let Some(rest) = pattern.strip_prefix("*.") else {
        return false;
    };
    if rest.contains('*') || !rest.contains('.') || rest.split('.').any(str::is_empty) {
        return false;
    }
    host.split_once('.')
        .is_some_and(|(label, tail)| !label.is_empty() && tail == rest)
}

/// Why a destination address is never dialed, or `None` when it may be.
///
/// Refused: loopback, unspecified, link-local, multicast, broadcast and the
/// cloud metadata addresses `100.100.100.200` and `fd00:ec2::254`, after the
/// IPv4-mapped (`::ffff:0:0/96`) and NAT64 (`64:ff9b::/96`) forms are decoded.
/// Private (RFC 1918), CGNAT and ULA space is admitted: an anchored peer may
/// sit on a pod or cluster address.
#[must_use]
pub fn destination_refusal(ip: IpAddr) -> Option<&'static str> {
    match ip {
        IpAddr::V4(v4) => v4_refusal(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return v4_refusal(mapped);
            }
            let segments = v6.segments();
            if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [a, b] = segments[6].to_be_bytes();
                let [c, d] = segments[7].to_be_bytes();
                return v4_refusal(Ipv4Addr::new(a, b, c, d));
            }
            if v6.is_loopback() {
                Some("a loopback address")
            } else if v6.is_unspecified() {
                Some("an unspecified address")
            } else if segments[0] & 0xffc0 == 0xfe80 {
                Some("a link-local address")
            } else if v6.is_multicast() {
                Some("a multicast address")
            } else if v6 == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254) {
                Some("a cloud metadata address")
            } else {
                None
            }
        }
    }
}

fn v4_refusal(ip: Ipv4Addr) -> Option<&'static str> {
    if ip.is_loopback() {
        Some("a loopback address")
    } else if ip.octets()[0] == 0 {
        Some("an unspecified address")
    } else if ip.is_link_local() {
        Some("a link-local address")
    } else if ip.is_multicast() {
        Some("a multicast address")
    } else if ip.is_broadcast() {
        Some("a broadcast address")
    } else if ip == Ipv4Addr::new(100, 100, 100, 200) {
        Some("a cloud metadata address")
    } else {
        None
    }
}

/// Admits the textual address a host reports for a connection (an IPv6 zone id
/// and brackets are ignored); an address that does not parse is refused.
///
/// # Errors
///
/// [`Refusal::PeerDestinationRefused`].
pub fn admit_destination(address: &str) -> Result<(), Refusal> {
    let bare = address.trim_start_matches('[').trim_end_matches(']');
    let bare = bare.split('%').next().unwrap_or(bare);
    match bare.parse::<IpAddr>() {
        Ok(ip) if destination_refusal(ip).is_none() => Ok(()),
        _ => Err(Refusal::PeerDestinationRefused),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    struct Issued {
        der: Vec<u8>,
        pem: String,
        cert: rcgen::Certificate,
        key: rcgen::KeyPair,
    }

    /// The parameters of a CA certificate named `name`.
    fn ca_params(name: &str) -> rcgen::CertificateParams {
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        params
    }

    /// A self-signed certificate with `params`, with the key that signed it.
    fn self_issued(params: rcgen::CertificateParams) -> Issued {
        let key = rcgen::KeyPair::generate().expect("key");
        let cert = params.self_signed(&key).expect("root");
        Issued {
            der: cert.der().to_vec(),
            pem: cert.pem(),
            cert,
            key,
        }
    }

    fn root(name: &str) -> Issued {
        self_issued(ca_params(name))
    }

    /// A CA named `name` that `authority` signs for a key of its own.
    fn issued_ca(name: &str, authority: &Issued) -> rcgen::Certificate {
        let key = rcgen::KeyPair::generate().expect("key");
        ca_params(name)
            .signed_by(&key, &authority.cert, &authority.key)
            .expect("ca")
    }

    fn leaf(
        names: &[&str],
        ips: &[IpAddr],
        usages: Vec<rcgen::ExtendedKeyUsagePurpose>,
    ) -> Vec<u8> {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.subject_alt_names = names
            .iter()
            .map(|name| rcgen::SanType::DnsName((*name).try_into().expect("dns")))
            .chain(ips.iter().map(|ip| rcgen::SanType::IpAddress(*ip)))
            .collect();
        params.extended_key_usages = usages;
        let authority = root("leaf issuer");
        params
            .signed_by(&key, &authority.cert, &authority.key)
            .expect("leaf")
            .der()
            .to_vec()
    }

    fn serving(names: &[&str]) -> Vec<Vec<u8>> {
        vec![leaf(names, &[], vec![])]
    }

    #[test]
    fn a_root_is_an_anchor_and_equal_sets_share_a_fingerprint() {
        let (a, b) = (root("a"), root("b"));
        let one = ServerAnchor::from_pem(a.pem.as_bytes()).expect("one");
        assert_eq!((one.len(), one.is_empty()), (1, false));
        let both = ServerAnchor::from_pem(format!("{}{}", a.pem, b.pem).as_bytes()).expect("two");
        let swapped =
            ServerAnchor::from_pem(format!("{}{}", b.pem, a.pem).as_bytes()).expect("two");
        assert_eq!(both, swapped);
        assert_eq!(both.fingerprint(), swapped.fingerprint());
        assert_ne!(one.fingerprint(), both.fingerprint());
        assert_eq!(both.fingerprint().len(), 64);
        let doubled =
            ServerAnchor::from_pem(format!("{}{}", a.pem, a.pem).as_bytes()).expect("dup");
        assert_eq!(doubled, one);
    }

    #[test]
    fn a_pem_that_is_not_a_usable_anchor_is_refused_with_its_reason() {
        let a = root("a");
        assert_eq!(ServerAnchor::from_pem(b""), Err(AnchorError::Empty));
        assert!(ServerAnchor::from_pem(b"not a pem").is_err());
        let other = "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n";
        assert_eq!(
            ServerAnchor::from_pem(other.as_bytes()),
            Err(AnchorError::Malformed)
        );
        let junk = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        assert_eq!(
            ServerAnchor::from_pem(junk.as_bytes()),
            Err(AnchorError::Malformed)
        );
        assert_eq!(
            ServerAnchor::from_pem(&vec![b'x'; MAX_ANCHOR_PEM + 1]),
            Err(AnchorError::TooLarge {
                found: MAX_ANCHOR_PEM + 1,
                limit: MAX_ANCHOR_PEM,
                unit: "PEM bytes"
            })
        );
        assert!(ServerAnchor::from_pem(a.pem.as_bytes()).is_ok());
    }

    /// The PEM of `count` roots, each with a name and a key of its own.
    fn roots(count: usize) -> Vec<String> {
        (0..count).map(|n| root(&format!("r{n}")).pem).collect()
    }

    #[test]
    fn a_trust_bundle_holds_far_more_roots_than_a_callers_anchor() {
        let pems = roots(MAX_BUNDLE_CERTIFICATES + 1);
        for held in [83, MAX_BUNDLE_CERTIFICATES] {
            let anchor =
                ServerAnchor::from_pem_bundle(pems[..held].concat().as_bytes()).expect("bundle");
            assert_eq!(anchor.len(), held);
            assert_eq!(anchor.live_ders(now_unix()).expect("live").len(), held);
        }
        let over = ServerAnchor::from_pem_bundle(pems.concat().as_bytes()).unwrap_err();
        assert_eq!(
            over,
            AnchorError::TooLarge {
                found: 1025,
                limit: 1024,
                unit: "certificates"
            }
        );
        assert_eq!(
            over.to_string(),
            "the anchor is over its cap: 1025 certificates, at most 1024"
        );
        let caller = pems[..=MAX_ANCHOR_CERTIFICATES].concat();
        assert_eq!(
            ServerAnchor::from_pem(caller.as_bytes()),
            Err(AnchorError::TooLarge {
                found: 17,
                limit: 16,
                unit: "certificates"
            })
        );
        let held = pems[..MAX_ANCHOR_CERTIFICATES].concat();
        assert!(ServerAnchor::from_pem(held.as_bytes()).is_ok());
    }

    #[test]
    fn a_trust_bundle_is_capped_in_pem_and_in_der_bytes() {
        assert_eq!(
            ServerAnchor::from_pem_bundle(&vec![b'x'; MAX_BUNDLE_PEM + 1]),
            Err(AnchorError::TooLarge {
                found: MAX_BUNDLE_PEM + 1,
                limit: MAX_BUNDLE_PEM,
                unit: "PEM bytes"
            })
        );
        let heavy = |name: &str| {
            let mut params = ca_params(name);
            params.custom_extensions = vec![rcgen::CustomExtension::from_oid_content(
                &[1, 3, 6, 1, 4, 1, 55555, 1],
                vec![0; 600 << 10],
            )];
            self_issued(params)
        };
        let (a, b) = (heavy("a"), heavy("b"));
        let both = format!("{}{}", a.pem, b.pem);
        assert_eq!(
            ServerAnchor::from_pem_bundle(both.as_bytes()),
            Err(AnchorError::TooLarge {
                found: a.der.len() + b.der.len(),
                limit: MAX_BUNDLE_DER,
                unit: "DER bytes"
            })
        );
    }

    #[test]
    fn a_leaf_or_a_cert_that_may_not_sign_is_not_an_anchor() {
        let authority = root("issuer");
        let key = rcgen::KeyPair::generate().expect("key");
        let params = rcgen::CertificateParams::new(vec!["x.test".to_owned()]).expect("params");
        let leaf = params
            .signed_by(&key, &authority.cert, &authority.key)
            .expect("leaf");
        assert_eq!(
            ServerAnchor::from_pem(leaf.pem().as_bytes()),
            Err(AnchorError::NotCa)
        );
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        let cert = params.self_signed(&key).expect("cert");
        assert_eq!(
            ServerAnchor::from_pem(cert.pem().as_bytes()),
            Err(AnchorError::NotCa)
        );
    }

    #[test]
    fn an_intermediate_is_an_anchor_only_with_its_issuer_in_the_set() {
        let authority = root("root");
        let intermediate = intermediate_of(&authority);
        assert_eq!(
            ServerAnchor::from_pem(intermediate.pem().as_bytes()),
            Err(AnchorError::NotClosed)
        );
        let closed = format!("{}{}", intermediate.pem(), authority.pem);
        assert_eq!(
            ServerAnchor::from_pem(closed.as_bytes())
                .expect("closed")
                .len(),
            2
        );
    }

    fn intermediate_of(authority: &Issued) -> rcgen::Certificate {
        issued_ca("intermediate", authority)
    }

    #[test]
    fn a_decoy_root_that_only_carries_the_issuers_name_does_not_close_the_set() {
        let genuine = root("root");
        let intermediate = intermediate_of(&genuine);
        // Same subject name, another key: the intermediate's name link holds
        // and its signature does not verify under the decoy.
        let decoy = root("root");
        let fake = format!("{}{}", intermediate.pem(), decoy.pem);
        assert_eq!(
            ServerAnchor::from_pem(fake.as_bytes()),
            Err(AnchorError::NotClosed)
        );
        let genuine_set = format!("{}{}", intermediate.pem(), genuine.pem);
        assert!(ServerAnchor::from_pem(genuine_set.as_bytes()).is_ok());
        // Genuine and decoy together: every certificate is issued by a
        // verifying issuer, so the set closes.
        let both = format!("{}{}{}", intermediate.pem(), genuine.pem, decoy.pem);
        assert_eq!(
            ServerAnchor::from_pem(both.as_bytes())
                .expect("closed")
                .len(),
            3
        );
    }

    #[test]
    fn a_certificate_named_as_its_own_issuer_but_signed_by_another_key_is_not_self_signed() {
        let authority = root("same name");
        let forged = issued_ca("same name", &authority);
        assert_eq!(
            ServerAnchor::from_pem(forged.pem().as_bytes()),
            Err(AnchorError::NotClosed)
        );
    }

    #[test]
    fn only_certificates_within_their_validity_are_live() {
        let a = root("a");
        let anchor = ServerAnchor::from_pem(a.pem.as_bytes()).expect("anchor");
        let now = now_unix();
        assert_eq!(anchor.live_ders(now).expect("live"), vec![a.der.as_slice()]);
        assert!(
            anchor
                .live_pem(now)
                .expect("pem")
                .starts_with("-----BEGIN CERTIFICATE-----\n")
        );
        assert_eq!(anchor.live_ders(0), Err(AnchorError::Expired));
        assert_eq!(anchor.live_pem(i64::MAX), Err(AnchorError::Expired));
    }

    fn expired_root(name: &str) -> Issued {
        let mut params = ca_params(name);
        params.not_before = rcgen::date_time_ymd(2000, 1, 1);
        params.not_after = rcgen::date_time_ymd(2001, 1, 1);
        self_issued(params)
    }

    #[test]
    fn an_intermediate_is_live_only_with_a_live_root_below_an_unbroken_chain() {
        let live_root = root("root");
        let intermediate = intermediate_of(&live_root);
        let anchor =
            ServerAnchor::from_pem(format!("{}{}", intermediate.pem(), live_root.pem).as_bytes())
                .expect("closed");
        let now = now_unix();
        let live = anchor.live_ders(now).expect("live");
        assert_eq!(live.len(), 2);
        let chain = anchor.live_chain(now).expect("chain");
        assert_eq!(
            chain.roots,
            vec![LiveRoot {
                der: live_root.der.clone(),
                path_len: None
            }]
        );
        assert_eq!(chain.intermediates, vec![intermediate.der().to_vec()]);

        // The root expired, the intermediate has not: the intermediate is no
        // trust anchor, so nothing is live.
        let lapsed = expired_root("root");
        let under_lapsed = intermediate_of(&lapsed);
        let anchor =
            ServerAnchor::from_pem(format!("{}{}", under_lapsed.pem(), lapsed.pem).as_bytes())
                .expect("closed at build");
        assert_eq!(anchor.live_ders(now), Err(AnchorError::Expired));
        assert!(matches!(anchor.live_chain(now), Err(AnchorError::Expired)));
        assert_eq!(anchor.live_pem(now), Err(AnchorError::Expired));

        // A live root next to the expired chain keeps only what chains to it.
        let both = format!("{}{}{}", under_lapsed.pem(), lapsed.pem, live_root.pem);
        let anchor = ServerAnchor::from_pem(both.as_bytes()).expect("closed");
        assert_eq!(
            anchor.live_ders(now).expect("live"),
            vec![live_root.der.as_slice()]
        );
    }

    #[test]
    fn a_root_carries_the_path_length_its_basic_constraints_set() {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(2));
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "limited");
        let limited = params.self_signed(&key).expect("limited");
        let anchor = ServerAnchor::from_pem(limited.pem().as_bytes()).expect("anchor");
        let chain = anchor.live_chain(now_unix()).expect("chain");
        assert_eq!(
            chain
                .roots
                .iter()
                .map(|root| root.path_len)
                .collect::<Vec<_>>(),
            vec![Some(2)]
        );
    }

    #[test]
    fn a_set_whose_issuers_only_issue_each_other_has_no_root_and_is_not_closed() {
        let a = rcgen::KeyPair::generate().expect("key");
        let b = rcgen::KeyPair::generate().expect("key");
        let ca = |name: &str| {
            let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
            params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            params
                .distinguished_name
                .push(rcgen::DnType::CommonName, name);
            params
        };
        let one = ca("one").self_signed(&a).expect("one");
        let two = ca("two").signed_by(&b, &one, &a).expect("two");
        // `one` re-issued by `two`: a cross-signed pair, no self-signed member.
        let one_by_two = ca("one").signed_by(&a, &two, &b).expect("one by two");
        let pair = format!("{}{}", one_by_two.pem(), two.pem());
        assert_eq!(
            ServerAnchor::from_pem(pair.as_bytes()),
            Err(AnchorError::NotClosed)
        );
    }

    #[test]
    fn debug_of_an_anchor_names_its_fingerprint_and_no_certificate() {
        let anchor = ServerAnchor::from_pem(root("secret-subject").pem.as_bytes()).expect("anchor");
        let shown = format!("{anchor:?}");
        assert!(shown.contains(anchor.fingerprint()));
        assert!(!shown.contains("secret-subject") && !shown.contains("BEGIN"));
    }

    #[test]
    fn an_anchor_error_is_unusable_anchor_without_the_pem() {
        for error in [
            AnchorError::Empty,
            AnchorError::TooLarge {
                found: 17,
                limit: 16,
                unit: "certificates",
            },
            AnchorError::Malformed,
            AnchorError::NotCa,
            AnchorError::NotClosed,
            AnchorError::Expired,
        ] {
            let surfaced = error.into_error();
            assert_eq!(surfaced.code, connectrpc::ErrorCode::FailedPrecondition);
            let info = api_bones::connect::error_info(&surfaced).expect("info");
            assert_eq!(
                (info.code.as_str(), info.emitter.as_str()),
                (identity::UNUSABLE_ANCHOR, "bones")
            );
            assert_eq!(error.to_string(), error.reason());
        }
    }

    #[test]
    fn a_dns_san_names_the_host_per_rfc_6125() {
        let exact = serving(&["x.a.test"]);
        assert_eq!(admits_host(&exact, "x.a.test"), Ok(()));
        assert_eq!(admits_host(&exact, "X.A.TEST."), Ok(()));
        assert_eq!(
            admits_host(&exact, "y.a.test"),
            Err(Refusal::PeerAnchorRefused)
        );
        let wildcard = serving(&["*.a.test"]);
        assert_eq!(admits_host(&wildcard, "x.a.test"), Ok(()));
        for refused in ["y.x.a.test", "a.test", ".a.test", "xä.a.test"] {
            assert_eq!(
                admits_host(&wildcard, refused),
                Err(Refusal::PeerAnchorRefused),
                "{refused}"
            );
        }
        for pattern in [
            "x*.a.test",
            "*x.a.test",
            "a.*.test",
            "*.test",
            "*",
            "*.*.test",
        ] {
            assert!(!dns_matches(pattern, "xy.a.test"), "{pattern}");
            assert!(!dns_matches(pattern, "x.test"), "{pattern}");
        }
        assert!(!dns_matches("", ""));
    }

    #[test]
    fn a_common_name_alone_or_a_dns_san_for_an_ip_host_is_refused() {
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("params");
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "x.a.test");
        let authority = root("issuer");
        let cn_only = params
            .signed_by(&key, &authority.cert, &authority.key)
            .expect("cn");
        assert_eq!(
            admits_host(&[cn_only.der().to_vec()], "x.a.test"),
            Err(Refusal::PeerAnchorRefused)
        );
        assert_eq!(
            admits_host(&serving(&["10.0.0.5"]), "10.0.0.5"),
            Err(Refusal::PeerAnchorRefused)
        );
        let ip: IpAddr = "10.0.0.5".parse().expect("ip");
        let by_ip = vec![leaf(&[], &[ip], vec![])];
        assert_eq!(admits_host(&by_ip, "10.0.0.5"), Ok(()));
        assert_eq!(
            admits_host(&by_ip, "10.0.0.6"),
            Err(Refusal::PeerAnchorRefused)
        );
        assert_eq!(
            admits_host(&by_ip, "x.a.test"),
            Err(Refusal::PeerAnchorRefused)
        );
        let v6: IpAddr = "fd00::5".parse().expect("ip");
        assert_eq!(
            admits_host(&[leaf(&[], &[v6], vec![])], "[fd00::5]"),
            Ok(())
        );
    }

    #[test]
    fn the_leaf_must_serve_and_must_not_be_a_ca() {
        use rcgen::ExtendedKeyUsagePurpose::{ClientAuth, ServerAuth};
        assert_eq!(
            admits_host(&[leaf(&["x.test"], &[], vec![ServerAuth])], "x.test"),
            Ok(())
        );
        assert_eq!(
            admits_host(&[leaf(&["x.test"], &[], vec![ClientAuth])], "x.test"),
            Err(Refusal::PeerAnchorRefused)
        );
        assert_eq!(
            admits_host(
                &[leaf(
                    &["x.test"],
                    &[],
                    vec![rcgen::ExtendedKeyUsagePurpose::Any]
                )],
                "x.test"
            ),
            Err(Refusal::PeerAnchorRefused)
        );
        assert_eq!(
            admits_host(
                &[leaf(
                    &["x.test"],
                    &[],
                    vec![ServerAuth, rcgen::ExtendedKeyUsagePurpose::Any]
                )],
                "x.test"
            ),
            Ok(())
        );
        let key = rcgen::KeyPair::generate().expect("key");
        let mut params = rcgen::CertificateParams::new(vec!["x.test".to_owned()]).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = params.self_signed(&key).expect("ca");
        assert_eq!(
            admits_host(&[ca.der().to_vec()], "x.test"),
            Err(Refusal::PeerAnchorRefused)
        );
        assert_eq!(admits_host(&[], "x.test"), Err(Refusal::PeerAnchorRefused));
        assert_eq!(
            admits_host(&[vec![1, 2, 3]], "x.test"),
            Err(Refusal::PeerAnchorRefused)
        );
        let no_san = rcgen::CertificateParams::new(Vec::new()).expect("params");
        let bare = no_san
            .self_signed(&rcgen::KeyPair::generate().expect("key"))
            .expect("bare");
        assert_eq!(
            admits_host(&[bare.der().to_vec()], "x.test"),
            Err(Refusal::PeerAnchorRefused)
        );
    }

    #[test]
    fn loopback_unspecified_link_local_multicast_and_metadata_are_never_dialed() {
        for refused in [
            "127.0.0.1",
            "127.9.9.9",
            "0.0.0.0",
            "0.1.2.3",
            "169.254.169.254",
            "224.0.0.1",
            "255.255.255.255",
            "100.100.100.200",
            "::1",
            "::",
            "fe80::1",
            "ff02::1",
            "fd00:ec2::254",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
        ] {
            let ip: IpAddr = refused.parse().expect("ip");
            assert!(destination_refusal(ip).is_some(), "{refused}");
            assert_eq!(
                admit_destination(refused),
                Err(Refusal::PeerDestinationRefused),
                "{refused}"
            );
        }
        for admitted in [
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.1",
            "100.64.0.1",
            "93.184.216.34",
            "fd00::5",
            "2001:db8::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
        ] {
            assert_eq!(admit_destination(admitted), Ok(()), "{admitted}");
        }
    }

    #[test]
    fn a_reported_address_is_read_without_brackets_or_zone_and_refused_when_unreadable() {
        assert_eq!(admit_destination("[fd00::5]"), Ok(()));
        assert_eq!(
            admit_destination("fe80::1%eth0"),
            Err(Refusal::PeerDestinationRefused)
        );
        assert_eq!(admit_destination("fd00::5%eth0"), Ok(()));
        for unreadable in ["", "localhost", "10.0.0", "10.0.0.1.2"] {
            assert_eq!(
                admit_destination(unreadable),
                Err(Refusal::PeerDestinationRefused),
                "{unreadable}"
            );
        }
    }

    #[test]
    fn an_anchored_url_is_https_without_userinfo() {
        assert_eq!(check_anchored_url("https", "peer.test:8443"), Ok(()));
        for (scheme, authority) in [
            ("http", "peer.test"),
            ("https", "u:p@peer.test"),
            ("", "peer.test"),
        ] {
            assert_eq!(
                check_anchored_url(scheme, authority),
                Err(Refusal::InsecureAnchoredPeer),
                "{scheme} {authority}"
            );
        }
    }
}

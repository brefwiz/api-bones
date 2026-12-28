// SPDX-License-Identifier: MIT
//! The operator rule for a JavaScript host under Node: the checks of
//! `HttpTransport::operator`, so a host that
//! dials with its own TLS stack runs the same rule. Built alone as a module of
//! its own; every refusal is the string `CODE: detail`, or the detail of a
//! refusal that has no code.
//!
//! Signatures are verified by the host, which [`OperatorAnchor::judge`] calls
//! with `(hash, pss, spki, message, signature)`.

use std::cell::RefCell;
use std::fmt;
use std::time::Duration;

use js_sys::{Array, Function, Uint8Array};
use pki_types::{
    AlgorithmIdentifier, InvalidSignature, ServerName, SignatureVerificationAlgorithm, UnixTime,
    alg_id,
};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsError, JsValue};

use crate::anchor::{self, ServerAnchor};
use crate::identity::Refusal;
use crate::path;

fn coded(error: &connectrpc::ConnectError) -> String {
    error.message.clone().unwrap_or_default()
}

fn stated(refusal: Refusal, detail: &str) -> String {
    format!("{}: {detail}", refusal.code())
}

/// Refuses a base URL that is not a destination of an operator. The URL is read
/// as written: it starts with `https://` literally.
#[wasm_bindgen]
#[must_use]
pub fn check_operator_url(url: &str) -> Option<String> {
    let parsed = url
        .starts_with("https://")
        .then(|| url.parse::<http::Uri>().ok())
        .flatten();
    let Some(uri) = parsed else {
        return Some(stated(
            Refusal::InsecureAnchoredPeer,
            "an operator reaches a peer over https without userinfo",
        ));
    };
    crate::refuse_operator_url(&uri).map(|error| coded(&error))
}

/// Refuses a server ID that is not one exact SPIFFE ID.
#[wasm_bindgen]
#[must_use]
pub fn check_operator_server_id(server_id: &str) -> Option<String> {
    crate::refuse_operator_id(server_id).map(|error| coded(&error))
}

/// Refuses a resolved address that is never dialed.
#[wasm_bindgen]
#[must_use]
pub fn check_operator_address(address: &str) -> Option<String> {
    anchor::admit_destination(address).err().map(|refusal| {
        stated(
            refusal,
            &format!("{address} is not a destination of an operator"),
        )
    })
}

/// Refuses a request whose header names carry a credential beside
/// `authorization`.
#[wasm_bindgen]
#[must_use]
pub fn check_operator_headers(names: Vec<String>) -> Option<String> {
    let mut headers = http::HeaderMap::new();
    for name in names {
        if let Ok(name) = http::HeaderName::from_bytes(name.as_bytes()) {
            headers.insert(name, http::HeaderValue::from_static(""));
        }
    }
    crate::refuse_beside_operator(&headers, &http::Extensions::new()).map(|error| coded(&error))
}

/// The anchor of an operator, parsed by [`ServerAnchor::from_pem`].
#[wasm_bindgen]
pub struct OperatorAnchor(ServerAnchor);

#[wasm_bindgen]
impl OperatorAnchor {
    /// Parses the PEM bundle that is the only trust of the connection.
    ///
    /// # Errors
    ///
    /// `UNUSABLE_ANCHOR` for a bundle that is no anchor.
    #[wasm_bindgen(constructor)]
    pub fn new(pem: &str) -> Result<OperatorAnchor, JsError> {
        ServerAnchor::from_pem(pem.as_bytes())
            .map(Self)
            .map_err(|error| JsError::new(&coded(&error.into_error())))
    }

    /// The live certificates as PEM, for the host's TLS stack. Read on every
    /// call, so a call under an expired anchor never leaves.
    ///
    /// # Errors
    ///
    /// `UNUSABLE_ANCHOR` when every root has expired.
    pub fn live_pem(&self) -> Result<String, JsError> {
        self.0
            .live_pem(anchor::now_unix())
            .map_err(|error| JsError::new(&coded(&error.into_error())))
    }

    /// Judges the chain a server presented (DER, leaf first) for `host`:
    /// `undefined` admits it. A chain not proven to the anchor is
    /// `PEER_ANCHOR_REFUSED`, one that does not name the peer
    /// `PEER_IDENTITY_REFUSED`.
    #[must_use]
    pub fn judge(
        &self,
        chain: Vec<Uint8Array>,
        host: &str,
        server_id: Option<String>,
        verify: &Function,
    ) -> Option<String> {
        let chain: Vec<Vec<u8>> = chain.iter().map(Uint8Array::to_vec).collect();
        let now = anchor::now_unix();
        let live = match self.0.live_chain(now) {
            Ok(live) => live,
            Err(error) => return Some(coded(&error.into_error())),
        };
        let at = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(now).unwrap_or(0)));
        let _installed = Installed::new(verify.clone());
        if path::prove(&chain, &live, at, ALGORITHMS).is_err() {
            return Some(stated(Refusal::PeerAnchorRefused, path::UNPROVEN));
        }
        let host = host.trim_end_matches('.');
        let name = ServerName::try_from(host).ok();
        let named = path::names_operator_peer(
            &chain,
            &live,
            at,
            ALGORITHMS,
            server_id.as_deref(),
            name.as_ref(),
        );
        (!named).then(|| {
            stated(
                Refusal::PeerIdentityRefused,
                &format!("the server is not the operator's peer {host}"),
            )
        })
    }
}

thread_local! {
    static VERIFY: RefCell<Option<Function>> = const { RefCell::new(None) };
}

/// The host's verifier, installed while one chain is judged.
struct Installed;

impl Installed {
    fn new(verify: Function) -> Self {
        VERIFY.set(Some(verify));
        Self
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        VERIFY.set(None);
    }
}

#[derive(Clone, Copy)]
enum Key {
    Ecdsa,
    Ed25519,
    Rsa,
    RsaPss,
}

/// One row of the signature algorithms the native verifier takes.
struct Hosted {
    key: Key,
    hash: Option<&'static str>,
    public_key: AlgorithmIdentifier,
    signature: AlgorithmIdentifier,
}

impl fmt::Debug for Hosted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hosted")
            .field("hash", &self.hash)
            .finish_non_exhaustive()
    }
}

/// The length of a `RSAPublicKey` of 2048 to 8192 bits, the sizes the native
/// verifier takes.
const RSA_KEY_BYTES: std::ops::RangeInclusive<usize> = 270..=1038;

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = vec![tag];
    match u8::try_from(length) {
        Ok(short) if short < 0x80 => out.push(short),
        _ => {
            let bytes = length.to_be_bytes();
            let used = &bytes[bytes.iter().take_while(|b| **b == 0).count()..];
            out.push(0x80 | u8::try_from(used.len()).unwrap_or_default());
            out.extend_from_slice(used);
        }
    }
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

impl SignatureVerificationAlgorithm for Hosted {
    fn verify_signature(
        &self,
        public_key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        if matches!(self.key, Key::Rsa | Key::RsaPss) && !RSA_KEY_BYTES.contains(&public_key.len())
        {
            return Err(InvalidSignature);
        }
        let spki = der(
            0x30,
            &[
                &der(0x30, &[self.public_key.as_ref()]),
                &der(0x03, &[&[0], public_key]),
            ],
        );
        let arguments = Array::of5(
            &self.hash.map_or(JsValue::NULL, JsValue::from_str),
            &JsValue::from_bool(matches!(self.key, Key::RsaPss)),
            &Uint8Array::from(spki.as_slice()),
            &Uint8Array::from(message),
            &Uint8Array::from(signature),
        );
        let verified = VERIFY.with_borrow(|verify| {
            verify
                .as_ref()
                .and_then(|verify| verify.apply(&JsValue::NULL, &arguments).ok())
                .and_then(|answer| answer.as_bool())
        });
        (verified == Some(true))
            .then_some(())
            .ok_or(InvalidSignature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        self.public_key
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        self.signature
    }
}

macro_rules! hosted {
    ($key:ident, $hash:expr, $public_key:ident, $signature:ident) => {
        &Hosted {
            key: Key::$key,
            hash: $hash,
            public_key: alg_id::$public_key,
            signature: alg_id::$signature,
        }
    };
}

const SHA256: Option<&str> = Some("sha256");
const SHA384: Option<&str> = Some("sha384");
const SHA512: Option<&str> = Some("sha512");

static ALGORITHMS: &[&dyn SignatureVerificationAlgorithm] = &[
    hosted!(Ecdsa, SHA256, ECDSA_P256, ECDSA_SHA256),
    hosted!(Ecdsa, SHA384, ECDSA_P256, ECDSA_SHA384),
    hosted!(Ecdsa, SHA256, ECDSA_P384, ECDSA_SHA256),
    hosted!(Ecdsa, SHA384, ECDSA_P384, ECDSA_SHA384),
    hosted!(Ecdsa, SHA256, ECDSA_P521, ECDSA_SHA256),
    hosted!(Ecdsa, SHA384, ECDSA_P521, ECDSA_SHA384),
    hosted!(Ecdsa, SHA512, ECDSA_P521, ECDSA_SHA512),
    hosted!(Ed25519, None, ED25519, ED25519),
    hosted!(Rsa, SHA256, RSA_ENCRYPTION, RSA_PKCS1_SHA256),
    hosted!(Rsa, SHA384, RSA_ENCRYPTION, RSA_PKCS1_SHA384),
    hosted!(Rsa, SHA512, RSA_ENCRYPTION, RSA_PKCS1_SHA512),
    hosted!(RsaPss, SHA256, RSA_ENCRYPTION, RSA_PSS_SHA256),
    hosted!(RsaPss, SHA384, RSA_ENCRYPTION, RSA_PSS_SHA384),
    hosted!(RsaPss, SHA512, RSA_ENCRYPTION, RSA_PSS_SHA512),
];

#[cfg(test)]
mod tests {
    use pki_types::pem::PemObject as _;
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;

    /// A root valid until 2126.
    const ROOT: &str = "\
-----BEGIN CERTIFICATE-----
MIIBZDCCAQqgAwIBAgIUaekmoYbe6pZzU3OKF89sfEwUEaAwCgYIKoZIzj0EAwIw
DzENMAsGA1UEAwwEcm9vdDAgFw0yNjEyMjcwODM1MjZaGA8yMTI2MTIwMzA4MzUy
NlowDzENMAsGA1UEAwwEcm9vdDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABKLu
p+58Z9yVUFdt1vgOvTeetHPbtPgrbeSXv9aLJ6D+yj8F92aFaMaK9FtvPE+agyHN
zsjdfud7yHWS4qjQDNSjQjBAMB0GA1UdDgQWBBSiDPTaJBjLui43BTXu88ju+wdR
BzAPBgNVHRMBAf8EBTADAQH/MA4GA1UdDwEB/wQEAwICBDAKBggqhkjOPQQDAgNI
ADBFAiEAxCAJdeRh0gYuKMqdFEzdw9a0HBNBLSW602DWDjzgczkCIBSJkECwEOKV
Gkx/kJyypIqbVF28lB/cNjc2wZ+RBqUY
-----END CERTIFICATE-----
";
    /// Its leaf, naming `peer.ns.svc` and [`PEER_ID`].
    const LEAF: &str = "\
-----BEGIN CERTIFICATE-----
MIIBqDCCAU+gAwIBAgIUFCsvMW9dhzJu9fzIZEabtBpwjWAwCgYIKoZIzj0EAwIw
DzENMAsGA1UEAwwEcm9vdDAgFw0yNjEyMjcwODM1MjZaGA8yMTI2MTIwMzA4MzUy
NlowDzENMAsGA1UEAwwEbGVhZjBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABE23
/QPEhlUkQ8kCJhtBXvopS4HAi7lSCsNe2DrbaXI4XP9a1XA5u0l1C0o+00aBbrYI
YnbPsLi1bPVpWDCeM2CjgYYwgYMwCQYDVR0TBAIwADAOBgNVHQ8BAf8EBAMCB4Aw
EwYDVR0lBAwwCgYIKwYBBQUHAwEwMAYDVR0RBCkwJ4ILcGVlci5ucy5zdmOGGHNw
aWZmZTovL3RkL28vQS9zdmMvcGVlcjAfBgNVHSMEGDAWgBSiDPTaJBjLui43BTXu
88ju+wdRBzAKBggqhkjOPQQDAgNHADBEAiAS/kYRIdNHlDSQkPvCg2sB/W/oIcb7
WEWFEnBjmKVGFAIgPWtriNCQvbuDcP5A9OfC/4iIQfPxLK3thjt269V50to=
-----END CERTIFICATE-----
";
    const PEER_ID: &str = "spiffe://td/o/A/svc/peer";
    /// The root's `SubjectPublicKeyInfo`, in hexadecimal.
    const ROOT_SPKI: &str = "3059301306072a8648ce3d020106082a8648ce3d03010703420004a2eea7ee7c67dc9550576dd6f80ebd379eb473dbb4f82b6de497bfd68b27a0feca3f05f7668568c68af45b6f3c4f9a8321cdcec8dd7ee77bc87592e2a8d00cd4";

    fn der_of(pem: &str) -> Vec<u8> {
        let der = pki_types::CertificateDer::from_pem_slice(pem.as_bytes()).expect("PEM");
        der.as_ref().to_vec()
    }

    /// A host verifier that answers `body`, a JavaScript function body.
    fn verifier(body: &str) -> Function {
        Function::new_with_args("hash, pss, spki, message, signature", body)
    }

    /// Admits only a check against the root's key over SHA-256.
    fn root_signature() -> Function {
        verifier(&format!(
            "return hash === 'sha256' && pss === false && message.length > 0 \
             && signature.length > 0 \
             && Array.from(spki, b => b.toString(16).padStart(2, '0')).join('') === '{ROOT_SPKI}';"
        ))
    }

    fn root_anchor() -> OperatorAnchor {
        let Ok(anchor) = OperatorAnchor::new(ROOT) else {
            panic!("the root is an anchor");
        };
        anchor
    }

    fn judged(host: &str, server_id: Option<&str>, verify: &Function) -> Option<String> {
        let chain = vec![Uint8Array::from(der_of(LEAF).as_slice())];
        root_anchor().judge(chain, host, server_id.map(str::to_owned), verify)
    }

    fn assert_refused(answer: Option<String>, refusal: Refusal) {
        let answer = answer.expect("refused");
        assert!(answer.starts_with(refusal.code()), "{answer}");
    }

    #[wasm_bindgen_test]
    fn a_url_that_is_no_operator_destination_is_refused() {
        assert_eq!(check_operator_url("https://peer.ns.svc:8443"), None);
        for url in [
            "http://peer.ns.svc",
            "HTTPS://peer.ns.svc",
            "https://u@peer.ns.svc",
        ] {
            assert_refused(check_operator_url(url), Refusal::InsecureAnchoredPeer);
        }
        assert_refused(
            check_operator_url("https://peer.example.com"),
            Refusal::PeerDestinationRefused,
        );
    }

    #[wasm_bindgen_test]
    fn a_server_id_address_and_header_set_are_judged() {
        assert_eq!(check_operator_server_id(PEER_ID), None);
        assert!(check_operator_server_id("spiffe://td/o/../peer").is_some());
        assert_eq!(check_operator_address("10.0.0.7"), None);
        assert_refused(
            check_operator_address("127.0.0.1"),
            Refusal::PeerDestinationRefused,
        );
        let names = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
        assert_eq!(
            check_operator_headers(names(&["authorization", "accept"])),
            None
        );
        assert!(check_operator_headers(names(&["authorization", "Cookie"])).is_some());
    }

    #[wasm_bindgen_test]
    fn an_anchor_is_parsed_or_refused_by_its_code() {
        let Ok(live) = root_anchor().live_pem() else {
            panic!("the root is live");
        };
        assert_eq!(der_of(&live), der_of(ROOT));
        let Err(refused) = OperatorAnchor::new("no certificate") else {
            panic!("no anchor");
        };
        let message = JsValue::from(refused)
            .unchecked_into::<js_sys::Error>()
            .message();
        let message = String::from(message);
        assert!(
            message.starts_with(Refusal::UnusableAnchor.code()),
            "{message}"
        );
    }

    #[wasm_bindgen_test]
    fn a_server_id_alone_admits_a_chain_where_given_and_the_host_name_where_not() {
        let verify = root_signature();
        assert_eq!(judged("peer.ns.svc.", None, &verify), None);
        assert_eq!(judged("other.ns.svc", Some(PEER_ID), &verify), None);
        for (host, server_id) in [
            ("other.ns.svc", None),
            ("other.ns.svc", Some("spiffe://td/o/A/svc/other")),
            ("peer.ns.svc", Some("spiffe://td/o/A/svc/other")),
        ] {
            assert_refused(
                judged(host, server_id, &verify),
                Refusal::PeerIdentityRefused,
            );
        }
    }

    #[wasm_bindgen_test]
    fn a_chain_the_host_does_not_verify_is_not_anchored() {
        for body in ["return false;", "return 1;", "throw new Error('no');"] {
            assert_refused(
                judged("peer.ns.svc", Some(PEER_ID), &verifier(body)),
                Refusal::PeerAnchorRefused,
            );
        }
    }

    #[wasm_bindgen_test]
    fn the_verifier_is_installed_for_one_judgement_alone() {
        assert_eq!(judged("peer.ns.svc", None, &root_signature()), None);
        assert!(VERIFY.with_borrow(Option::is_none));
    }

    #[wasm_bindgen_test]
    fn an_rsa_key_outside_the_native_sizes_never_reaches_the_host() {
        let _installed = Installed::new(verifier("return true;"));
        let rsa = hosted!(Rsa, SHA256, RSA_ENCRYPTION, RSA_PKCS1_SHA256);
        for (length, admitted) in [(269, false), (270, true), (1038, true), (1039, false)] {
            let answer = rsa.verify_signature(&vec![0; length], b"m", b"s");
            assert_eq!(answer.is_ok(), admitted, "{length}");
        }
    }

    #[wasm_bindgen_test]
    fn a_der_length_takes_the_long_form_from_128_bytes() {
        assert_eq!(der(0x30, &[&[7; 2]]), [0x30, 2, 7, 7]);
        assert_eq!(der(0x30, &[&[0; 127]])[..2], [0x30, 127]);
        assert_eq!(der(0x30, &[&[0; 128]])[..3], [0x30, 0x81, 128]);
        assert_eq!(der(0x30, &[&[0; 270]])[..4], [0x30, 0x82, 1, 14]);
    }
}

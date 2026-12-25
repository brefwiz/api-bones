// SPDX-License-Identifier: MIT
//! The peers a credential declares: the SPIFFE IDs one of which every server
//! the credential is sent to must present.
//!
//! A set names, it never trusts: the root a server's chain is verified against
//! is the one the session's client identity states.

use std::collections::BTreeSet;
use std::sync::Arc;

#[cfg(exchange)]
use api_bones_batch::{CREDENTIAL_HEADERS, HeaderPair};
use api_bones_batch::{CredentialAsk, CredentialFuture, CredentialSource};
#[cfg(exchange)]
use api_bones_transport::identity::PEER_SET_CONFLICT;
use api_bones_transport::identity::PEER_SET_UNANCHORED;
#[cfg(exchange)]
use api_bones_transport::{ClientIdentity, ClientPresentation, PeerPin};
use buffa::Message as _;
use connectrpc::ConnectError;
#[cfg(exchange)]
use http::header::HeaderValue;

use super::refusal::refusal;
use crate::boundary::pb;
use crate::error::sdk_refusal;

const EMPTY: &str = "PEER_SET_EMPTY";
#[cfg(exchange)]
const INVALID: &str = "PEER_SET_INVALID";
const CHANGED: &str = "PEER_SET_CHANGED";

/// A credential source read through: a read that finds another peer set than
/// the one declared when the env was made answers no credential.
pub(crate) struct Pinned<C> {
    inner: C,
    declared: Option<Arc<BTreeSet<String>>>,
}

impl<C: CredentialSource> Pinned<C> {
    pub(crate) fn new(inner: C) -> Self {
        let declared = inner.peers().map(Arc::new);
        Self { inner, declared }
    }

    /// `inner` read for an env that already holds the set `kept`: a source
    /// declaring a set must declare that one.
    pub(crate) fn under(inner: C, kept: Option<Arc<BTreeSet<String>>>) -> Self {
        let declared = inner.peers().and(kept);
        Self { inner, declared }
    }

    /// The set the source declared when the env was made.
    pub(crate) fn declared(&self) -> Option<Arc<BTreeSet<String>>> {
        self.declared.clone()
    }
}

impl<C: CredentialSource> CredentialSource for Pinned<C> {
    fn current(&self, ask: CredentialAsk) -> CredentialFuture<'_> {
        Box::pin(async move {
            let credential = self.inner.current(ask).await?;
            if self.inner.peers().as_ref() == self.declared.as_deref() {
                Ok(credential)
            } else {
                Err(refusal(
                    CHANGED,
                    sdk_refusal("the credential names other peers than when the session opened"),
                ))
            }
        })
    }

    fn peers(&self) -> Option<BTreeSet<String>> {
        self.inner.peers()
    }

    fn refuses_credential(&self, error: &ConnectError) -> bool {
        self.inner.refuses_credential(error)
    }
}

fn invalid(code: &str, message: String) -> ConnectError {
    refusal(code, ConnectError::invalid_argument(message))
}

/// Refuses a declared set that names nobody, or names something that is not
/// `spiffe://<trust domain>/<path>`.
fn check(declared: &BTreeSet<String>) -> Result<(), ConnectError> {
    if declared.is_empty() {
        return Err(invalid(
            EMPTY,
            "the credential names an empty peer set".to_owned(),
        ));
    }
    // A browser build refuses every declared set, so it reads no ID of one.
    #[cfg(exchange)]
    if let Some(id) = declared.iter().find(|id| !ClientIdentity::names_peer(id)) {
        return Err(invalid(
            INVALID,
            format!("the credential's peer {id:?} is not a SPIFFE ID"),
        ));
    }
    Ok(())
}

/// Whether the transport of this target can root a set no client identity
/// states a root for: on `wasm32` the Node host's workload identity can, and
/// the transport refuses where it cannot. Natively nothing can.
const TRANSPORT_ROOTS: bool = cfg!(all(target_arch = "wasm32", exchange));

/// Refuses a declared set that is unusable, or that nothing can state a trust
/// root for. A credential that declares none is not refused.
pub(crate) fn anchored(
    declared: Option<&BTreeSet<String>>,
    identity_stated: bool,
) -> Result<(), ConnectError> {
    rooted(declared, identity_stated, TRANSPORT_ROOTS)
}

fn rooted(
    declared: Option<&BTreeSet<String>>,
    identity_stated: bool,
    transport_roots: bool,
) -> Result<(), ConnectError> {
    let Some(declared) = declared else {
        return Ok(());
    };
    check(declared)?;
    if identity_stated || transport_roots {
        return Ok(());
    }
    Err(unanchored(
        "the credential names its peers and the session holds no trust root to verify them",
    ))
}

/// The refusal of a set nothing can verify.
pub(crate) fn unanchored(message: &str) -> ConnectError {
    refusal(
        PEER_SET_UNANCHORED,
        ConnectError::failed_precondition(message),
    )
}

/// The pin a send of a credential that declares `declared` carries, so the
/// transport verifies the server against the set or refuses the request. It
/// carries the `authorization` and the relayed credential the credential wrote
/// in `written`, the only ones the send puts on the wire.
///
/// # Errors
/// `failed_precondition` when the credential relays two credentials, one
/// without an `authorization` of its own, or one no header can carry.
#[cfg(exchange)]
pub(crate) fn carried(
    declared: Option<&Arc<BTreeSet<String>>>,
    written: &[HeaderPair],
) -> Result<Option<PeerPin>, ConnectError> {
    let Some(set) = declared else {
        return Ok(None);
    };
    let [own, relay] = CREDENTIAL_HEADERS;
    let values = |header: &'static str| {
        written
            .iter()
            .filter(move |(name, _)| name.eq_ignore_ascii_case(header))
            .map(|(_, value)| value)
    };
    let authorization = values(own).next();
    let mut relays = values(relay);
    let relayed = relays.next();
    if relays.next().is_some() {
        return Err(sdk_refusal("the credential relays two credentials"));
    }
    if relayed.is_some() && authorization.is_none() {
        return Err(sdk_refusal(
            "the credential relays a credential beside no authorization of its own",
        ));
    }
    // A send without its relayed credential would act on the workload's own
    // authority, so a relay is never dropped.
    let held = |value: &Vec<u8>| HeaderValue::from_bytes(value).ok();
    let unholdable = || sdk_refusal("the relayed credential cannot be sent in a header");
    let authorization = authorization.and_then(held);
    let relayed = relayed
        .map(|value| held(value).ok_or_else(unholdable))
        .transpose()?;
    let set = Arc::clone(set);
    match (authorization, relayed) {
        (Some(authorization), Some(relayed)) => PeerPin::relaying(set, authorization, relayed),
        (Some(authorization), None) => PeerPin::carrying(set, authorization),
        (None, Some(_)) => return Err(unholdable()),
        (None, None) => PeerPin::new(set),
    }
    .map(Some)
    .map_err(api_bones_transport::ClientIdentityError::into_error)
}

/// Refuses to pin `server_id` when the credential declares peers it is not
/// one of.
#[cfg(exchange)]
pub(crate) fn admits(
    declared: Option<&BTreeSet<String>>,
    server_id: &str,
) -> Result<(), ConnectError> {
    let Some(declared) = declared else {
        return Ok(());
    };
    check(declared)?;
    if declared.contains(server_id) {
        return Ok(());
    }
    Err(invalid(
        PEER_SET_CONFLICT,
        "the server id is not one of the peers the credential names".to_owned(),
    ))
}

/// `presentation` for a server that presents one of `declared`. An identity
/// that expects peers of its own must expect exactly these.
#[cfg(exchange)]
pub(crate) fn pin(
    declared: Option<&BTreeSet<String>>,
    presentation: Result<ClientPresentation, ConnectError>,
) -> Result<ClientPresentation, ConnectError> {
    let Some(declared) = declared else {
        return presentation;
    };
    check(declared)?;
    let presentation = presentation?;
    let expected = presentation.identity().peers();
    if !expected.is_empty() && **expected != *declared {
        return Err(invalid(
            PEER_SET_CONFLICT,
            "the client identity expects other peers than the credential names".to_owned(),
        ));
    }
    let ids: Vec<&str> = declared.iter().map(String::as_str).collect();
    let identity = presentation
        .identity()
        .clone()
        .expecting_peers(&ids)
        .map_err(api_bones_transport::ClientIdentityError::into_error)?;
    Ok(presentation.with_identity(&identity))
}

/// The `bones.sdk.v1.CredentialPeers` bytes of what a credential declares.
pub(crate) fn encode(declared: Option<BTreeSet<String>>) -> Vec<u8> {
    pb::CredentialPeers {
        declared: declared.is_some(),
        spiffe_ids: declared.into_iter().flatten().collect(),
        ..pb::CredentialPeers::default()
    }
    .encode_to_vec()
}

/// What `bytes` declare. Bytes that are no `CredentialPeers`, carry an unknown
/// field, or list IDs without declaring a set answer a set no check admits, so
/// the env is refused and never left unpinned.
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
pub(crate) fn decode(bytes: &[u8]) -> Option<BTreeSet<String>> {
    let unusable = || Some(BTreeSet::from([String::new()]));
    let Ok(peers) = buffa::DecodeOptions::new()
        .with_unknown_field_limit(0)
        .decode_from_slice::<pb::CredentialPeers>(bytes)
    else {
        return unusable();
    };
    match (peers.declared, peers.spiffe_ids.is_empty()) {
        (true, _) => Some(peers.spiffe_ids.into_iter().collect()),
        (false, true) => None,
        (false, false) => unusable(),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests {
    use std::sync::Mutex;

    use api_bones_batch::{Anonymous, Credential};

    use super::*;
    use crate::call::CallEnv;
    use crate::error::{Error, is_sdk_refusal};

    const A: &str = "spiffe://prod/svc/a";
    const B: &str = "spiffe://prod/svc/b";
    const SERVER: &str = "https://widgets.example";

    /// A client identity expecting `peers`, over a trust root made for it.
    pub(crate) fn presentation(peers: &[&str]) -> ClientPresentation {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
        let issued = |ca: bool| {
            let key = KeyPair::generate().expect("key");
            let mut params =
                CertificateParams::new(vec!["client.test".to_owned()]).expect("params");
            if ca {
                params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            }
            let certificate = params.self_signed(&key).expect("certificate");
            (certificate.pem(), key.serialize_pem())
        };
        let (trust, _) = issued(true);
        let (chain, key) = issued(false);
        ClientPresentation::from_pem(trust.as_bytes(), chain.as_bytes(), key.into_bytes(), peers)
            .expect("usable")
    }

    fn held(ids: &[&str]) -> Held {
        Held(Arc::new(Mutex::new(Some(set(ids)))))
    }

    fn set(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|&id| id.to_owned()).collect()
    }

    struct Held(Arc<Mutex<Option<BTreeSet<String>>>>);

    impl CredentialSource for Held {
        fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
            Box::pin(std::future::ready(Ok(Credential::default())))
        }

        fn peers(&self) -> Option<BTreeSet<String>> {
            self.0.lock().expect("peers").clone()
        }
    }

    #[tokio::test]
    async fn a_replacing_source_is_held_to_the_peers_of_the_env() {
        let reads = async |env: CallEnv| env.credentials.current(CredentialAsk::default()).await;
        let declared = CallEnv::new(held(&[A]));
        let silent = || |_: CredentialAsk| std::future::ready(Ok(Credential::default()));
        for env in [
            declared.clone().with_credentials(held(&[A])),
            declared.clone().with_credentials(silent()),
        ] {
            assert_eq!(env.peers.as_deref(), Some(&set(&[A])));
            assert!(reads(env).await.is_ok());
        }
        for env in [
            declared.with_credentials(held(&[B])),
            CallEnv::new(silent()).with_credentials(held(&[A])),
        ] {
            let refused = reads(env).await.expect_err("refused");
            assert_eq!(Error::from(refused).code, CHANGED);
        }
    }

    #[test]
    fn a_source_that_declares_nothing_has_no_peers() {
        assert_eq!(Anonymous.peers(), None);
        let closure = |_: CredentialAsk| std::future::ready(Ok(Credential::default()));
        assert_eq!(closure.peers(), None);
    }

    #[test]
    fn the_bytes_decode_to_what_was_declared() {
        for declared in [None, Some(set(&[])), Some(set(&[A]))] {
            assert_eq!(decode(&encode(declared.clone())), declared);
        }
    }

    #[test]
    fn bytes_that_are_not_a_declaration_decode_to_a_refused_set() {
        let undeclared = pb::CredentialPeers {
            spiffe_ids: vec![A.to_owned()],
            ..pb::CredentialPeers::default()
        }
        .encode_to_vec();
        let mut unknown = encode(Some(set(&[A])));
        unknown.extend_from_slice(&[0x18, 0x01]);
        for bytes in [undeclared, unknown, vec![0xff, 0xff]] {
            let declared = decode(&bytes).expect("never unpinned");
            let refused = Error::from(check(&declared).expect_err("refused"));
            assert_eq!(refused.code, INVALID);
        }
    }

    #[test]
    fn an_unusable_or_unanchored_set_is_refused() {
        let code = |declared: &[&str], identity| {
            anchored(Some(&set(declared)), identity).map_err(|error| Error::from(error).code)
        };
        assert_eq!(code(&[], true), Err(EMPTY.to_owned()));
        for id in ["", "https://prod/a", "spiffe://prod", "spiffe://prod/"] {
            assert_eq!(code(&[A, id], true), Err(INVALID.to_owned()), "{id}");
        }
        assert_eq!(code(&[A], false), Err(PEER_SET_UNANCHORED.to_owned()));
        assert_eq!(code(&[A], true), Ok(()));
        assert!(anchored(None, false).is_ok());
    }

    #[tokio::test]
    async fn a_set_that_changed_refuses_the_read() {
        let held = Arc::new(Mutex::new(Some(set(&[A]))));
        let pinned = Pinned::new(Held(Arc::clone(&held)));
        assert!(pinned.current(CredentialAsk::default()).await.is_ok());
        for changed in [None, Some(set(&["spiffe://prod/svc/b"]))] {
            *held.lock().expect("peers") = changed;
            let error = pinned
                .current(CredentialAsk::default())
                .await
                .expect_err("refused");
            assert!(is_sdk_refusal(&error), "{error:?}");
            assert_eq!(Error::from(error).code, CHANGED);
        }
    }

    #[test]
    fn a_client_identity_must_expect_the_declared_set_or_none() {
        let pinned = |declared: &[&str], expected: &[&str]| {
            pin(Some(&set(declared)), Ok(presentation(expected)))
                .map(|presentation| (**presentation.identity().peers()).clone())
                .map_err(|error| Error::from(error).code)
        };
        assert_eq!(pinned(&[A], &[]), Ok(set(&[A])));
        assert_eq!(pinned(&[A, B], &[B, A]), Ok(set(&[A, B])));
        let conflicts: [(&[&str], &[&str]); 3] = [(&[A], &[B]), (&[A, B], &[A]), (&[A], &[A, B])];
        for (declared, expected) in conflicts {
            assert_eq!(
                pinned(declared, expected),
                Err(PEER_SET_CONFLICT.to_owned()),
                "{declared:?} {expected:?}"
            );
        }
        let own = pin(None, Ok(presentation(&[B]))).expect("nothing declared");
        assert_eq!(**own.identity().peers(), set(&[B]));
    }

    #[test]
    fn an_unusable_set_is_refused_before_the_identity_is_read() {
        let unusable = || Err(ConnectError::invalid_argument("unusable"));
        for (declared, code) in [(set(&[]), EMPTY), (set(&["prod/a"]), INVALID)] {
            let error = pin(Some(&declared), unusable()).expect_err("refused");
            assert_eq!(Error::from(error).code, code);
        }
    }

    #[test]
    fn only_a_transport_that_can_root_a_set_takes_it_without_a_stated_identity() {
        let code = |transport_roots| {
            rooted(Some(&set(&[A])), false, transport_roots)
                .map_err(|error| Error::from(error).code)
        };
        assert_eq!(code(true), Ok(()));
        assert_eq!(code(false), Err(PEER_SET_UNANCHORED.to_owned()));
        let unusable = rooted(Some(&set(&[])), false, true).expect_err("empty");
        assert_eq!(Error::from(unusable).code, EMPTY);
    }

    #[test]
    fn trusting_holds_the_declared_set_and_the_policy_together() {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
        let key = KeyPair::generate().expect("key");
        let mut params = CertificateParams::new(Vec::new()).expect("params");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let authority = params.self_signed(&key).expect("certificate").pem();
        let accepted = PeerPin::new(Arc::new(set(&[B]))).expect("SPIFFE IDs");
        let policy: Arc<dyn api_bones_transport::PeerPolicy> = Arc::new(accepted);

        let env = CallEnv::new(held(&[A]))
            .presenting(presentation(&[]))
            .trusting(&authority, Arc::clone(&policy))
            .expect("trusted");
        let presented = env.admitted().expect("admitted").expect("presented");
        // Neither constraint replaces or widens the other.
        assert_eq!(**presented.identity().peers(), set(&[A]));
        assert!(Arc::ptr_eq(presented.policy().expect("policed"), &policy));

        let renewed = presented.with_identity(presentation(&[B]).identity());
        assert!(Arc::ptr_eq(renewed.policy().expect("policed"), &policy));
        assert_eq!(**renewed.identity().peers(), set(&[B]));
    }

    #[test]
    fn a_send_is_pinned_to_the_declared_set_alone() {
        assert_eq!(carried(None, &[]).expect("nothing declared"), None);
        let declared = Arc::new(set(&[A, B]));
        let pin = carried(Some(&declared), &[])
            .expect("usable")
            .expect("pinned");
        assert_eq!(**pin.ids(), *declared);
        assert!(carried(Some(&Arc::new(set(&["prod/a"]))), &[]).is_err());
    }

    #[test]
    fn a_relayed_credential_is_pinned_only_beside_one_authorization() {
        let pair = |name: &str| (name.to_owned(), b"not-a-token".to_vec());
        let own = pair("Authorization");
        let relay = pair("Brefwiz-Relayed-Credential");
        let declared = Arc::new(set(&[A]));
        let pinned = |written: &[HeaderPair]| carried(Some(&declared), written);
        assert!(pinned(&[own.clone(), relay.clone()]).is_ok());
        for written in [
            vec![relay.clone()],
            vec![own.clone(), relay.clone(), relay.clone()],
        ] {
            let refused = pinned(&written).expect_err("refused");
            assert!(is_sdk_refusal(&refused), "{refused:?}");
        }
        let malformed = |name: &str| (name.to_owned(), b"not\na-token".to_vec());
        for written in [
            vec![own.clone(), malformed("brefwiz-relayed-credential")],
            vec![malformed("authorization"), relay.clone()],
        ] {
            let refused = pinned(&written).expect_err("refused");
            assert!(is_sdk_refusal(&refused), "{refused:?}");
        }
        assert_eq!(carried(None, &[relay]).expect("nothing declared"), None);
    }

    #[test]
    fn the_session_states_the_root_of_a_declared_set() {
        let refused = CallEnv::new(held(&[A]))
            .at(SERVER)
            .map(drop)
            .expect_err("no root");
        assert_eq!(refused.code, PEER_SET_UNANCHORED);
        let (_, env) = CallEnv::new(held(&[A]))
            .presenting(presentation(&[]))
            .at(SERVER)
            .expect("anchored by the client identity");
        let presented = env.admitted().expect("admitted").expect("presented");
        assert_eq!(**presented.identity().peers(), set(&[A]));
        let conflicting = CallEnv::new(held(&[A])).presenting(presentation(&[B]));
        let refused = conflicting.at(SERVER).map(drop).expect_err("conflict");
        assert_eq!(refused.code, PEER_SET_CONFLICT);
    }
}

// SPDX-License-Identifier: MIT
//! The env a browser host describes. The bytes a host answers are read by
//! `crate::boundary::credential_read`, the one place the answer's wire form
//! is decoded.
//!
//! The host is a plain object: `credential(refresh, signal)` answers the
//! caller's credential as the bytes of a `bones.sdk.v1.CredentialAnswer`
//! (through a promise or not), `anonymous` says the caller presents none,
//! `unauthenticated()` is told when a server refuses the caller, and
//! `start(bytes)` / `end(bytes)` receive the call's spans. `durableStore` and
//! `tabStore` are the host's key/value stores (`getItem`, `setItem`,
//! `removeItem`), `channel(name)` opens its broadcast channel and
//! `onResume(listener)` subscribes to its resume events, each `null` or absent
//! where it has none. `cookieJar` (`load()`, `store(bytes)`) holds the bytes
//! of a browser session for a host that is not a browser. `clientIdentity`
//! (`chainPem`, `keyPem`, `trustPem`, all text, optionally `peerSpiffeIds`, an
//! array of text, and no other member) is the certificate such a host calls
//! with, the closed CA set of the server it is presented to and the SPIFFE IDs
//! one of which that server must present. A `clientIdentity` with an own
//! `serverSpiffeId` is a server trust instead (`trustPem`, `serverSpiffeId`,
//! both text, and no other member): the closed CA set and SPIFFE ID of the one
//! server a Node host holding no certificate calls, with its own
//! `authorization`; it is refused beside `cookieJar`.
//!
//! An interface a Layer 2 declares for its host to implement is asked through
//! `HostInterface`. A method declared to return `bool` reads every answer that
//! is not the boolean `true` as a no; one declared to return
//! `Result<bool, HostUnavailable>` reads every answer that is not a boolean as
//! a host that cannot answer. A returned rejection is swallowed, never read.
//! One declared to return `HostBytes<'_>` passes its host an `AbortSignal`
//! last and accepts a `Uint8Array`, returned or resolved; every other answer
//! is a host that cannot answer, and nothing of it is read. One declared to
//! return `HostMessage<'_, M>` is asked the same way for the encoding of `M`,
//! which the generated wrapper makes of the object the host answers.

/// The host's credential answer is not usable: it is not a function, not
/// bytes, or ends before it names an answer. The call fails closed with
/// nothing sent as an unknown caller.
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
pub(crate) fn unreadable(why: &str) -> connectrpc::ConnectError {
    crate::error::sdk_refusal(format!("the host's credential {why}"))
}

// The host's `credential()` threw or rejected: the source could not answer.
// The call fails closed with nothing sent.
#[doc(hidden)]
pub use api_bones_batch::unanswered;

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
pub use browser::HostInterface;

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
mod browser {
    #[cfg(exchange)]
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use api_bones_batch::{CredentialAsk, CredentialFuture, CredentialSource};
    use api_bones_page::RevisionCache;
    #[cfg(exchange)]
    use api_bones_transport::{ClientPresentation, ServerTrust};
    use connectrpc::ConnectError;
    use js_sys::{Array, ArrayBuffer, Function, Promise, Reflect, Uint8Array};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast as _, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::AbortController;

    use super::{unanswered, unreadable};
    use crate::boundary::credential_read;
    #[cfg(exchange)]
    use crate::call::Restated;
    #[cfg(exchange)]
    use crate::call::jar::JarCell;
    use crate::call::stamp::ClientStamp;
    use crate::call::web_signals::WebSignals;
    use crate::call::{CallEnv, HostStore, Notify, StoreFault, StoreScope};
    use crate::error::HostUnavailable;
    use crate::span::JsSink;
    use crate::{HostBytes, HostMessage};

    /// The host member that holds the store of each scope.
    const STORES: [(StoreScope, &str); 2] = [
        (StoreScope::Durable, "durableStore"),
        (StoreScope::Tab, "tabStore"),
    ];

    /// The member `name` of `host` when it is a function.
    fn function(host: &JsValue, name: &str) -> Option<Function> {
        Reflect::get(host, &JsValue::from_str(name))
            .ok()?
            .dyn_into::<Function>()
            .ok()
    }

    thread_local! {
        /// A callback that discards the settlement it is given.
        static IGNORE: Closure<dyn Fn(JsValue)> = Closure::new(|_: JsValue| {});
    }

    /// Handles a thenable no caller awaits, so its rejection is not reported
    /// as unhandled. Neither the value nor the reason is read.
    fn ignore_rejection(answer: &JsValue) {
        if let Some(then) = function(answer, "then") {
            IGNORE.with(|ignore| {
                let _ = then.call2(answer, ignore.as_ref(), ignore.as_ref());
            });
        }
    }

    /// A host object that implements an interface the Layer 2 declares. Its
    /// methods answer a boolean, asked synchronously, or bytes, which may
    /// come later; the host may refuse and can never grant by accident.
    pub struct HostInterface {
        host: JsValue,
    }

    impl HostInterface {
        /// The interface the object `host` implements. Nothing is read from
        /// it until a method is asked.
        #[must_use]
        pub fn new(host: JsValue) -> Self {
            Self { host }
        }

        /// The boolean the host's `method` returns for `args`, `None` when
        /// there is none.
        fn boolean(&self, method: &str, args: &[JsValue]) -> Option<bool> {
            if !self.host.is_object() {
                return None;
            }
            let ask = function(&self.host, method)?;
            let answer = ask
                .apply(&self.host, &args.iter().collect::<Array>())
                .ok()?;
            let boolean = answer.as_bool();
            if boolean.is_none() {
                ignore_rejection(&answer);
            }
            boolean
        }

        /// What the host's `method` answers `args`: `true` only when it
        /// returns the boolean `true`. A host that is not an object, a member
        /// that is absent, unreadable or not a function, a call that throws
        /// and an answer of any other type are all `false`. A promise is such
        /// an answer: nothing is awaited, and its rejection is swallowed.
        #[must_use]
        pub fn ask_bool(&self, method: &str, args: &[JsValue]) -> bool {
            self.boolean(method, args).unwrap_or(false)
        }

        /// The boolean the host's `method` returns for `args`.
        ///
        /// # Errors
        ///
        /// [`HostUnavailable`] in every case [`HostInterface::ask_bool`]
        /// answers `false` without the host having returned `false`. What
        /// was thrown or rejected is never read.
        pub fn try_ask_bool(
            &self,
            method: &str,
            args: &[JsValue],
        ) -> Result<bool, HostUnavailable> {
            self.boolean(method, args).ok_or(HostUnavailable)
        }

        /// The bytes the host's `method` answers `args` followed by an
        /// `AbortSignal`: a `Uint8Array`, returned or resolved. The host is
        /// asked when the future is first polled. The signal is aborted when
        /// the future is dropped before it settled, never after.
        ///
        /// # Errors
        ///
        /// [`HostUnavailable`] when the host is not an object, the member is
        /// absent, unreadable or not a function, the call throws, the promise
        /// rejects, or the answer is anything but a `Uint8Array`. What was
        /// thrown, rejected or answered instead is never read.
        #[must_use]
        pub fn ask_bytes(&self, method: &str, args: &[JsValue]) -> HostBytes<'_> {
            let method = method.to_owned();
            let args = args.iter().collect::<Array>();
            Box::pin(async move {
                if !self.host.is_object() {
                    return Err(HostUnavailable);
                }
                let ask = function(&self.host, &method).ok_or(HostUnavailable)?;
                let signal = ReadSignal::new().map_err(|_| HostUnavailable)?;
                args.push(&signal.signal());
                let answer = match ask.apply(&self.host, &args) {
                    Ok(answer) => JsFuture::from(Promise::resolve(&answer)).await,
                    Err(thrown) => Err(thrown),
                };
                signal.settled();
                answer
                    .ok()
                    // A value that only inherits from `Uint8Array.prototype`
                    // is not a view and would throw on being copied.
                    .filter(|answer| ArrayBuffer::is_view(answer))
                    .and_then(|answer| answer.dyn_into::<Uint8Array>().ok())
                    .map(|bytes| bytes.to_vec())
                    .ok_or(HostUnavailable)
            })
        }

        /// The message the host's `method` answers `args`, asked as
        /// [`HostInterface::ask_bytes`] does.
        ///
        /// # Errors
        ///
        /// [`HostUnavailable`] in every case [`HostInterface::ask_bytes`]
        /// gives it, and when the bytes are not an `M`.
        #[must_use]
        pub fn ask_message<M: buffa::Message + Default + 'static>(
            &self,
            method: &str,
            args: &[JsValue],
        ) -> HostMessage<'_, M> {
            let bytes = self.ask_bytes(method, args);
            Box::pin(async move {
                crate::__private::decode_strict::<M>(&bytes.await?).map_err(|_| HostUnavailable)
            })
        }
    }

    thread_local! {
        /// The revision cache of this wasm instance, shared by every env. It
        /// holds one slot per caller identity, so envs of different callers
        /// never invalidate each other, and a refusal seen through one client
        /// clears what another client of the same caller filled.
        static REVISIONS: RevisionCache = RevisionCache::default();
    }

    /// Releases every chain of this instance's revision cache, so a scenario
    /// starts from none. The test lane of the TypeScript SDK calls it between
    /// scenarios; it exists only with the feature `testkit`.
    #[cfg(feature = "testkit")]
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = "__testkit_clear_revisions")]
    pub fn testkit_clear_revisions() {
        REVISIONS.with(RevisionCache::clear);
    }

    /// The signal a read of the host runs under: aborted when the read is
    /// dropped before it settled, so a call that is abandoned or out of
    /// budget does not leave the host's work running.
    struct ReadSignal(Option<AbortController>);

    impl ReadSignal {
        fn new() -> Result<Self, wasm_bindgen::JsValue> {
            AbortController::new().map(|controller| Self(Some(controller)))
        }

        fn signal(&self) -> JsValue {
            self.0
                .as_ref()
                .map_or(JsValue::UNDEFINED, |controller| controller.signal().into())
        }

        fn settled(mut self) {
            self.0 = None;
        }
    }

    impl Drop for ReadSignal {
        fn drop(&mut self) {
            if let Some(controller) = self.0.take() {
                controller.abort();
            }
        }
    }

    /// The credential of a host, asked on every read. The host answers its
    /// credential every time and keeps no state the core relies on.
    struct HostCredential {
        host: JsValue,
        /// The host's `credential`, looked up once.
        read: Option<Function>,
    }

    impl HostCredential {
        fn new(host: JsValue) -> Self {
            Self {
                read: function(&host, "credential"),
                host,
            }
        }

        /// The bytes of the host's answer, once its promise settled.
        async fn answer(&self, ask: CredentialAsk) -> Result<Vec<u8>, connectrpc::ConnectError> {
            let read = self
                .read
                .as_ref()
                .ok_or_else(|| unreadable("is not a function"))?;
            let signal = ReadSignal::new().map_err(|_| unanswered())?;
            let promise = read
                .call2(
                    &self.host,
                    &JsValue::from_bool(ask.refresh),
                    &signal.signal(),
                )
                .map_err(|_| unanswered())?;
            let answer = JsFuture::from(Promise::resolve(&promise))
                .await
                .map_err(|_| unanswered())?;
            signal.settled();
            answer
                .dyn_into::<Uint8Array>()
                .map(|bytes| bytes.to_vec())
                .map_err(|_| unreadable("is not bytes"))
        }
    }

    impl CredentialSource for HostCredential {
        fn current(&self, ask: CredentialAsk) -> CredentialFuture<'_> {
            Box::pin(async move { credential_read(&self.answer(ask).await?) })
        }

        /// What the host's `credentialPeers()` answers; a host without the
        /// member declares nothing. One that throws or answers no bytes is
        /// refused, never left unpinned.
        fn peers(&self) -> Option<BTreeSet<String>> {
            let declare = function(&self.host, "credentialPeers")?;
            let bytes = declare
                .call0(&self.host)
                .ok()
                .and_then(|answer| answer.dyn_into::<Uint8Array>().ok())
                .map_or_else(|| vec![0xff], |answer| answer.to_vec());
            crate::call::peers::decode(&bytes)
        }
    }

    /// A key/value store object of the host. A method that is missing or
    /// throws, and an item that is neither a string nor absent, are a fault.
    struct WebStore(JsValue);

    impl WebStore {
        /// The store in the member `name` of `host`; `None` when the member is
        /// not an object or reading it throws.
        fn of(host: &JsValue, name: &str) -> Option<Self> {
            Reflect::get(host, &JsValue::from_str(name))
                .ok()
                .filter(JsValue::is_object)
                .map(Self)
        }

        /// The method `name` of the store.
        fn method(&self, name: &str) -> Result<Function, StoreFault> {
            function(&self.0, name).ok_or(StoreFault)
        }
    }

    impl HostStore for WebStore {
        fn get(&self, key: &str) -> Result<Option<String>, StoreFault> {
            let item = self
                .method("getItem")?
                .call1(&self.0, &JsValue::from_str(key))
                .map_err(|_| StoreFault)?;
            if item.is_null() || item.is_undefined() {
                return Ok(None);
            }
            item.as_string().map(Some).ok_or(StoreFault)
        }

        fn put(&self, key: &str, value: &str) -> Result<(), StoreFault> {
            self.method("setItem")?
                .call2(&self.0, &JsValue::from_str(key), &JsValue::from_str(value))
                .map(drop)
                .map_err(|_| StoreFault)
        }

        fn remove(&self, key: &str) -> Result<(), StoreFault> {
            self.method("removeItem")?
                .call1(&self.0, &JsValue::from_str(key))
                .map(drop)
                .map_err(|_| StoreFault)
        }
    }

    /// The `cookieJar` object of the host: bytes it keeps and never reads.
    #[cfg(exchange)]
    struct WebJar(JsValue);

    #[cfg(exchange)]
    impl JarCell for WebJar {
        fn load(&self) -> Option<Vec<u8>> {
            function(&self.0, "load")?
                .call0(&self.0)
                .ok()?
                .dyn_into::<Uint8Array>()
                .ok()
                .map(|bytes| bytes.to_vec())
        }

        fn store(&self, bytes: &[u8]) {
            if let Some(store) = function(&self.0, "store") {
                let _ = store.call1(&self.0, &Uint8Array::from(bytes));
            }
        }
    }

    /// The members a `clientIdentity` may state. A member outside them is
    /// refused, so a misspelled pin never leaves a server unpinned.
    #[cfg(exchange)]
    const IDENTITY_MEMBERS: [&str; 4] = ["chainPem", "keyPem", "trustPem", "peerSpiffeIds"];

    /// The `clientIdentity` object of the host as a presentation; `None`
    /// when the host states none. A stated identity that is not usable is the
    /// refusal of the env, never an env without one.
    #[cfg(exchange)]
    fn client_identity(host: &JsValue) -> Option<Result<ClientPresentation, ConnectError>> {
        let unusable = || {
            ConnectError::invalid_argument(
                "the host's clientIdentity must hold chainPem, keyPem and trustPem as text and optionally peerSpiffeIds as an array of text, and nothing else",
            )
        };
        let held = match Reflect::get(host, &JsValue::from_str("clientIdentity")) {
            Ok(held) if held.is_undefined() || held.is_null() => return None,
            Ok(held) if states_server_trust(&held) => return None,
            held => held,
        };
        let stated = || {
            let held = held.map_err(|_| unusable())?;
            let known = |key: JsValue| {
                key.as_string()
                    .is_some_and(|key| IDENTITY_MEMBERS.contains(&key.as_str()))
            };
            if !Reflect::own_keys(&held)
                .map_err(|_| unusable())?
                .iter()
                .all(known)
            {
                return Err(unusable());
            }
            let member =
                |name| Reflect::get(&held, &JsValue::from_str(name)).map_err(|_| unusable());
            let text = |name| member(name)?.as_string().ok_or_else(unusable);
            let peers = member("peerSpiffeIds")?;
            let peers = if peers.is_undefined() || peers.is_null() {
                Vec::new()
            } else {
                let listed = peers.dyn_into::<Array>().map_err(|_| unusable())?;
                (0..listed.length())
                    .map(|index| {
                        Reflect::get_u32(&listed, index)
                            .ok()
                            .and_then(|peer| peer.as_string())
                            .ok_or_else(unusable)
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };
            let peers: Vec<&str> = peers.iter().map(String::as_str).collect();
            ClientPresentation::from_pem(
                text("trustPem")?.as_bytes(),
                text("chainPem")?.as_bytes(),
                text("keyPem")?.into_bytes(),
                &peers,
            )
        };
        Some(stated())
    }

    /// Whether the `clientIdentity` object is a server trust: it has an own
    /// `serverSpiffeId`.
    #[cfg(exchange)]
    fn states_server_trust(held: &JsValue) -> bool {
        Reflect::own_keys(held).is_ok_and(|keys| {
            keys.iter()
                .any(|key| key.as_string().as_deref() == Some("serverSpiffeId"))
        })
    }

    /// The members a server trust may state.
    #[cfg(exchange)]
    const TRUST_MEMBERS: [&str; 2] = ["trustPem", "serverSpiffeId"];

    /// How many server trusts an instance keeps for the envs made later.
    #[cfg(exchange)]
    const TRUSTS_KEPT: usize = 8;

    /// A server trust beside what it was stated as: `trustPem` and
    /// `serverSpiffeId`.
    #[cfg(exchange)]
    type KeptTrust = ((String, String), Arc<ServerTrust>);

    #[cfg(exchange)]
    thread_local! {
        /// The server trusts stated last. A new `ServerTrust` opens its own
        /// connections, so every client of a session stating the same pair
        /// holds the one made for it.
        static TRUSTS: RefCell<Vec<KeptTrust>> = const { RefCell::new(Vec::new()) };
    }

    /// The trust of `stated`, made again only for a pair none is kept for.
    #[cfg(exchange)]
    fn kept_trust(stated: (String, String)) -> Result<Arc<ServerTrust>, ConnectError> {
        TRUSTS.with_borrow_mut(|kept| {
            if let Some((_, trust)) = kept.iter().find(|(pair, _)| *pair == stated) {
                return Ok(Arc::clone(trust));
            }
            let trust = Arc::new(ServerTrust::from_pem(stated.0.as_bytes(), &stated.1)?);
            if kept.len() == TRUSTS_KEPT {
                kept.remove(0);
            }
            kept.push((stated, Arc::clone(&trust)));
            Ok(trust)
        })
    }

    /// The server trust the host's `clientIdentity` states; `None` when it
    /// states none. A stated trust that is not usable is the refusal of the
    /// env, never an env without one.
    #[cfg(exchange)]
    fn server_trust(host: &JsValue) -> Option<Result<Arc<ServerTrust>, ConnectError>> {
        let unusable = || {
            ConnectError::invalid_argument(
                "the host's clientIdentity naming a serverSpiffeId must hold trustPem and serverSpiffeId as text, and nothing else",
            )
        };
        let held = Reflect::get(host, &JsValue::from_str("clientIdentity"))
            .ok()
            .filter(states_server_trust)?;
        let stated = || {
            let known = |key: JsValue| {
                key.as_string()
                    .is_some_and(|key| TRUST_MEMBERS.contains(&key.as_str()))
            };
            if !Reflect::own_keys(&held)
                .map_err(|_| unusable())?
                .iter()
                .all(known)
            {
                return Err(unusable());
            }
            let text = |name| {
                Reflect::get(&held, &JsValue::from_str(name))
                    .ok()
                    .and_then(|value| value.as_string())
                    .ok_or_else(unusable)
            };
            kept_trust((text("trustPem")?, text("serverSpiffeId")?))
        };
        Some(stated())
    }

    /// The refusal of a host that states a `clientIdentity` or a
    /// `cookieJar`, neither of which this build carries. A member that cannot
    /// be read counts as stated: it is never ignored.
    #[cfg(not(exchange))]
    fn refused_host(host: &JsValue) -> Option<ConnectError> {
        ["clientIdentity", "cookieJar"]
            .into_iter()
            .find(|name| {
                !Reflect::get(host, &JsValue::from_str(name))
                    .is_ok_and(|held| held.is_undefined() || held.is_null())
            })
            .map(|name| {
                ConnectError::failed_precondition(format!(
                    "the host states {name}, which this build of the SDK cannot carry"
                ))
            })
    }

    impl CallEnv {
        /// The env a browser host describes: its `credential(refresh,
        /// signal)` is read before every send and a rejection or unreadable
        /// answer fails the call closed; `anonymous === true` presents no
        /// credential; `unauthenticated()` is told of every unauthenticated
        /// refusal the host's own credential could not cure; `start` and
        /// `end` receive the spans; `durableStore` and `tabStore` serve
        /// [`CallEnv::store`]; `cookieJar` is the session the env calls as,
        /// bound to its page origin by [`CallEnv::at`]; `clientIdentity` is
        /// the certificate every send presents, and an env holding one keeps a
        /// revision cache of its own; [`CallEnv::presenting_transport`] reads
        /// it again for every request; a `clientIdentity` naming a
        /// `serverSpiffeId` is instead the anchor and SPIFFE ID of the server
        /// every send under Node is held to, with no certificate, and is
        /// refused beside `cookieJar` and in a browser. A build without
        /// `node-exchange` refuses a host stating `cookieJar` or
        /// `clientIdentity`: [`CallEnv::at`] and every send answer
        /// `failed_precondition`. Once bound with [`CallEnv::at`], the envs of
        /// one host share the end of their session with the other instances of
        /// the origin through `durableStore`, `channel` and `onResume`, and
        /// `unauthenticated()` is told of each end once. Every call of the env shares the instance's one
        /// revision cache, in the caller's own slot. `locale()` names the
        /// language of [`CallEnv::with_locale`]. `navigate(href)` serves
        /// [`CallEnv::navigate`]. `sdkVersion`, `sdkCore` and `sdkRuntime`
        /// name the SDK the calls say they are. Bind the env to its
        /// server with [`CallEnv::at`] before listing.
        #[must_use]
        pub fn from_host(host: JsValue) -> Self {
            let anonymous = Reflect::get(&host, &JsValue::from_str("anonymous"))
                .is_ok_and(|value| value.as_bool() == Some(true));
            let credentials = (!anonymous).then(|| HostCredential::new(host.clone()));
            let told = host.clone();
            let notify: Notify = Arc::new(move || {
                if let Some(notify) = function(&told, "unauthenticated") {
                    let _ = notify.call0(&told);
                }
            });
            let stores = STORES.map(|(scope, name)| {
                let store =
                    WebStore::of(&host, name).map(|store| Arc::new(store) as Arc<dyn HostStore>);
                (scope, store)
            });
            let durable = stores
                .iter()
                .find(|(scope, _)| *scope == StoreScope::Durable)
                .and_then(|(_, store)| store.clone());
            #[cfg(exchange)]
            let jar = Reflect::get(&host, &JsValue::from_str("cookieJar"))
                .ok()
                .filter(JsValue::is_object)
                .map(|cell| Arc::new(WebJar(cell)) as Arc<dyn JarCell>);
            #[cfg(exchange)]
            let presented = client_identity(&host);
            #[cfg(exchange)]
            let trusted = server_trust(&host);
            #[cfg(exchange)]
            let stating = host.clone();
            #[cfg(exchange)]
            let restated: Restated = Arc::new(move |()| client_identity(&stating));
            #[cfg(not(exchange))]
            let refused_host = refused_host(&host);
            let signals = WebSignals::new(host.clone(), durable, Arc::clone(&notify));
            let member = |name: &str| {
                Reflect::get(&host, &JsValue::from_str(name))
                    .ok()
                    .and_then(|value| value.as_string())
            };
            let client = ClientStamp::stated(
                member("sdkVersion").as_deref(),
                member("sdkCore").as_deref(),
                member("sdkRuntime").as_deref(),
            );
            let speaking = host.clone();
            let moving = host.clone();
            let env = Self::hosted(
                credentials,
                Arc::new(JsSink::new(host)),
                REVISIONS.with(RevisionCache::clone),
                notify,
            )
            .with_signals(Arc::new(signals));
            #[cfg(exchange)]
            let env = match jar {
                Some(cell) => env.with_jar_cell(cell),
                None => env,
            };
            #[cfg(exchange)]
            let env = match presented {
                Some(presented) => env.stating_presentation(presented),
                None => env,
            };
            let mut env = env;
            #[cfg(exchange)]
            {
                env.restated = Some(restated);
                env.server_trust = trusted;
            }
            #[cfg(not(exchange))]
            {
                env.refused_host = refused_host;
            }
            env.client = client;
            // A source that throws or answers anything but text names none.
            let env = env.with_locale(move || {
                let answer = function(&speaking, "locale")?.call0(&speaking).ok()?;
                ignore_rejection(&answer);
                answer.as_string()
            });
            let env = match function(&moving, "navigate") {
                Some(navigate) => env.with_navigator(move |href| {
                    navigate.call1(&moving, &JsValue::from_str(href)).is_ok()
                }),
                None => env,
            };
            stores
                .into_iter()
                .fold(env, |env, (scope, store)| match store {
                    Some(store) => env.with_store(scope, store),
                    None => env,
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use api_bones_batch::Anonymous;
    use api_bones_page::RevisionCache;
    use connectrpc::ErrorCode;

    use super::*;
    use crate::call::CallEnv;
    use crate::span::{SpanEnd, SpanSink, SpanStart, SpanStarted};

    struct Quiet;

    impl SpanSink for Quiet {
        fn start(&self, _: &SpanStart) -> SpanStarted {
            SpanStarted::default()
        }

        fn end(&self, _: &SpanEnd) {}
    }

    #[test]
    fn a_hosted_env_wires_its_cache_and_its_refusal_notice_with_or_without_a_credential() {
        for credentials in [Some(Anonymous), None] {
            let env = CallEnv::hosted(
                credentials,
                Arc::new(Quiet),
                RevisionCache::default(),
                Arc::new(|| {}),
            );
            assert!(env.cache.is_some());
            assert!(env.unauthenticated.is_some());
        }
    }

    #[test]
    fn a_throwing_credential_source_is_unavailable() {
        let error = unanswered();
        assert_eq!(error.code, ErrorCode::Unavailable);
    }

    #[test]
    fn an_unreadable_answer_is_a_failed_precondition_naming_why() {
        let error = unreadable("is not bytes");
        assert_eq!(error.code, ErrorCode::FailedPrecondition);
        assert!(crate::error::is_sdk_refusal(&error), "{error:?}");
        assert!(
            error
                .message
                .as_deref()
                .is_some_and(|m| m.contains("is not bytes")),
            "{error:?}"
        );
    }
}

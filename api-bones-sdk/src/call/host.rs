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
//! where it has none.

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
mod browser {
    use std::sync::Arc;

    use api_bones_batch::{CredentialAsk, CredentialFuture, CredentialSource};
    use api_bones_page::RevisionCache;
    use js_sys::{Function, Promise, Reflect, Uint8Array};
    use wasm_bindgen::{JsCast as _, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::AbortController;

    use super::{unanswered, unreadable};
    use crate::boundary::credential_read;
    use crate::call::web_signals::WebSignals;
    use crate::call::{CallEnv, HostStore, Notify, StoreFault, StoreScope};
    use crate::span::JsSink;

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

    /// The signal a credential read runs under: aborted when the read is
    /// dropped before it settled, so a call that is abandoned or out of
    /// budget does not leave the host's token request running.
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

    impl CallEnv {
        /// The env a browser host describes: its `credential(refresh,
        /// signal)` is read before every send and a rejection or unreadable
        /// answer fails the call closed; `anonymous === true` presents no
        /// credential; `unauthenticated()` is told of every unauthenticated
        /// refusal the host's own credential could not cure; `start` and
        /// `end` receive the spans; `durableStore` and `tabStore` serve
        /// [`CallEnv::store`]. Once bound with [`CallEnv::at`], the envs of
        /// one host share the end of their session with the other instances of
        /// the origin through `durableStore`, `channel` and `onResume`, and
        /// `unauthenticated()` is told of each end once. Every call of the env shares the instance's one
        /// revision cache, in the caller's own slot. Bind the env to its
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
            let signals = WebSignals::new(host.clone(), durable, Arc::clone(&notify));
            let env = Self::hosted(
                credentials,
                Arc::new(JsSink::new(host)),
                REVISIONS.with(RevisionCache::clone),
                notify,
            )
            .with_signals(Arc::new(signals));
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

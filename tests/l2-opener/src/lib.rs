// SPDX-License-Identifier: MIT
//! The proof of `#[export(opens = ..)]`: [`fixtures::open_session_as`] answers
//! a credential object that TypeScript opens the test service SDK on, and that
//! a Rust caller opens it on with [`OpenedCredential::client`]. The proof of
//! `#[export(bin = ..)]` is [`fixtures::echo_bin`], and that of an exported
//! static is [`EMPTY_STORE`].

use api_bones_batch::{Credential, CredentialAsk, CredentialFuture, CredentialSource, Identity};
// The macros' error assertions name `Error` as the exports write it, here.
use api_bones_sdk::Error;
use api_bones_sdk_macros::{client, export, l2};

l2! { error_catalogs = &[] }

// The uniffi scaffolding of this crate's exports, generated once.
#[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
uniffi::setup_scaffolding!("api_bones_test_service_opener");
// The code `l2!` and `#[client]` generate names this crate.
#[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
use api_bones_sdk_ffi as _;
// The generated messages name this crate.
use buffa as _;

/// Layer 1: the args message, generated at build time.
mod generated {
    include!(concat!(env!("OUT_DIR"), "/_connectrpc.rs"));
}

/// The credential of one caller of the server at one base URL.
#[client(object, credential, ffi = false)]
#[derive(Clone)]
pub struct OpenedCredential {
    base_url: String,
    subject: String,
    org: String,
}

#[client(object, surface = "sdk-peer-opener", ffi = false)]
impl OpenedCredential {
    /// The server the credential is for.
    #[export(sync)]
    #[must_use]
    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl OpenedCredential {
    /// The test service SDK, calling as this credential.
    ///
    /// # Errors
    /// `invalid_argument` when the base URL is not a URI.
    pub fn client(&self) -> Result<api_bones_test_service_l2::ApiBonesSdk, api_bones_sdk::Error> {
        let env = api_bones_sdk::call::CallEnv::new(self.clone());
        api_bones_test_service_l2::ApiBonesSdk::open(&env, Some(&self.base_url))
    }
}

impl CredentialSource for OpenedCredential {
    fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
        let token = format!("Bearer bones:{}:{}:0", self.subject, self.org);
        let credential = Credential {
            identity: Identity {
                subject: self.subject.clone(),
                org: self.org.clone(),
            },
            headers: vec![("authorization".to_owned(), token.into_bytes())],
        };
        Box::pin(std::future::ready(Ok(credential)))
    }
}

/// A store that keeps nothing it is given.
#[client(object, ffi = false)]
#[derive(Clone, Copy, Debug, Default)]
pub struct EmptyStore;

#[client(
    object,
    surface = "sdk-static-object",
    proto = crate::generated::contract::sdk::v1,
    ffi = false
)]
impl EmptyStore {
    /// What the store holds: always nothing.
    #[export(sync)]
    #[must_use]
    pub fn get(&self) -> Option<String> {
        None
    }

    /// Drops `value`.
    #[export(sync)]
    pub fn set(&self, value: Option<String>) {
        let _ = value;
    }
}

/// The one store of the package.
#[export]
pub static EMPTY_STORE: EmptyStore = EmptyStore;

/// A rack that holds a store, which the package reads as a property.
#[client(object, ffi = false)]
#[derive(Clone, Copy, Debug, Default)]
pub struct StoreRack {
    /// The store it holds.
    pub store: EmptyStore,
}

#[client(
    object,
    surface = "sdk-object-property",
    proto = crate::generated::contract::sdk::v1,
    ffi = false
)]
impl StoreRack {
    /// Whether the held store holds nothing.
    #[export(sync)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.store.get().is_none()
    }
}

/// The one rack of the package.
#[export]
pub static STORE_RACK: StoreRack = StoreRack { store: EmptyStore };

/// The openers and the bin.
#[client(surface = "sdk-peer-opener", proto = crate::generated::contract::sdk::v1)]
pub mod fixtures {
    /// Seven, once the package has handed over an env.
    #[export(sync, surface = "sdk-call-env", ffi = false)]
    #[must_use]
    pub fn env_answer(env: api_bones_sdk::call::CallEnv) -> u32 {
        drop(env);
        7
    }

    use api_bones_sdk::Error;

    use super::OpenedCredential;

    /// The test service SDK at `base_url`, calling as `subject` in `org`.
    ///
    /// # Errors
    /// Opening the peer SDK refuses a `base_url` that is not a URI.
    #[export(local, opens = api_bones_test_service_l2, ffi = false)]
    pub async fn open_session_as(
        base_url: String,
        subject: String,
        org: String,
    ) -> Result<OpenedCredential, Error> {
        std::future::ready(Ok(OpenedCredential {
            base_url,
            subject,
            org,
        }))
        .await
    }

    /// Opens a session of the test service at `base_url` through the peer
    /// SDK's session client, calling as `env` says: the session cookie goes
    /// into the cookie jar of the env.
    ///
    /// # Errors
    /// `invalid_argument` when the jar admits no client of `base_url`; else
    /// what the server refuses the session with.
    #[export(local, surface = "sdk-call-env", ffi = false)]
    pub async fn open_session_over(
        base_url: String,
        env: api_bones_sdk::call::CallEnv,
    ) -> Result<String, Error> {
        api_bones_test_service_l2::SessionClient::new(&base_url, env)?
            .open_session()
            .await
    }

    /// Asks the test service at `base_url` whose session the call is made as,
    /// with the cookie jar taken out of `env`: the answer is empty when no
    /// session went with the call.
    ///
    /// # Errors
    /// `invalid_argument` when `base_url` is not a URI; else what the server
    /// refuses the call with.
    #[export(local, surface = "sdk-call-env", ffi = false)]
    pub async fn who_am_i_without_jar(
        base_url: String,
        env: api_bones_sdk::call::CallEnv,
    ) -> Result<String, Error> {
        api_bones_test_service_l2::SessionClient::new(&base_url, env.with_cookie_jar(None))?
            .who_am_i()
            .await
    }

    /// Refuses every opening with one typed error.
    ///
    /// # Errors
    /// Always `OPENING_REFUSED`, with the argument `attempts`.
    #[export(sync, surface = "sdk-peer-refusal")]
    pub fn open_refused() -> Result<String, Error> {
        Err(Error::emitted(
            "api-bones-test-service-opener",
            "OPENING_REFUSED",
            "FORBIDDEN",
            "the opener refuses every opening",
            std::collections::BTreeMap::from([("attempts".to_owned(), 3.into())]),
        ))
    }

    /// Writes each argument on its own line of stdout and their count on
    /// stderr; with no argument, writes the usage and exits 2.
    ///
    /// # Errors
    /// `invalid_argument` when an argument is `--refuse`.
    #[export(
        local,
        bin = "api-bones-test-echo",
        surface = "sdk-npm-bin",
        ffi = false
    )]
    pub async fn echo_bin(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> {
        let outcome = |stdout: String, stderr: String, exit_code| api_bones_sdk::BinOutcome {
            stdout,
            stderr,
            exit_code,
            ..Default::default()
        };
        let answer = if args.iter().any(|arg| arg == "--refuse") {
            Err(Error::invalid_argument("the echo refuses --refuse"))
        } else if args.is_empty() {
            let usage = "usage: api-bones-test-echo ARG...\n".to_owned();
            Ok(outcome(String::new(), usage, 2))
        } else {
            let lines = args.iter().map(|arg| format!("{arg}\n")).collect();
            let count = format!("echoed {} argument(s)\n", args.len());
            Ok(outcome(lines, count, 0))
        };
        std::future::ready(answer).await
    }
}

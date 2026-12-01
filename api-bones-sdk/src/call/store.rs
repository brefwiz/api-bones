// SPDX-License-Identifier: MIT
//! The host's key/value stores, reached only through the call environment.
//!
//! The host supplies raw I/O ([`HostStore`]) and never chooses a key. The core
//! partitions every key by the service origin of the client and the Layer 2
//! surface, so two services on one page never see each other's entries, and
//! refuses an export that needs a store the host does not supply, or whose
//! access fails, as `HOST_CAPABILITY_UNAVAILABLE` before anything is sent.

use std::sync::Arc;

use api_bones_rt::{MaybeSend, MaybeSync};

use crate::error::Error;

/// The prefix of every key the core writes to a host store.
pub const KEY_PREFIX: &str = "brefwiz.api-bones/v1";

/// The capability a refused store names.
const CAPABILITY: &str = "storage";

/// How long a store entry lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreScope {
    /// Entries survive the host's restart: the browser's `localStorage`.
    Durable,
    /// Entries belong to one tab and survive its reload: `sessionStorage`.
    Tab,
}

/// A host store access that failed, such as a `SecurityError` in an opaque
/// origin or a quota refusal. The core turns it into
/// `HOST_CAPABILITY_UNAVAILABLE`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoreFault;

/// A host's raw key/value store: no policy and no partitioning. The core
/// decides every key.
pub trait HostStore: MaybeSend + MaybeSync {
    /// The value stored under `key`.
    ///
    /// # Errors
    /// [`StoreFault`] when the host's access failed.
    fn get(&self, key: &str) -> Result<Option<String>, StoreFault>;

    /// Stores `value` under `key`.
    ///
    /// # Errors
    /// [`StoreFault`] when the host's access failed.
    fn put(&self, key: &str, value: &str) -> Result<(), StoreFault>;

    /// Removes `key`; an absent key is not a fault.
    ///
    /// # Errors
    /// [`StoreFault`] when the host's access failed.
    fn remove(&self, key: &str) -> Result<(), StoreFault>;
}

/// The stores a host supplied, one per scope.
#[derive(Clone, Default)]
pub(crate) struct HostStores {
    durable: Option<Arc<dyn HostStore>>,
    tab: Option<Arc<dyn HostStore>>,
}

impl HostStores {
    /// The same stores with `store` serving `scope`.
    pub(crate) fn with(mut self, scope: StoreScope, store: Arc<dyn HostStore>) -> Self {
        match scope {
            StoreScope::Durable => self.durable = Some(store),
            StoreScope::Tab => self.tab = Some(store),
        }
        self
    }

    /// The store serving `scope`, when the host supplied one.
    pub(crate) fn of(&self, scope: StoreScope) -> Option<Arc<dyn HostStore>> {
        match scope {
            StoreScope::Durable => self.durable.clone(),
            StoreScope::Tab => self.tab.clone(),
        }
    }
}

/// A host store of one scope, partitioned by the service origin of its client
/// and the Layer 2 surface: the host stores the key
/// `brefwiz.api-bones/v1/<service origin>/<surface>/<key>`.
#[derive(Clone)]
pub struct Store {
    backend: Arc<dyn HostStore>,
    prefix: String,
}

impl Store {
    pub(crate) fn new(backend: Arc<dyn HostStore>, origin: &str, surface: &str) -> Self {
        Self {
            backend,
            prefix: format!("{KEY_PREFIX}/{origin}/{surface}/"),
        }
    }

    fn key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    /// The value stored under `key`, or `None` when there is none.
    ///
    /// # Errors
    /// `HOST_CAPABILITY_UNAVAILABLE` when the host's access fails.
    pub fn get(&self, key: &str) -> Result<Option<String>, Error> {
        self.backend.get(&self.key(key)).map_err(refused)
    }

    /// Stores `value` under `key`.
    ///
    /// # Errors
    /// `HOST_CAPABILITY_UNAVAILABLE` when the host's access fails, such as a
    /// quota refusal.
    pub fn put(&self, key: &str, value: &str) -> Result<(), Error> {
        self.backend.put(&self.key(key), value).map_err(refused)
    }

    /// Removes `key`; an absent key is not an error.
    ///
    /// # Errors
    /// `HOST_CAPABILITY_UNAVAILABLE` when the host's access fails.
    pub fn remove(&self, key: &str) -> Result<(), Error> {
        self.backend.remove(&self.key(key)).map_err(refused)
    }
}

fn refused(_: StoreFault) -> Error {
    unavailable()
}

/// The refusal of a store the host does not supply.
pub(crate) fn unavailable() -> Error {
    Error::host_capability_unavailable(CAPABILITY)
}

/// The origin of `uri` as a page spells it: lowercase scheme and host, and the
/// port unless it is the scheme's default. `None` for a URI without a scheme
/// and host.
pub(crate) fn service_origin(uri: &http::Uri) -> Option<String> {
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?.to_ascii_lowercase();
    let default = match scheme.as_str() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    Some(match uri.port_u16() {
        Some(port) if Some(port) != default => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    })
}

#[cfg(test)]
pub(crate) mod memory {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::{HostStore, StoreFault};

    /// A store that keeps its entries in memory and can be made to fail.
    #[derive(Default)]
    pub(crate) struct Memory {
        pub(crate) entries: Mutex<BTreeMap<String, String>>,
        failing: bool,
    }

    impl Memory {
        pub(crate) fn failing() -> Self {
            Self {
                failing: true,
                ..Self::default()
            }
        }

        pub(crate) fn keys(&self) -> Vec<String> {
            self.entries.lock().unwrap().keys().cloned().collect()
        }
    }

    impl HostStore for Memory {
        fn get(&self, key: &str) -> Result<Option<String>, StoreFault> {
            if self.failing {
                return Err(StoreFault);
            }
            Ok(self.entries.lock().unwrap().get(key).cloned())
        }

        fn put(&self, key: &str, value: &str) -> Result<(), StoreFault> {
            if self.failing {
                return Err(StoreFault);
            }
            self.entries
                .lock()
                .unwrap()
                .insert(key.to_owned(), value.to_owned());
            Ok(())
        }

        fn remove(&self, key: &str) -> Result<(), StoreFault> {
            if self.failing {
                return Err(StoreFault);
            }
            self.entries.lock().unwrap().remove(key);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::Memory;
    use super::*;
    use crate::call::CallEnv;

    fn origin(url: &str) -> Option<String> {
        service_origin(&url.parse().expect(url))
    }

    fn bound(base_url: &str, surface: &str, durable: &Arc<Memory>) -> CallEnv {
        let (_, env) = CallEnv::anonymous()
            .with_store(StoreScope::Durable, Arc::<Memory>::clone(durable))
            .at(base_url)
            .expect(base_url);
        env.with_surface(surface)
    }

    fn assert_unavailable(error: &Error) {
        assert_eq!(error.code, "HOST_CAPABILITY_UNAVAILABLE");
        assert_eq!(error.emitter, "bones");
        assert_eq!(error.platform, "PRECONDITION_FAILED");
        assert_eq!(error.connect_code.as_wire(), "failed_precondition");
        assert_eq!(
            error.args.get("capability"),
            Some(&crate::Arg::String("storage".to_owned()))
        );
    }

    #[test]
    fn an_env_with_no_store_refuses_both_scopes() {
        let (_, env) = CallEnv::anonymous().at("http://localhost:8080").unwrap();
        let env = env.with_surface("sdk-call");
        for scope in [StoreScope::Durable, StoreScope::Tab] {
            assert_unavailable(&env.store(scope).err().expect("no store"));
        }
    }

    #[test]
    fn a_store_needs_a_bound_server_and_a_surface() {
        let memory = Arc::new(Memory::default());
        let unbound = CallEnv::anonymous()
            .with_store(StoreScope::Durable, Arc::<Memory>::clone(&memory))
            .with_surface("sdk-call");
        assert_unavailable(&unbound.store(StoreScope::Durable).err().expect("no origin"));
        let (_, no_surface) = CallEnv::anonymous()
            .with_store(StoreScope::Durable, Arc::<Memory>::clone(&memory))
            .at("http://localhost:8080")
            .unwrap();
        assert_unavailable(
            &no_surface
                .store(StoreScope::Durable)
                .err()
                .expect("no surface"),
        );
    }

    #[test]
    fn a_scope_serves_only_the_store_given_for_it() {
        let tab = Arc::new(Memory::default());
        let (_, env) = CallEnv::anonymous()
            .with_store(StoreScope::Tab, Arc::<Memory>::clone(&tab))
            .at("http://localhost:8080")
            .unwrap();
        let env = env.with_surface("sdk-call");
        assert_unavailable(&env.store(StoreScope::Durable).err().expect("no durable"));
        env.store(StoreScope::Tab)
            .unwrap()
            .put("draft", "hello")
            .unwrap();
        assert_eq!(
            tab.keys(),
            ["brefwiz.api-bones/v1/http://localhost:8080/sdk-call/draft"]
        );
    }

    #[test]
    fn a_key_is_partitioned_by_service_origin_and_surface() {
        let memory = Arc::new(Memory::default());
        let first = bound("http://localhost:8080/public", "sdk-call", &memory)
            .store(StoreScope::Durable)
            .unwrap();
        first.put("widget/w1", "Anvil").unwrap();
        assert_eq!(
            memory.keys(),
            ["brefwiz.api-bones/v1/http://localhost:8080/sdk-call/widget/w1"]
        );
        assert_eq!(first.get("widget/w1").unwrap().as_deref(), Some("Anvil"));

        for (url, surface) in [
            ("http://localhost:8081", "sdk-call"),
            ("https://localhost:8080", "sdk-call"),
            ("http://localhost:8080", "other"),
        ] {
            let other = bound(url, surface, &memory)
                .store(StoreScope::Durable)
                .unwrap();
            assert_eq!(other.get("widget/w1").unwrap(), None, "{url} {surface}");
        }

        let same = bound("http://localhost:8080", "sdk-call", &memory)
            .store(StoreScope::Durable)
            .unwrap();
        assert_eq!(same.get("widget/w1").unwrap().as_deref(), Some("Anvil"));
    }

    #[test]
    fn remove_forgets_a_key_and_an_absent_key_is_no_error() {
        let memory = Arc::new(Memory::default());
        let store = bound("http://localhost:8080", "sdk-call", &memory)
            .store(StoreScope::Durable)
            .unwrap();
        store.put("k", "v").unwrap();
        store.remove("k").unwrap();
        store.remove("k").unwrap();
        assert_eq!(store.get("k").unwrap(), None);
        assert_eq!(memory.keys(), Vec::<String>::new());
    }

    #[test]
    fn a_host_whose_access_throws_refuses_every_operation() {
        let memory = Arc::new(Memory::failing());
        let store = bound("http://localhost:8080", "sdk-call", &memory)
            .store(StoreScope::Durable)
            .unwrap();
        assert_unavailable(&store.get("k").unwrap_err());
        assert_unavailable(&store.put("k", "v").unwrap_err());
        assert_unavailable(&store.remove("k").unwrap_err());
    }

    #[test]
    fn the_service_origin_is_the_origin_a_page_spells() {
        assert_eq!(
            origin("http://localhost:8080/public/x?q=1").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            origin("HTTPS://Example.COM:443/a").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            origin("http://example.com:80").as_deref(),
            Some("http://example.com")
        );
        assert_eq!(
            origin("http://example.com:443").as_deref(),
            Some("http://example.com:443")
        );
        assert_eq!(
            origin("https://u:p@example.com:8443/").as_deref(),
            Some("https://example.com:8443")
        );
        assert_eq!(
            origin("ftp://example.com:21").as_deref(),
            Some("ftp://example.com:21")
        );
        assert_eq!(origin("/relative"), None);
        assert_eq!(origin("example.com:80"), None);
    }

    #[test]
    fn an_env_reports_the_service_origin_it_is_bound_to() {
        let env = CallEnv::anonymous();
        assert_eq!(env.service_origin(), None);
        let (_, bound) = env.at("http://localhost:8080/public").unwrap();
        assert_eq!(
            bound.service_origin().as_deref(),
            Some("http://localhost:8080")
        );
    }
}

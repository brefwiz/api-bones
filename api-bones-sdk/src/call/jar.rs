// SPDX-License-Identifier: MIT
//! The browser session a host language holds for the core: the bytes of a
//! `bones.sdk.v1.CookieJarState`. The host only keeps them; what they say is
//! read and written here, so every wasm module over one host object is one
//! session.

use std::sync::Arc;

use api_bones_rt::{MaybeSend, MaybeSync};
use api_bones_transport::{CookieJar, JarContents, JarHolder};

use crate::boundary::{jar_state_bytes, jar_state_read};
use crate::error::Error;

/// The host's raw bytes of one jar.
pub(crate) trait JarCell: MaybeSend + MaybeSync {
    /// The bytes held; `None` when the host cannot answer them.
    fn load(&self) -> Option<Vec<u8>>;

    /// Holds `bytes` in place of what was held.
    fn store(&self, bytes: &[u8]);
}

struct Hosted {
    cell: Arc<dyn JarCell>,
    origin: String,
}

impl JarHolder for Hosted {
    /// One synchronous read and write of the host's bytes. Bytes that cannot
    /// be read are an empty jar that nothing is written back to.
    fn update(&self, change: &mut dyn FnMut(&mut JarContents)) {
        let Some((_, held)) = self.cell.load().and_then(|bytes| jar_state_read(&bytes)) else {
            change(&mut JarContents::default());
            return;
        };
        let mut next = held.clone();
        change(&mut next);
        if next != held {
            self.cell.store(&jar_state_bytes(&self.origin, &next));
        }
    }
}

/// The jar over `cell` for a client of the server at `base`, whose origin is
/// the page origin of the session. A jar no client bound yet takes it.
///
/// # Errors
/// `invalid_argument` when `base` names no `http` or `https` origin, when the
/// jar is bound to another origin, or when its bytes cannot be read.
pub(crate) fn hosted_jar(base: &http::Uri, cell: Arc<dyn JarCell>) -> Result<CookieJar, Error> {
    let refused = || Error::invalid_argument("base_url names no http or https origin");
    let page = base
        .scheme_str()
        .zip(base.authority())
        .map(|(scheme, authority)| format!("{scheme}://{authority}"))
        .ok_or_else(refused)?;
    let asked = CookieJar::new(&page).map_err(|_| refused())?;
    let (declared, held) = cell
        .load()
        .and_then(|bytes| jar_state_read(&bytes))
        .ok_or_else(|| Error::invalid_argument("the host's cookie jar cannot be read"))?;
    if !declared.is_empty() {
        CookieJar::new(&declared)
            .map_err(|_| Error::invalid_argument("the host's cookie jar cannot be read"))?
            .admit(base)?;
    }
    let origin = asked.origin().to_owned();
    cell.store(&jar_state_bytes(&origin, &held));
    CookieJar::held_by(&page, Hosted { cell, origin }).map_err(|_| refused())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::call::CallEnv;

    #[derive(Default)]
    struct Cell(Mutex<Vec<u8>>);

    impl JarCell for Cell {
        fn load(&self) -> Option<Vec<u8>> {
            Some(self.0.lock().expect("held").clone())
        }

        fn store(&self, bytes: &[u8]) {
            bytes.clone_into(&mut self.0.lock().expect("held"));
        }
    }

    fn bind(cell: &Arc<Cell>, base: &str) -> Result<CookieJar, Error> {
        let shared: Arc<Cell> = Arc::clone(cell);
        hosted_jar(&base.parse().expect("uri"), shared)
    }

    fn declared(origin: &str) -> Arc<Cell> {
        let cell = Arc::new(Cell::default());
        cell.store(&jar_state_bytes(origin, &JarContents::default()));
        cell
    }

    #[test]
    fn an_unbound_jar_takes_the_origin_of_the_first_base_and_refuses_another() {
        let cell = Arc::new(Cell::default());
        let jar = bind(&cell, "https://app.example.com/auth").expect("bound");
        assert_eq!(jar.origin(), "https://app.example.com");
        assert!(bind(&cell, "https://app.example.com/other").is_ok());
        assert!(bind(&cell, "http://app.example.com/auth").is_err());
        assert!(bind(&cell, "https://elsewhere.example.com").is_err());
    }

    #[test]
    fn a_declared_origin_admits_only_a_base_at_it() {
        let cell = declared("https://app.example.com:443");
        assert!(bind(&cell, "https://app.example.com/auth").is_ok());
        assert!(
            bind(
                &declared("https://other.example.com"),
                "https://app.example.com"
            )
            .is_err()
        );
    }

    #[test]
    fn a_relative_base_and_unreadable_bytes_are_refused() {
        assert!(bind(&Arc::new(Cell::default()), "/auth").is_err());
        let cell = Arc::new(Cell::default());
        cell.store(&[0xff]);
        assert!(bind(&cell, "https://app.example.com").is_err());
    }

    #[test]
    fn what_one_jar_keeps_the_hosts_bytes_hold_for_the_next() {
        let cell = Arc::new(Cell::default());
        let first = bind(&cell, "https://app.example.com").expect("bound");
        let mut held = JarContents::default();
        held.cookies.insert("sid".to_owned(), "abc".to_owned());
        cell.store(&jar_state_bytes(first.origin(), &held));
        let second = bind(&cell, "https://app.example.com").expect("bound");
        assert_eq!(second.cookies(), first.cookies());
        assert_eq!(second.cookies()[0].value, "abc");
    }

    #[test]
    fn an_env_bound_to_a_server_calls_with_the_hosts_jar() {
        let env = CallEnv::anonymous().with_jar_cell(Arc::new(Cell::default()));
        assert!(env.jar.is_none());
        let (_, bound) = env.at("https://app.example.com/auth").expect("bound");
        let jar = bound.jar.expect("jar");
        assert_eq!(jar.origin(), "https://app.example.com");
        assert!(env.at("/auth").is_err());
    }

    #[test]
    fn an_explicit_jar_is_the_one_a_server_is_called_with_over_the_hosts_cell() {
        let origin = "https://app.example.com";
        let holding = |value: &str| {
            let cell = Arc::new(Cell::default());
            let mut held = JarContents::default();
            held.cookies.insert("sid".to_owned(), value.to_owned());
            cell.store(&jar_state_bytes(origin, &held));
            cell
        };
        let host = holding("host");
        let before = host.load();
        let chosen = bind(&holding("chosen"), origin).expect("bound");
        let env = CallEnv::anonymous()
            .with_jar_cell(Arc::clone(&host) as Arc<dyn JarCell>)
            .with_cookie_jar(Some(chosen));
        let (_, bound) = env.at("https://app.example.com/auth").expect("bound");
        let cookies = bound.jar.expect("jar").cookies();
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].value, "chosen");
        assert_eq!(host.load(), before);
    }

    #[test]
    fn an_explicit_no_jar_keeps_the_hosts_cell_out_of_every_server() {
        let cell = declared("https://app.example.com");
        let before = cell.load();
        let env = CallEnv::anonymous()
            .with_jar_cell(Arc::clone(&cell) as Arc<dyn JarCell>)
            .with_cookie_jar(None);
        let (_, bound) = env.at("https://other.example.com/auth").expect("bound");
        assert!(bound.jar.is_none());
        assert_eq!(cell.load(), before);
    }
}

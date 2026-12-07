// SPDX-License-Identifier: MIT
//! The connections every client of one process, or of one module instance,
//! shares to one origin.

use api_bones_transport::HttpTransport;
use http::Uri;

use crate::Error;

/// The transport that serves `base` with the connections already open to its
/// origin: TLS over the bundled roots for `https`, prior-knowledge cleartext
/// HTTP/2 for a loopback `http`. Every call for one origin answers a clone of
/// one transport, kept for the life of the process.
///
/// Only the connections are shared. Credentials, cookies, deadlines and pins
/// ride on each request, and a transport that presents a client certificate or
/// keeps to an anchor, a pin or a policy is never one of these. In the browser
/// the host's `fetch` owns the pool.
///
/// # Errors
/// `invalid_argument` when `base` names no origin, or is neither `https` nor
/// `http` to the loopback.
#[cfg(not(target_arch = "wasm32"))]
pub fn shared_transport(base: &Uri) -> Result<HttpTransport, Error> {
    native::shared(base)
}

/// The transport that serves `base`: the host's `fetch`, whose pool the host
/// owns.
///
/// # Errors
/// None in the browser; the native build refuses an address it cannot serve.
#[cfg(target_arch = "wasm32")]
pub fn shared_transport(_base: &Uri) -> Result<HttpTransport, Error> {
    Ok(HttpTransport::fetch())
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, PoisonError};

    use api_bones::connect::client_tls_config;
    use api_bones_transport::HttpTransport;
    use http::Uri;

    use crate::Error;
    use crate::call::service_origin;

    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Mode {
        Tls,
        H2c,
    }

    /// One transport per mode and origin. Nothing of a caller is in the key.
    static SHARED: LazyLock<Mutex<HashMap<(Mode, String), HttpTransport>>> =
        LazyLock::new(Mutex::default);

    pub(super) fn shared(base: &Uri) -> Result<HttpTransport, Error> {
        let mode = match (base.scheme_str(), base.host()) {
            (Some("https"), Some(_)) => Mode::Tls,
            (Some("http"), Some("localhost" | "127.0.0.1" | "[::1]")) => Mode::H2c,
            _ => {
                return Err(Error::invalid_argument(
                    "base_url must be https unless it names the loopback",
                ));
            }
        };
        let origin = service_origin(base)
            .ok_or_else(|| Error::invalid_argument("base_url names no host"))?;
        Ok(SHARED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry((mode, origin))
            .or_insert_with(|| match mode {
                Mode::Tls => HttpTransport::tls(client_tls_config()),
                Mode::H2c => HttpTransport::h2c(),
            })
            .clone())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn shared(url: &str) -> HttpTransport {
        shared_transport(&url.parse().expect(url)).expect(url)
    }

    #[test]
    fn one_origin_is_served_by_one_pool_however_it_is_spelled() {
        let first = shared("http://localhost:4101");
        assert!(first.shares_pool_with(&shared("http://localhost:4101/base")));
        assert!(first.shares_pool_with(&shared("HTTP://localhost:4101")));
    }

    #[test]
    fn another_origin_or_mode_has_a_pool_of_its_own() {
        let _ = connectrpc::rustls::crypto::aws_lc_rs::default_provider().install_default();
        let cleartext = shared("http://127.0.0.1:4102");
        assert!(!cleartext.shares_pool_with(&shared("http://127.0.0.1:4103")));
        assert!(!cleartext.shares_pool_with(&shared("https://127.0.0.1:4102")));
        assert!(shared("https://a.example").shares_pool_with(&shared("https://A.Example:443")));
    }

    #[test]
    fn a_transport_built_outside_the_map_shares_no_pool_with_it() {
        let _ = connectrpc::rustls::crypto::aws_lc_rs::default_provider().install_default();
        let shared = shared("https://b.example");
        let own = HttpTransport::tls(api_bones::connect::client_tls_config());
        assert!(!shared.shares_pool_with(&own));
    }

    #[test]
    fn cleartext_off_the_loopback_and_a_foreign_scheme_are_refused() {
        for url in ["http://api.example.com", "ftp://localhost", "/relative"] {
            assert!(shared_transport(&url.parse().expect(url)).is_err(), "{url}");
        }
    }
}

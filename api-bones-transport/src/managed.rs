// SPDX-License-Identifier: MIT
//! A managed provider's endpoint and the bearer a client presents to it.

use std::fmt;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use tokio_rustls::rustls;

/// The bearer a client attaches to each call, read when the call is made.
///
/// A source with no usable credential answers `None`: the call then goes out
/// carrying no bearer, so the authority refuses it as unauthenticated and
/// nothing stale or empty is presented as a credential.
pub trait BearerSource: Send + Sync {
    /// The bearer to present now, or `None` when there is none to present.
    fn bearer(&self) -> Option<String>;

    /// The authority refused `refused` as a bearer it does not accept.
    /// Resolves `true` when this source now holds a different credential, so
    /// the call can be sent once more; `false` when it cannot renew.
    ///
    /// The default cannot renew, so a source with a fixed credential has its
    /// call answered once.
    fn renew_after_refusal<'a>(&'a self, refused: &'a str) -> BoxFuture<'a, bool> {
        let _ = refused;
        Box::pin(std::future::ready(false))
    }
}

impl<F> BearerSource for F
where
    F: Fn() -> Option<String> + Send + Sync,
{
    fn bearer(&self) -> Option<String> {
        self()
    }
}

/// Where a managed provider is reached and how a client authenticates to it.
///
/// `url` is `https://{host}:MANAGED_APPLICATION_PORT`.
#[derive(Clone)]
pub struct ManagedEndpoint {
    /// The provider's base URL.
    pub url: String,
    /// The TLS configuration the connection is made with, pinned to the
    /// provider's identity.
    pub tls: Arc<rustls::ClientConfig>,
    /// The bearer attached to each call.
    pub bearer: Arc<dyn BearerSource>,
}

impl fmt::Debug for ManagedEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagedEndpoint")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(bearer: Arc<dyn BearerSource>) -> ManagedEndpoint {
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
        ManagedEndpoint {
            url: "https://host.example:8443".to_owned(),
            tls: Arc::new(tls),
            bearer,
        }
    }

    #[test]
    fn closure_is_a_bearer_source() {
        let some = || Some("tok".to_owned());
        assert_eq!(BearerSource::bearer(&some), Some("tok".to_owned()));
        let none = || None::<String>;
        assert_eq!(BearerSource::bearer(&none), None);
    }

    #[tokio::test]
    async fn default_renewal_is_refused() {
        let source = || Some("tok".to_owned());
        assert!(!source.renew_after_refusal("tok").await);
    }

    #[test]
    fn debug_never_prints_bearer_or_tls() {
        let ep = endpoint(Arc::new(|| Some("super-secret-bearer".to_owned())));
        let shown = format!("{ep:?}");
        assert!(shown.contains("https://host.example:8443"));
        assert!(!shown.contains("super-secret-bearer"));
        assert!(!shown.contains("ClientConfig"));
        assert_eq!(ep.bearer.bearer().as_deref(), Some("super-secret-bearer"));
    }
}

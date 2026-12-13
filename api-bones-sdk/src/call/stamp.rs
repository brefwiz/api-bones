// SPDX-License-Identifier: MIT
//! The `x-client-sdk` value the calls of an env carry.

use api_bones::sdk_client::{SDK_CLIENT_HEADER, SdkLanguage, SdkRuntime, format_header};
use connectrpc::client::ClientConfig;

/// The version of this runtime, reported by every caller whose host states
/// none.
const RUNTIME_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The header value of an env's calls, formatted when the env is made.
#[derive(Clone)]
pub(crate) struct ClientStamp(Option<String>);

/// A native caller of this runtime.
impl Default for ClientStamp {
    fn default() -> Self {
        Self(
            format_header(
                SdkLanguage::Rust,
                RUNTIME_VERSION,
                RUNTIME_VERSION,
                SdkRuntime::Native,
            )
            .ok(),
        )
    }
}

impl ClientStamp {
    /// A TypeScript SDK, from what its host states: the package version, the
    /// core version and the runtime. A host that lacks one of them, states a
    /// version that is no semver or a runtime that is not listed is reported
    /// as a native caller.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    pub(crate) fn stated(version: Option<&str>, core: Option<&str>, runtime: Option<&str>) -> Self {
        version
            .zip(core)
            .zip(runtime.and_then(SdkRuntime::parse))
            .and_then(|((version, core), runtime)| {
                format_header(SdkLanguage::TypeScript, version, core, runtime).ok()
            })
            .map_or_else(Self::default, |value| Self(Some(value)))
    }

    /// `config` with the identity among its default headers.
    pub(crate) fn on(&self, config: ClientConfig) -> ClientConfig {
        match &self.0 {
            Some(value) => config.with_default_header(SDK_CLIENT_HEADER, value.as_str()),
            None => config,
        }
    }
}

#[cfg(test)]
mod tests {
    use api_bones::sdk_client::SDK_CLIENT_HEADER;
    use connectrpc::client::ClientConfig;

    use super::{ClientStamp, RUNTIME_VERSION};
    use crate::call::CallEnv;

    fn identities(config: &ClientConfig) -> Vec<String> {
        config
            .default_headers()
            .get_all(SDK_CLIENT_HEADER)
            .iter()
            .map(|value| value.to_str().expect("ASCII").to_owned())
            .collect()
    }

    fn sent(stamp: &ClientStamp) -> Vec<String> {
        let uri = "http://localhost:8080".parse().expect("a URI");
        identities(&stamp.on(ClientConfig::new(uri)))
    }

    fn native() -> String {
        format!("rust/{RUNTIME_VERSION};core={RUNTIME_VERSION};runtime=native")
    }

    #[test]
    fn a_bound_env_names_the_runtime_once() {
        let (config, _) = CallEnv::anonymous()
            .at("http://localhost:8080")
            .expect("a URI");
        assert_eq!(identities(&config), [native()]);
    }

    #[test]
    fn a_host_stating_all_three_is_a_typescript_sdk() {
        for runtime in ["node", "browser"] {
            let stamp = ClientStamp::stated(Some("1.2.3"), Some("4.5.6"), Some(runtime));
            assert_eq!(
                sent(&stamp),
                [format!("typescript/1.2.3;core=4.5.6;runtime={runtime}")]
            );
        }
    }

    #[test]
    fn a_host_stating_less_is_reported_as_the_runtime() {
        for (version, core, runtime) in [
            (None, Some("4.5.6"), Some("node")),
            (Some("1.2.3"), None, Some("node")),
            (Some("1.2.3"), Some("4.5.6"), None),
            (Some("latest"), Some("4.5.6"), Some("node")),
            (Some("1.2.3"), Some("4.5.6"), Some("deno")),
        ] {
            assert_eq!(
                sent(&ClientStamp::stated(version, core, runtime)),
                [native()]
            );
        }
    }
}

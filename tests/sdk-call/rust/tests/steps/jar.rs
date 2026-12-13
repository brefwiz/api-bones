// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The server of a cookie-jar scenario and the jar a client or a session is
//! refused over.

use api_bones_sdk::call::{CallEnv, CookieJar};
use api_bones_sdk_interp::Fixture;
use api_bones_sdk_interp::served::{Scenario, Server};
use serde_json::{Value, json};

/// This scenario's server of the fixture, served on first use.
#[derive(Default)]
pub struct JarServer {
    /// The server's address, then its other address.
    pub urls: Option<[String; 2]>,
    pub scenario: Option<Scenario>,
}

impl std::fmt::Debug for JarServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JarServer")
            .field("urls", &self.urls)
            .finish_non_exhaustive()
    }
}

impl JarServer {
    /// The address of this scenario's server, served on first use.
    pub async fn base_url(&mut self) -> String {
        if let Some([base_url, _]) = &self.urls {
            return base_url.clone();
        }
        let server = Server::start().await.expect("the fixture serves");
        let opened = server
            .begin("cookie-jar", "00")
            .await
            .expect("the fixture opens a scenario");
        self.scenario = Some(opened.scenario);
        self.urls = Some([opened.base_url.clone(), opened.alt_base_url]);
        opened.base_url
    }

    /// Every request this scenario's server saw, as it reads them back.
    pub async fn seen(&self) -> Vec<Value> {
        let answer = self
            .scenario
            .as_ref()
            .expect("a server")
            .op(&json!({"op": "seen"}))
            .await
            .expect("the fixture reads back")
            .expect("what the server saw");
        serde_json::from_value(answer).expect("an array of requests")
    }
}

/// An env of its own whose calls are made over an empty jar of the page origin
/// `origin`.
pub fn env_over_a_jar(origin: &str) -> CallEnv {
    let jar = CookieJar::new(origin).expect("the origin takes a jar");
    CallEnv::anonymous().with_cookie_jar(Some(jar))
}

/// The page origin of `base_url`.
pub fn origin_of(base_url: &str) -> String {
    let uri: http::Uri = base_url.parse().expect("the address is a URI");
    format!(
        "{}://{}",
        uri.scheme_str().expect("a scheme"),
        uri.authority().expect("an authority")
    )
}

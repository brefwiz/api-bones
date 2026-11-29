// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The one `sdk-call` fixture server, served in this process, and the client of
//! its HTTP control plane; every lane that runs the interpreter shares it.
//!
//! A scenario opens a namespace on the server (`POST /scenario`), sends it the
//! ops of the program (`POST /op`) through [`Scenario`], which is the
//! interpreter's [`Fixture`], and closes it (`POST /scenario/end`), which is red
//! when the server saw a request nothing scripted.

use std::sync::Arc;

use api_bones_sdk_call_fixture::Bound;
use async_trait::async_trait;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};

use super::Fixture;

type Http = Client<HttpConnector, Full<Bytes>>;

/// The server and the client that reaches its control plane.
#[derive(Clone)]
pub struct Server {
    origin: Arc<str>,
    http: Http,
}

/// A scenario the server opened: the namespace of its ops and the two base
/// URLs a backend reaches it by.
pub struct Opened {
    /// The control-plane handle of the scenario.
    pub scenario: Scenario,
    /// The address of the scenario's server.
    pub base_url: String,
    /// The second address of the same scenario.
    pub alt_base_url: String,
}

/// An open scenario of the server.
#[derive(Clone)]
pub struct Scenario {
    server: Server,
    token: String,
}

impl Server {
    /// Serves the fixture on loopback until the runtime ends.
    ///
    /// # Errors
    /// When the addresses cannot be bound.
    pub async fn start() -> Result<Self, String> {
        let bound = Bound::bind("127.0.0.1:0", "127.0.0.1:0")
            .await
            .map_err(|error| format!("the fixture cannot bind: {error}"))?;
        let addr = bound
            .addr()
            .map_err(|error| format!("the fixture has no address: {error}"))?;
        tokio::spawn(bound.serve());
        Ok(Self {
            origin: format!("http://{addr}").into(),
            http: Client::builder(TokioExecutor::new()).build_http(),
        })
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("{}{path}", self.origin))
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(body.to_string())))
            .map_err(|error| format!("the control call {path} is malformed: {error}"))?;
        let response = self
            .http
            .request(request)
            .await
            .map_err(|error| format!("the fixture does not answer {path}: {error}"))?;
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .map_err(|error| format!("the fixture's answer to {path} is cut: {error}"))?
            .to_bytes();
        let answer: Value = serde_json::from_slice(&bytes).map_err(|error| {
            format!("the fixture's answer to {path} is not JSON ({status}): {error}")
        })?;
        verdict(path, &answer)
    }

    /// Opens the scenario `slug` of the program hashed `program_sha256`.
    ///
    /// # Errors
    /// When the fixture refuses it or does not answer with its addresses.
    pub async fn begin(&self, slug: &str, program_sha256: &str) -> Result<Opened, String> {
        let opened = self
            .post(
                "/scenario",
                &json!({"slug": slug, "program_sha256": program_sha256}),
            )
            .await?;
        let field = |name: &str| {
            opened[name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("the fixture opened a scenario without `{name}`"))
        };
        Ok(Opened {
            scenario: Scenario {
                server: self.clone(),
                token: field("token")?,
            },
            base_url: field("base_url")?,
            alt_base_url: field("alt_base_url")?,
        })
    }
}

/// The answer of the control plane: its `value` when it says `ok`, else its
/// `text`.
fn verdict(path: &str, answer: &Value) -> Result<Value, String> {
    if answer["ok"] == Value::Bool(false) {
        return Err(answer["text"]
            .as_str()
            .map_or_else(|| format!("the fixture refused {path}"), str::to_owned));
    }
    Ok(answer.clone())
}

impl Scenario {
    /// Closes the scenario.
    ///
    /// # Errors
    /// The fixture's text when the server saw an unscripted request or a gate
    /// still held one.
    pub async fn end(&self) -> Result<(), String> {
        self.server
            .post("/scenario/end", &json!({"token": self.token}))
            .await
            .map(|_| ())
    }
}

#[async_trait]
impl Fixture for Scenario {
    async fn op(&self, op: &Value) -> Result<Option<Value>, String> {
        let answer = self
            .server
            .post("/op", &json!({"token": self.token, "op": op}))
            .await?;
        Ok(answer.get("value").cloned())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    use super::*;

    /// A client of the origin `origin`, wherever it points.
    fn client_of(origin: &str) -> Server {
        Server {
            origin: origin.into(),
            http: Client::builder(TokioExecutor::new()).build_http(),
        }
    }

    /// A server that, once the request is read, answers every connection with
    /// `reply` verbatim and closes it.
    fn serving(reply: String) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
        let addr = listener.local_addr().expect("has an address");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
                let mut request = [0_u8; 4096];
                while matches!(stream.read(&mut request), Ok(read) if read > 0) {}
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        client_of(&format!("http://{addr}"))
    }

    /// A complete answer of status 200 carrying `body`.
    fn answering(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn a_refusal_carries_the_text_of_the_fixture() {
        let refused = json!({"ok": false, "text": "no scenario is open under this token"});
        assert_eq!(
            verdict("/op", &refused).unwrap_err(),
            "no scenario is open under this token"
        );
        assert_eq!(
            verdict("/op", &json!({"ok": false})).unwrap_err(),
            "the fixture refused /op"
        );
    }

    #[test]
    fn an_answer_that_holds_keeps_its_value() {
        let held = json!({"ok": true, "value": 3});
        assert_eq!(verdict("/op", &held).unwrap(), held);
    }

    #[tokio::test]
    async fn a_scenario_scripts_runs_and_ends_against_the_served_fixture() {
        let server = Server::start().await.unwrap();
        let opened = server.begin("client-test", "00").await.unwrap();
        assert!(opened.base_url.starts_with("http://127.0.0.1:"));
        assert_ne!(opened.base_url, opened.alt_base_url);
        let refused = opened.scenario.op(&json!({"op": "no_such_op"})).await;
        assert!(refused.unwrap_err().contains("not an op of the fixture"));
        opened.scenario.end().await.unwrap();
        assert!(
            opened
                .scenario
                .end()
                .await
                .unwrap_err()
                .contains("no scenario is open")
        );
    }

    #[tokio::test]
    async fn a_control_call_to_an_address_that_is_not_one_is_malformed() {
        let server = client_of("http://bad host");
        let refused = server.post("/op", &json!({})).await.unwrap_err();
        assert!(refused.starts_with("the control call /op is malformed: "));
    }

    #[tokio::test]
    async fn a_fixture_that_is_gone_does_not_answer() {
        let gone = TcpListener::bind("127.0.0.1:0").expect("binds");
        let addr = gone.local_addr().expect("has an address");
        drop(gone);
        let refused = client_of(&format!("http://{addr}"))
            .post("/op", &json!({}))
            .await
            .unwrap_err();
        assert!(refused.starts_with("the fixture does not answer /op: "));
    }

    #[tokio::test]
    async fn an_answer_that_ends_before_its_length_is_cut() {
        let server = serving(
            "HTTP/1.1 200 OK\r\ncontent-length: 10\r\nconnection: close\r\n\r\nabc".to_owned(),
        );
        let refused = server.post("/op", &json!({})).await.unwrap_err();
        assert!(refused.starts_with("the fixture's answer to /op is cut: "));
    }

    #[tokio::test]
    async fn an_answer_that_is_not_json_names_its_status() {
        let server = serving(answering("abc"));
        let refused = server.post("/op", &json!({})).await.unwrap_err();
        assert!(refused.starts_with("the fixture's answer to /op is not JSON (200 OK): "));
    }

    #[tokio::test]
    async fn a_json_answer_is_the_answer_of_the_control_call() {
        let server = serving(answering(r#"{"ok":true,"value":3}"#));
        assert_eq!(
            server.post("/op", &json!({})).await,
            Ok(json!({"ok": true, "value": 3}))
        );
    }

    #[tokio::test]
    async fn a_scenario_the_fixture_opens_without_its_token_is_refused() {
        let server = serving(answering(r#"{"ok":true}"#));
        let refused = server.begin("s", "00").await.err();
        assert_eq!(
            refused,
            Some("the fixture opened a scenario without `token`".to_owned())
        );
    }

    #[tokio::test]
    async fn an_op_the_fixture_answers_without_a_value_gives_none() {
        let scenario = Scenario {
            server: serving(answering(r#"{"ok":true}"#)),
            token: "t".to_owned(),
        };
        assert_eq!(scenario.op(&json!({"op": "mark"})).await, Ok(None));
    }
}

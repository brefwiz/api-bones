// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_cookie_jar.feature` through the literal Rust steps:
//! the generated session client of the test service, each caller holding a
//! cookie jar, against the fixture served on loopback.

use std::collections::BTreeMap;

use api_bones::connect::ConnectCode;
use api_bones_page::{Page, RevisionCache};
use api_bones_sdk::Error;
use api_bones_sdk::call::{CallEnv, CookieJar};
use api_bones_sdk_interp::Fixture;
use api_bones_sdk_interp::served::{Scenario, Server};
use api_bones_test_service_l2::{Number, NumbersClient, SessionClient};
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, given, then, when};
use serde_json::{Value, json};

#[derive(Default, World)]
struct JarWorld {
    base_url: Option<String>,
    other_url: Option<String>,
    scenario: Option<Scenario>,
    /// The env of each caller, holding their cookie jar.
    envs: BTreeMap<String, CallEnv>,
    /// The session each caller opened.
    opened: BTreeMap<String, String>,
    /// What the last opening of a session answered.
    session: Option<Result<String, Error>>,
    /// What the last `WhoAmI` answered.
    answer: Option<Result<String, Error>>,
    /// What the last read of the first page of numbers answered.
    page: Option<Result<Page<Number>, Error>>,
    /// What the SDK refused the last client with.
    refusal: Option<Error>,
    shared_pages: RevisionCache,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(JarWorld, refusals);

impl std::fmt::Debug for JarWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JarWorld")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl JarWorld {
    /// The address of this scenario's server, served on first use.
    async fn base_url(&mut self) -> String {
        if let Some(base_url) = &self.base_url {
            return base_url.clone();
        }
        let server = Server::start().await.expect("the fixture serves");
        let opened = server
            .begin("cookie-jar", "00")
            .await
            .expect("the fixture opens a scenario");
        self.scenario = Some(opened.scenario);
        self.base_url = Some(opened.base_url.clone());
        self.other_url = Some(opened.alt_base_url);
        opened.base_url
    }

    /// Every request this scenario's server saw, as it reads them back.
    async fn seen(&self) -> Vec<Value> {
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

    /// Scripts this scenario's server, serving it first.
    async fn script(&mut self, op: &Value) {
        self.base_url().await;
        self.scenario
            .as_ref()
            .expect("a server")
            .op(op)
            .await
            .expect("the fixture takes the script");
    }
}

/// The origin of the server at `base_url`.
fn origin_of(base_url: &str) -> String {
    let uri: http::Uri = base_url.parse().expect("the address is a URI");
    format!(
        "{}://{}",
        uri.scheme_str().expect("a scheme"),
        uri.authority().expect("an authority")
    )
}

/// The origin of the server at `base_url`, stated as an https one.
fn https_origin_of(base_url: &str) -> String {
    origin_of(base_url).replacen("http://", "https://", 1)
}

/// An env of its own whose calls are made over an empty jar of the page origin
/// `origin`.
fn env_over_a_jar(origin: &str) -> CallEnv {
    let jar = CookieJar::new(origin).expect("the origin takes a jar");
    CallEnv::anonymous().with_cookie_jar(Some(jar))
}

impl JarWorld {
    /// Gives `name` an env over a jar of the server's origin.
    async fn admit(&mut self, name: String, cache: Option<RevisionCache>) {
        let base_url = self.base_url().await;
        let mut env = env_over_a_jar(&origin_of(&base_url));
        if let Some(cache) = cache {
            env = env.with_revision_cache(cache);
        }
        self.envs.insert(name, env);
    }

    /// Whether the last request the server saw offered a page revision.
    async fn last_offered_a_revision(&self) -> bool {
        let seen = self.seen().await;
        let last = seen.last().expect("the server saw a request");
        last["revision_carried"] == Value::Bool(true)
    }
}

#[given(expr = "the caller {string} holds a cookie jar of their own")]
async fn holds_a_jar(world: &mut JarWorld, name: String) {
    world.admit(name, None).await;
}

/// In Rust the SDK package a consumer takes the jar from is api-bones-sdk
/// (`api_bones_sdk::call::CookieJar`).
#[given(expr = "the caller {string} takes a cookie jar from the SDK package")]
async fn takes_a_jar_from_the_sdk_package(world: &mut JarWorld, name: String) {
    world.admit(name, None).await;
}

#[given(
    expr = "the caller {string} holds a cookie jar of their own over a page cache the callers share"
)]
async fn holds_a_jar_over_a_shared_cache(world: &mut JarWorld, name: String) {
    let cache = world.shared_pages.clone();
    world.admit(name, Some(cache)).await;
}

#[given(expr = "the numbers server behind the jars has the pages {string}")]
async fn has_the_pages(world: &mut JarWorld, pages: String) {
    let pages: Vec<Vec<u32>> = pages
        .split('|')
        .map(|page| {
            page.split(',')
                .map(|number| number.parse().expect("a number"))
                .collect()
        })
        .collect();
    world.script(&json!({"op": "pages", "pages": pages})).await;
}

#[when(expr = "{string} reads the first page of numbers twice over one client through the SDK")]
async fn reads_the_first_page_twice(world: &mut JarWorld, name: String) {
    let base_url = world.base_url().await;
    let numbers =
        NumbersClient::new(&base_url, world.envs[&name].clone()).expect("the client opens");
    numbers.list(None).first_page().await.expect("a page");
    world.page = Some(numbers.list(None).first_page().await);
}

#[when(expr = "{string} reads the first page of numbers through the SDK")]
async fn reads_the_first_page(world: &mut JarWorld, name: String) {
    let base_url = world.base_url().await;
    let numbers =
        NumbersClient::new(&base_url, world.envs[&name].clone()).expect("the client opens");
    world.page = Some(numbers.list(None).first_page().await);
}

#[then(expr = "{string} is answered the page {string}")]
async fn is_answered_the_page(world: &mut JarWorld, _name: String, numbers: String) {
    let page = world.page.as_ref().expect("a page was read");
    let read: Vec<String> = page
        .as_ref()
        .expect("a page")
        .items
        .iter()
        .map(|number| number.value.to_string())
        .collect();
    assert_eq!(read.join(","), numbers);
}

#[then("the last request offered the server a page revision")]
async fn offered_a_revision(world: &mut JarWorld) {
    assert!(world.last_offered_a_revision().await);
}

#[then("the last request offered the server no page revision")]
async fn offered_no_revision(world: &mut JarWorld) {
    assert!(!world.last_offered_a_revision().await);
}

#[when(expr = "{string} opens a session through the SDK")]
async fn opens_a_session(world: &mut JarWorld, name: String) {
    let base_url = world.base_url().await;
    let client =
        SessionClient::new(&base_url, world.envs[&name].clone()).expect("the client opens");
    world.session = Some(client.open_session().await);
    let opened = world.session.as_ref().expect("an opening");
    let opened = opened.as_ref().expect("a session").clone();
    world.opened.insert(name, opened);
}

#[when(expr = "{string} opens a session through the SDK over the jar taken from the SDK package")]
async fn opens_a_session_over_the_sdk_packages_jar(world: &mut JarWorld, name: String) {
    opens_a_session(world, name).await;
}

#[when("the server asks the next session request for a new CSRF token")]
async fn asks_for_a_new_csrf_token(world: &mut JarWorld) {
    world
        .script(&json!({"op": "refuse", "kind": "csrf", "first": 1, "service": "session"}))
        .await;
}

#[when("the server refuses the next stream without processing it")]
async fn refuses_the_next_stream(world: &mut JarWorld) {
    world
        .script(&json!({"op": "refuse_unprocessed", "first": 1}))
        .await;
}

#[when(expr = "{string} tries to open a session through the SDK")]
async fn tries_to_open_a_session(world: &mut JarWorld, name: String) {
    let base_url = world.base_url().await;
    let client =
        SessionClient::new(&base_url, world.envs[&name].clone()).expect("the client opens");
    world.session = Some(client.open_session().await);
}

#[then(expr = "{string} is refused the session as permission_denied")]
async fn is_refused_the_session(world: &mut JarWorld, _name: String) {
    let session = world.session.as_ref().expect("an opening was tried");
    let refused = session.as_ref().expect_err("the session is refused");
    assert_eq!(refused.connect_code, ConnectCode::PermissionDenied);
}

#[then(expr = "the server refused {int} stream unprocessed")]
async fn the_server_refused_unprocessed(world: &mut JarWorld, count: u64) {
    let refused = world
        .scenario
        .as_ref()
        .expect("a server")
        .op(&json!({"op": "unprocessed"}))
        .await
        .expect("the fixture reads back");
    assert_eq!(refused, Some(Value::from(count)));
}

#[then(expr = "the server saw {int} requests over the jar")]
async fn the_server_saw_requests(world: &mut JarWorld, count: usize) {
    assert_eq!(world.seen().await.len(), count);
}

#[then(
    expr = "the server saw the last two requests carry the CSRF tokens {string} and then {string}"
)]
async fn the_server_saw_the_csrf_tokens(world: &mut JarWorld, first: String, then: String) {
    let seen = world.seen().await;
    let tokens: Vec<&Value> = seen
        .iter()
        .rev()
        .take(2)
        .rev()
        .map(|r| &r["csrf"])
        .collect();
    assert_eq!(tokens, [&Value::from(first), &Value::from(then)]);
}

#[when(expr = "{string} asks who they are through the SDK")]
async fn asks_who_they_are(world: &mut JarWorld, name: String) {
    let base_url = world.base_url().await;
    let client =
        SessionClient::new(&base_url, world.envs[&name].clone()).expect("the client opens");
    world.answer = Some(client.who_am_i().await);
}

#[then(expr = "{string} is answered the session {string} opened")]
async fn is_answered_the_session(world: &mut JarWorld, _name: String, owner: String) {
    let answer = world.answer.as_ref().expect("the caller asked");
    let answered = answer.as_ref().expect("an answer");
    assert!(
        !answered.is_empty(),
        "the server answered an unnamed session"
    );
    assert_eq!(answered, &world.opened[&owner]);
}

#[then(expr = "{string} is answered no session")]
async fn is_answered_no_session(world: &mut JarWorld, _name: String) {
    let answer = world.answer.as_ref().expect("the caller asked");
    assert_eq!(answer.as_ref().expect("an answer"), "");
}

#[then(
    expr = "the server saw the last request carry the cookie of the session {string} opened from the page origin of the server"
)]
async fn the_server_saw_the_cookie_and_origin(world: &mut JarWorld, owner: String) {
    let opened = world.opened[&owner].clone();
    let origin = origin_of(&world.base_url().await);
    let seen = world.seen().await;
    let last = seen.last().expect("the server saw a request");
    assert_eq!(last["cookie"], format!("bw_session={opened}"));
    assert_eq!(last["origin"], origin);
}

#[when(
    expr = "{string} asks through the SDK for a client of the server over a jar of the page origin {string}"
)]
async fn asks_for_a_client_off_the_jars_origin(
    world: &mut JarWorld,
    _name: String,
    origin: String,
) {
    let base_url = world.base_url().await;
    world.refusal = SessionClient::new(&base_url, env_over_a_jar(&origin)).err();
}

#[when(
    expr = "{string} asks through the SDK for a client of an empty base address over a jar of the server's origin"
)]
async fn asks_for_a_client_of_an_empty_base(world: &mut JarWorld, _name: String) {
    let base_url = world.base_url().await;
    world.refusal = SessionClient::new("", env_over_a_jar(&origin_of(&base_url))).err();
}

#[when(
    expr = "{string} asks through the SDK for a client of the server's other address over the jar they hold"
)]
async fn asks_for_a_client_of_the_other_address(world: &mut JarWorld, name: String) {
    let other_url = world.other_url.clone().expect("a server");
    let env = world.envs[&name].clone();
    world.refusal = SessionClient::new(&other_url, env).err();
}

#[when(
    expr = "{string} asks through the SDK for a client of the server over a jar of its address under https"
)]
async fn asks_for_a_client_over_an_https_jar(world: &mut JarWorld, _name: String) {
    let base_url = world.base_url().await;
    world.refusal =
        SessionClient::new(&base_url, env_over_a_jar(&https_origin_of(&base_url))).err();
}

#[then(expr = "the refusal given to {string} names the https origin of the server")]
async fn the_refusal_names_the_https_origin(world: &mut JarWorld, _name: String) {
    let origin = https_origin_of(&world.base_url().await);
    let message = &world.refusal.as_ref().expect("a refusal").message;
    assert!(message.contains(&origin), "{message}");
}

#[then(expr = "{string} is refused the client as invalid_argument")]
async fn is_refused_the_client(world: &mut JarWorld, _name: String) {
    let refused = world.refusal.as_ref().expect("the client is refused");
    assert_eq!(refused.connect_code, ConnectCode::InvalidArgument);
}

#[then(expr = "the refusal given to {string} names the page origin {string}")]
async fn the_refusal_names(world: &mut JarWorld, _name: String, origin: String) {
    let message = &world.refusal.as_ref().expect("a refusal").message;
    assert!(message.contains(&origin), "{message}");
}

#[then(expr = "no request reached the jar's server")]
async fn no_request_reached_the_server(world: &mut JarWorld) {
    assert_eq!(world.seen().await, Vec::<Value>::new());
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_cookie_jar.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<JarWorld>(features)
    .await;
}

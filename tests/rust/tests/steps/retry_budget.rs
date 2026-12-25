// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_retry_budget.feature`: calls
//! through the SDK's call helper, and over `ThrottleRetryTransport`, against
//! Connect servers on loopback.

use std::sync::Arc;
use std::time::{Duration, Instant};

use api_bones::connect::{Idempotency, RetryState, ThrottleRetryTransport};
use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_contract_rust::GetWidgetRequest;
use api_bones_sdk::call::{Attempt, CallEnv};
use api_bones_transport::{CookieJar, HttpTransport};
use buffa_types::google::protobuf::Empty;
use connectrpc::client::ClientConfig;
use connectrpc::{
    ConnectError, ConnectRpcService, RequestContext, Response, Router, Server, Spec, StreamType,
    handler_fn,
};
use cucumber::{given, then, when};

use crate::world::{Arrivals, RetryBudgetWorld};

const SERVICE: &str = "contract.v1.WidgetsService";
const PING: Spec = Spec::client("/contract.v1.WidgetsService/GetWidget", StreamType::Unary);
const RETRY_AFTER_SECONDS: u64 = 2;

/// What a server does with a call, told how many came before it.
type Refuses = fn(usize) -> Option<ConnectError>;

fn unavailable(_: usize) -> Option<ConnectError> {
    Some(ConnectError::unavailable("down"))
}

fn throttles_the_first(earlier: usize) -> Option<ConnectError> {
    (earlier == 0).then(|| {
        let mut refusal = ConnectError::resource_exhausted("slow down");
        refusal.response_headers_mut().insert(
            http::header::RETRY_AFTER,
            http::HeaderValue::from(RETRY_AFTER_SECONDS),
        );
        refusal
    })
}

fn refuses_nothing(_: usize) -> Option<ConnectError> {
    None
}

/// Starts a server that records when each call arrived, and answers its URL.
async fn serve(arrivals: Arrivals, refuses: Refuses) -> String {
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    let addr = bound.local_addr().expect("addr");
    let router = Router::new().route(
        SERVICE,
        "GetWidget",
        handler_fn::<_, _, Empty, Empty, Empty>(move |_: RequestContext, _: Empty| {
            let refusal = {
                let mut arrived = arrivals.lock().expect("arrivals");
                let refusal = refuses(arrived.len());
                arrived.push(Instant::now());
                refusal
            };
            async move { refusal.map_or_else(|| Response::ok(Empty::default()), Err) }
        }),
    );
    // The server ends with the scenario's runtime.
    tokio::spawn(async move {
        bound
            .serve_with_service(ConnectRpcService::new(router))
            .await
            .expect("the server stopped serving");
    });
    format!("http://{addr}")
}

async fn ping(config: ClientConfig, attempt: Attempt) -> Result<(), ConnectError> {
    super::call_refusals::ping_procedure(config, attempt, PING).await
}

/// One call of the client to the server at `url`.
async fn call(env: CallEnv, url: String) -> Result<(), api_bones_sdk::Error> {
    let (config, env) = env.at(&url)?;
    env.call(SERVICE, "GetWidget")
        .unary(Idempotency::Idempotent, move |attempt| {
            ping(config.clone(), attempt)
        })
        .await
}

/// Ends the waiting first call: how it and `later` ended.
async fn settle(
    world: &mut RetryBudgetWorld,
    later: Result<(), api_bones_sdk::Error>,
) -> Vec<Result<(), api_bones_sdk::Error>> {
    let first = world.waiting.take().expect("no first call");
    Vec::from([first.await.expect("the first call ran"), later])
}

fn dialled(url: &str) -> ClientConfig {
    ClientConfig::new(url.parse().expect("a server address"))
}

fn sharing(state: RetryState) -> ThrottleRetryTransport<HttpTransport> {
    ThrottleRetryTransport::new(HttpTransport::h2c()).with_retry_state(state)
}

/// One generated call over `transport` to the server at `url`.
async fn get_widget(
    transport: ThrottleRetryTransport<HttpTransport>,
    url: String,
) -> Result<(), api_bones_sdk::Error> {
    // Called through the client's absolute path: no trait method in scope can
    // stand in for the generated RPC.
    let client = ::api_bones_contract_rust::WidgetsServiceClient::new(transport, dialled(&url));
    ::api_bones_contract_rust::WidgetsServiceClient::get_widget(
        &client,
        GetWidgetRequest::default(),
    )
    .await
    .map(drop)
    .map_err(api_bones_sdk::Error::from)
}

fn client(world: &RetryBudgetWorld) -> CallEnv {
    world.env.clone().expect("no client given")
}

fn sends(world: &RetryBudgetWorld) -> usize {
    world.first.lock().expect("arrivals").len()
}

#[given("a server that answers every budgeted call unavailable")]
async fn given_down(world: &mut RetryBudgetWorld) {
    world.first_url = serve(Arc::clone(&world.first), unavailable).await;
}

#[given(expr = "two earlier calls of one client spent its retry budget in {int} sends")]
async fn given_spent(world: &mut RetryBudgetWorld, expected: usize) {
    world.env = Some(CallEnv::anonymous());
    for _ in 0..2 {
        call(client(world), world.first_url.clone())
            .await
            .expect_err("the server is down");
    }
    assert_eq!(sends(world), expected);
}

#[when("the client makes a later budgeted call")]
async fn when_later(world: &mut RetryBudgetWorld) {
    world.earlier_sends = sends(world);
    let (config, env) = client(world)
        .at(&world.first_url)
        .expect("a loopback origin");
    let outcome = env
        .call(SERVICE, "GetWidget")
        .unary(Idempotency::Idempotent, move |attempt| {
            ping(config.clone(), attempt)
        })
        .await;
    world.outcomes = Vec::from([outcome]);
}

#[when("the client, taking other credentials, makes a later budgeted call")]
async fn when_later_as_another(world: &mut RetryBudgetWorld) {
    let env = client(world).with_credentials(|_: CredentialAsk| async {
        Ok::<_, ConnectError>(Credential {
            identity: Identity {
                subject: "replacement".to_owned(),
                org: "org".to_owned(),
            },
            headers: Vec::new(),
        })
    });
    world.env = Some(env);
    when_later(world).await;
}

#[then("the later budgeted call fails as unavailable")]
fn then_unavailable(world: &mut RetryBudgetWorld) {
    let error = world
        .outcomes
        .first()
        .expect("no call made")
        .as_ref()
        .expect_err("the call did not fail");
    assert_eq!(error.connect_code.as_wire(), "unavailable", "{error:?}");
}

#[then(expr = "the later budgeted call reached the server {int} time(s)")]
fn then_sends(world: &mut RetryBudgetWorld, expected: usize) {
    assert_eq!(sends(world) - world.earlier_sends, expected);
}

#[given("an origin that refuses one call with a Retry-After of 2 seconds")]
async fn given_throttling(world: &mut RetryBudgetWorld) {
    world.first_url = serve(Arc::clone(&world.first), throttles_the_first).await;
}

#[given("a second origin that refuses nothing")]
async fn given_open(world: &mut RetryBudgetWorld) {
    world.second_url = serve(Arc::clone(&world.second), refuses_nothing).await;
}

#[given("a client whose first call to the refusing origin is waiting out that refusal")]
async fn given_waiting(world: &mut RetryBudgetWorld) {
    let refused = Arc::new(tokio::sync::Notify::new());
    let told = Arc::clone(&refused);
    // The observer is told once the client holds the pause.
    world.env = Some(CallEnv::anonymous().with_retry_observer(move |_| told.notify_one()));
    world.waiting = Some(tokio::spawn(call(client(world), world.first_url.clone())));
    tokio::time::timeout(Duration::from_secs(5), refused.notified())
        .await
        .expect("the client never read the refusal");
}

#[given(
    "a throttle retry transport whose first call to the refusing origin is waiting out that refusal"
)]
async fn given_transport_waiting(world: &mut RetryBudgetWorld) {
    let refused = Arc::new(tokio::sync::Notify::new());
    let told = Arc::clone(&refused);
    // The observer is told once the state holds the pause.
    let state = RetryState::default().observed_by(move |_| told.notify_one());
    let transport = sharing(state.clone());
    world.waiting = Some(tokio::spawn(get_widget(
        transport.clone(),
        world.first_url.clone(),
    )));
    world.transport = Some(transport);
    world.retry_state = Some(state);
    tokio::time::timeout(Duration::from_secs(5), refused.notified())
        .await
        .expect("the transport never read the refusal");
}

#[when("the client makes a later call to the refusing origin")]
async fn when_refusing(world: &mut RetryBudgetWorld) {
    let (config, env) = client(world)
        .at(&world.first_url)
        .expect("a loopback origin");
    let later = env
        .call(SERVICE, "GetWidget")
        .unary(Idempotency::Idempotent, move |attempt| {
            ping(config.clone(), attempt)
        })
        .await;
    world.outcomes = settle(world, later).await;
}

#[when("the client, given a cookie jar, makes a later call to the refusing origin")]
async fn when_refusing_with_jar(world: &mut RetryBudgetWorld) {
    let jar = CookieJar::new(&world.first_url).expect("a jar of the server");
    world.env = Some(client(world).with_cookie_jar(Some(jar)));
    when_refusing(world).await;
}

#[when("the client makes a later call to the second origin")]
async fn when_second(world: &mut RetryBudgetWorld) {
    let (config, env) = client(world)
        .at(&world.second_url)
        .expect("a loopback origin");
    let later = env
        .call(SERVICE, "GetWidget")
        .unary(Idempotency::Idempotent, move |attempt| {
            ping(config.clone(), attempt)
        })
        .await;
    world.outcomes = settle(world, later).await;
}

#[when("a later call is made through the same throttle retry transport")]
async fn when_same_transport(world: &mut RetryBudgetWorld) {
    // The held transport, under the retry state it already holds.
    let state = world.retry_state.clone().expect("no retry state given");
    let transport = ::api_bones::connect::ThrottleRetryTransport::with_retry_state(
        world.transport.clone().expect("no transport given"),
        state,
    );
    let later = get_widget(transport, world.first_url.clone()).await;
    world.outcomes = settle(world, later).await;
}

#[when("a later call is made through a second throttle retry transport sharing its retry state")]
async fn when_sharing_transport(world: &mut RetryBudgetWorld) {
    let state = world.retry_state.clone().expect("no retry state given");
    let transport = ::api_bones::connect::ThrottleRetryTransport::with_retry_state(
        ::api_bones::connect::ThrottleRetryTransport::new(HttpTransport::h2c()),
        state,
    );
    let later = get_widget(transport, world.first_url.clone()).await;
    world.outcomes = settle(world, later).await;
}

#[then("both calls succeed")]
fn then_all_served(world: &mut RetryBudgetWorld) {
    assert_eq!(world.outcomes.len(), 2);
    for outcome in &world.outcomes {
        assert!(outcome.is_ok(), "{outcome:?}");
    }
}

/// When the refusing origin refused.
fn refused_at(world: &RetryBudgetWorld) -> Instant {
    world.first.lock().expect("arrivals")[0]
}

#[then("the second origin was called while the refusal's wait was running")]
fn then_not_held(world: &mut RetryBudgetWorld) {
    let arrived = world.second.lock().expect("arrivals")[0];
    let after = arrived.duration_since(refused_at(world));
    assert!(
        after < Duration::from_secs(RETRY_AFTER_SECONDS),
        "{after:?}"
    );
}

#[then("the refusing origin was next called while the refusal's wait was running")]
fn then_released(world: &mut RetryBudgetWorld) {
    let refused = refused_at(world);
    let arrived = world.first.lock().expect("arrivals");
    // The later call, then the replay of the first one.
    assert_eq!(arrived.len(), 3);
    let after = arrived[1].duration_since(refused);
    assert!(
        after < Duration::from_secs(RETRY_AFTER_SECONDS),
        "{after:?}"
    );
}

#[then(expr = "the refusing origin was next called no sooner than {int} ms after the refusal")]
fn then_held(world: &mut RetryBudgetWorld, millis: u64) {
    let refused = refused_at(world);
    let arrived = world.first.lock().expect("arrivals");
    // The replay of the first call and the later one.
    assert_eq!(arrived.len(), 3);
    for at in &arrived[1..] {
        let after = at.duration_since(refused);
        assert!(after >= Duration::from_millis(millis), "{after:?}");
    }
}

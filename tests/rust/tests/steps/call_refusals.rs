// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_call_credential_refusals.feature`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use api_bones::connect::Idempotency;
use api_bones_batch::{Credential, CredentialAsk, CredentialFuture, CredentialSource, Identity};
use api_bones_page::{
    CanonicalPagedRequest, ListResponse, PageInfo, PageOptions, PagedRequest, PagedResponse,
};
use api_bones_rt::{BoxFuture, BoxStream};
use api_bones_sdk::call::{Attempt, CallEnv, PageSend};
use api_bones_transport::HttpTransport;
use buffa_types::google::protobuf::{Empty, EmptyView};
use connectrpc::client::{ClientConfig, call_unary};
use connectrpc::{
    ConnectError, ConnectRpcService, RequestContext, Response, Router, Server, ServiceStream, Spec,
    StreamType, handler_fn, streaming_handler_fn,
};
use cucumber::{given, then, when};

use crate::world::CallRefusalWorld;

const SERVICE: &str = "probe.v1.Probe";
const LIST: Spec = Spec::client("/probe.v1.Probe/List", StreamType::Unary);
const PING: Spec = Spec::client("/probe.v1.Probe/Ping", StreamType::Unary);
const WATCH: Spec = Spec::client("/probe.v1.Probe/Watch", StreamType::ServerStream);

/// A source holding one credential that claims no refusal as its credential's,
/// counting the renewals it was asked for.
struct Disclaiming(Arc<AtomicUsize>);

impl CredentialSource for Disclaiming {
    fn current(&self, ask: CredentialAsk) -> CredentialFuture<'_> {
        self.0.fetch_add(usize::from(ask.refresh), Ordering::SeqCst);
        let bearer = format!("Bearer {SERVICE}-{}", std::process::id());
        Box::pin(std::future::ready(Ok(Credential {
            identity: Identity {
                subject: "ada".to_owned(),
                org: "acme".to_owned(),
            },
            headers: vec![("authorization".to_owned(), bearer.into_bytes())],
        })))
    }

    fn refuses_credential(&self, _: &ConnectError) -> bool {
        false
    }
}

#[derive(Clone)]
struct ListRequest;

impl PagedRequest for ListRequest {
    fn set_page(&mut self, _cursor: &str, _page_size: Option<u32>) {}
}

impl CanonicalPagedRequest for ListRequest {
    fn encode(&self) -> Vec<u8> {
        b"probes".to_vec()
    }
}

/// The one page of the list, under the revision `r1`.
struct ListPage;

impl PagedResponse for ListPage {
    type Item = u32;

    fn encoded_len(_: &u32) -> usize {
        1
    }

    fn split(self) -> (Vec<u32>, PageInfo) {
        let info = PageInfo {
            next_cursor: String::new(),
            revision: "r1".to_owned(),
            total: None,
        };
        (vec![1], info)
    }
}

#[given(expr = "a server that refuses a call as unauthenticated saying {string}")]
async fn given_refusing_server(world: &mut CallRefusalWorld, message: String) {
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    let addr = bound.local_addr().expect("addr");
    let (pings, ping_says) = (world.sends.clone(), message.clone());
    let (watches, watch_says) = (world.sends.clone(), message.clone());
    let (lists, list_says) = (world.sends.clone(), message);
    let listed = AtomicUsize::new(0);
    let router = Router::new()
        .route(
            SERVICE,
            "List",
            // The first list is answered; every later one is refused.
            handler_fn::<_, _, Empty, Empty, Empty>(move |_: RequestContext, _: Empty| {
                let refusal = (listed.fetch_add(1, Ordering::SeqCst) > 0).then(|| {
                    lists.fetch_add(1, Ordering::SeqCst);
                    ConnectError::unauthenticated(list_says.clone())
                });
                async move { refusal.map_or_else(|| Response::ok(Empty::default()), Err) }
            }),
        )
        .route(
            SERVICE,
            "Ping",
            handler_fn::<_, _, Empty, Empty, Empty>(move |_: RequestContext, _: Empty| {
                pings.fetch_add(1, Ordering::SeqCst);
                let refusal = ConnectError::unauthenticated(ping_says.clone());
                async move { Err::<Response<Empty>, _>(refusal) }
            }),
        )
        .route_server_stream(
            SERVICE,
            "Watch",
            streaming_handler_fn::<_, _, Empty, Empty, Empty>(
                move |_: RequestContext, _: Empty| {
                    watches.fetch_add(1, Ordering::SeqCst);
                    let refusal = ConnectError::unauthenticated(watch_says.clone());
                    async move { Err::<Response<ServiceStream<Empty>>, _>(refusal) }
                },
            ),
        );
    // The server ends with the scenario's runtime.
    tokio::spawn(async move {
        bound
            .serve_with_service(ConnectRpcService::new(router))
            .await
            .expect("the refusing server stopped serving");
    });
    world.base_url = format!("http://{addr}");
}

#[given("a caller whose credential source claims no refusal and whose cache holds a list")]
async fn given_caller(world: &mut CallRefusalWorld) {
    let told = world.told.clone();
    let unbound = CallEnv::new(Disclaiming(world.renewals.clone()))
        .on_unauthenticated(Arc::new(move || {
            told.fetch_add(1, Ordering::SeqCst);
        }))
        .with_revision_cache(world.cache.clone());
    let (config, env) = unbound.at(&world.base_url).expect("a loopback server");
    walk_list(&env, config).await;
    assert!(!world.cache.is_empty(), "the walk held its page");
    world.env = Some(unbound);
}

/// Walks the whole list, which leaves its page in the caller's cache.
async fn walk_list(env: &CallEnv, config: ClientConfig) {
    let list = env.call(SERVICE, "List").list(
        Idempotency::NoSideEffects,
        ListRequest,
        list_send(config),
        one_page(),
    );
    while list.next().await.expect("a page").is_some() {}
}

/// Sends one page of the list to the server of `config`.
fn list_send(config: ClientConfig) -> PageSend<ListRequest, ListPage> {
    Arc::new(
        move |(_, attempt): (ListRequest, Attempt)| -> BoxFuture<'static, _> {
            let options = attempt.options();
            let transport = attempt.transport(HttpTransport::h2c());
            let config = config.clone();
            Box::pin(async move {
                call_unary::<_, Empty, EmptyView>(
                    &transport,
                    &config,
                    LIST,
                    Empty::default(),
                    options?,
                )
                .await?;
                Ok(ListResponse {
                    body: ListPage,
                    not_modified: false,
                })
            })
        },
    )
}

fn one_page() -> PageOptions {
    PageOptions {
        prefetch: 0,
        ..PageOptions::default()
    }
}

/// Sends the unary call to the server of `config`.
async fn ping(config: ClientConfig, attempt: Attempt) -> Result<(), ConnectError> {
    ping_procedure(config, attempt, PING).await
}

/// Sends the unary `procedure` with `attempt` to the server of `config`.
pub(super) async fn ping_procedure(
    config: ClientConfig,
    attempt: Attempt,
    procedure: Spec,
) -> Result<(), ConnectError> {
    let options = attempt.options()?;
    let transport = attempt.transport(HttpTransport::h2c());
    call_unary::<_, Empty, EmptyView>(&transport, &config, procedure, Empty::default(), options)
        .await
        .map(drop)
}

/// Opens the stream on the server of `config`.
async fn watch(
    config: ClientConfig,
    attempt: Attempt,
) -> Result<BoxStream<'static, Result<(), ConnectError>>, ConnectError> {
    let options = attempt.options();
    let transport = attempt.transport(HttpTransport::h2c());
    empty_stream!(transport, config, WATCH, options).map(|items| Box::pin(items) as BoxStream<_>)
}

#[when("the caller lists again")]
async fn when_list(world: &mut CallRefusalWorld) {
    let (config, env) = world
        .env
        .as_ref()
        .expect("no caller given")
        .at(&world.base_url)
        .expect("a loopback server");
    world.outcome = Some(
        env.call(SERVICE, "List")
            .list(
                Idempotency::NoSideEffects,
                ListRequest,
                list_send(config),
                one_page(),
            )
            .next()
            .await
            .map(drop),
    );
}

#[when("the caller makes a unary call")]
async fn when_unary(world: &mut CallRefusalWorld) {
    let (config, env) = world
        .env
        .as_ref()
        .expect("no caller given")
        .at(&world.base_url)
        .expect("a loopback server");
    world.outcome = Some(
        env.call(SERVICE, "Ping")
            .unary(Idempotency::NoSideEffects, move |attempt| {
                ping(config.clone(), attempt)
            })
            .await,
    );
}

#[when("the caller opens a stream and reads it")]
async fn when_stream(world: &mut CallRefusalWorld) {
    let (config, env) = world
        .env
        .as_ref()
        .expect("no caller given")
        .at(&world.base_url)
        .expect("a loopback server");
    let opened = env
        .call(SERVICE, "Watch")
        .stream(Idempotency::NoSideEffects, move |attempt| {
            watch(config.clone(), attempt)
        })
        .await;
    world.outcome = Some(match opened {
        Ok(stream) => stream.next().await.map(drop),
        Err(error) => Err(error),
    });
}

#[then(expr = "the call fails with the server's refusal {string}")]
fn then_refusal(world: &mut CallRefusalWorld, message: String) {
    let outcome = world.outcome.as_ref().expect("no call made");
    let error = outcome.as_ref().expect_err("the call did not fail");
    assert_eq!(error.connect_code.as_wire(), "unauthenticated", "{error:?}");
    assert_eq!(error.message, message);
}

#[then(expr = "the server was sent the refused call {int} time(s)")]
fn then_sends(world: &mut CallRefusalWorld, sends: usize) {
    assert_eq!(world.sends.load(Ordering::SeqCst), sends);
}

#[then(expr = "the credential source was asked to renew {int} time(s)")]
fn then_renewals(world: &mut CallRefusalWorld, renewals: usize) {
    assert_eq!(world.renewals.load(Ordering::SeqCst), renewals);
}

#[then("the host was not told the session ended")]
fn then_not_told(world: &mut CallRefusalWorld) {
    assert_eq!(world.told.load(Ordering::SeqCst), 0);
}

#[then("the caller's cached list is still held")]
fn then_cache_held(world: &mut CallRefusalWorld) {
    assert!(!world.cache.is_empty(), "the caller's slot was dropped");
}

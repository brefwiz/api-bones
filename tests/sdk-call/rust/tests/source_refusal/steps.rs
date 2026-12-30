// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../features/sdk_source_refusal.feature`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use api_bones::connect::Idempotency;
use api_bones_batch::{
    Credential, CredentialAsk, CredentialFuture, CredentialGuard, CredentialSource, Identity,
    RefreshFlights, Refreshed, is_honoured_refusal, source_refusal,
};
use api_bones_contract_rust::counting_widgets::widget_routes;
use api_bones_contract_rust::{
    GetWidgetRequest, GetWidgetResponse, ListRequest, ListResponse, NumbersServiceClient,
    PageResponse,
};
use api_bones_page::{PageOptions, RevisionCache};
use api_bones_sdk::call::{Attempt, CallEnv, ListResponse as Listing, PageSend};
use api_bones_test_service_l2::WidgetsClient;
use api_bones_transport::HttpTransport;
use connectrpc::client::ClientConfig;
use connectrpc::{
    ConnectError, ConnectRpcService, ErrorCode, RequestContext, Response, Router, Server,
    handler_fn,
};
use cucumber::{given, then, when};
use http::HeaderValue;
use http::header::RETRY_AFTER;

use crate::world::SourceRefusalWorld;

const NUMBERS: &str = "contract.v1.NumbersService";
const WIDGETS: &str = "contract.v1.WidgetsService";

/// How the source of a scenario answers a read.
enum Answer {
    /// Every read is refused with a marked refusal.
    Every(ErrorCode, String),
    /// Every read fails with an error the source does not mark.
    Unmarked(String),
    /// A renewal is refused with a marked refusal.
    Renewal(ErrorCode, String),
    /// Every read returns what renewing another, refusing, source came to.
    PassedOn(String),
    /// Once a request was sent, a read is refused with a marked refusal that
    /// names a wait in seconds.
    OnceSent(ErrorCode, String, u64),
    /// Once switched on and the server received that many requests, every
    /// read is refused with a marked refusal.
    SwitchedOn(ErrorCode, String, usize),
}

/// A source that refuses as `answer` says, counting what it was asked.
struct Refusing {
    answer: Answer,
    sends: Arc<AtomicUsize>,
    renewals: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
    armed: Arc<AtomicBool>,
}

fn credential() -> Credential {
    Credential {
        identity: Identity {
            subject: "ada".to_owned(),
            org: "acme".to_owned(),
        },
        headers: vec![(
            "authorization".to_owned(),
            b"Bearer source-refusal".to_vec(),
        )],
    }
}

impl Refusing {
    /// Why the read `ask` asks for is refused, when it is.
    async fn refusal(&self, ask: CredentialAsk) -> Option<ConnectError> {
        match &self.answer {
            Answer::Every(code, message) => {
                Some(source_refusal(ConnectError::new(*code, message.clone())))
            }
            Answer::Unmarked(message) => Some(ConnectError::internal(message.clone())),
            Answer::Renewal(code, message) => ask
                .refresh
                .then(|| source_refusal(ConnectError::new(*code, message.clone()))),
            Answer::PassedOn(message) => Some(self.passed_on(message.clone()).await),
            Answer::OnceSent(code, message, seconds) => (self.sends.load(Ordering::SeqCst) > 0)
                .then(|| {
                    let mut refusal = ConnectError::new(*code, message.clone());
                    refusal
                        .response_headers_mut()
                        .insert(RETRY_AFTER, HeaderValue::from(*seconds));
                    source_refusal(refusal)
                }),
            Answer::SwitchedOn(code, message, after) => (self.armed.load(Ordering::SeqCst)
                && self.sends.load(Ordering::SeqCst) >= *after)
                .then(|| source_refusal(ConnectError::new(*code, message.clone()))),
        }
    }

    /// The error a renewal of another source ends with, which refuses it with
    /// a marked refusal saying `message`.
    async fn passed_on(&self, message: String) -> ConnectError {
        let inner: Arc<dyn CredentialSource> = Arc::new(Self {
            answer: Answer::Renewal(ErrorCode::PermissionDenied, message),
            sends: Arc::default(),
            renewals: Arc::default(),
            refused: Arc::default(),
            armed: Arc::default(),
        });
        let held = credential();
        let guard = CredentialGuard::capture(&held).expect("a credential that names its caller");
        let renewal = RefreshFlights::default()
            .refresh(&guard, &inner, &held)
            .await;
        let error = match renewal {
            Ok(Refreshed::Ended {
                error: Some(error), ..
            })
            | Err(error) => error,
            Ok(_) => panic!("the inner source did not refuse the renewal"),
        };
        assert!(is_honoured_refusal(&error), "{error:?}");
        error
    }
}

impl CredentialSource for Refusing {
    fn current(&self, ask: CredentialAsk) -> CredentialFuture<'_> {
        self.renewals
            .fetch_add(usize::from(ask.refresh), Ordering::SeqCst);
        Box::pin(async move {
            match self.refusal(ask).await {
                Some(refusal) => {
                    self.refused.fetch_add(1, Ordering::SeqCst);
                    Err(refusal)
                }
                None => Ok(credential()),
            }
        })
    }
}

fn code(wire: &str) -> ErrorCode {
    match wire {
        "permission_denied" => ErrorCode::PermissionDenied,
        "unauthenticated" => ErrorCode::Unauthenticated,
        "resource_exhausted" => ErrorCode::ResourceExhausted,
        other => panic!("no scenario refuses as {other}"),
    }
}

fn refusing(world: &SourceRefusalWorld, answer: Answer) -> Refusing {
    Refusing {
        answer,
        sends: world.sends.clone(),
        renewals: world.renewals.clone(),
        refused: world.refused_reads.clone(),
        armed: world.armed.clone(),
    }
}

fn source(world: &mut SourceRefusalWorld, answer: Answer) {
    let told = world.told.clone();
    let env = CallEnv::new(refusing(world, answer)).on_unauthenticated(Arc::new(move || {
        told.fetch_add(1, Ordering::SeqCst);
    }));
    world.env = Some(env);
}

#[given("a server that counts the requests of a caller")]
async fn given_server(world: &mut SourceRefusalWorld) {
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    let addr = bound.local_addr().expect("addr");
    let (sends, next) = (world.sends.clone(), world.next.clone());
    let router = Router::new().route(
        WIDGETS,
        "GetWidget",
        handler_fn::<_, _, GetWidgetRequest, GetWidgetResponse, GetWidgetResponse>(
            move |_: RequestContext, _: GetWidgetRequest| {
                sends.fetch_add(1, Ordering::SeqCst);
                let scripted = next.lock().unwrap_or_else(PoisonError::into_inner).take();
                async move {
                    scripted.map_or_else(
                        || Response::ok(GetWidgetResponse::default()),
                        |code| Err(ConnectError::new(code, "the server refused the request")),
                    )
                }
            },
        ),
    );
    let (sends, armed) = (world.sends.clone(), world.armed.clone());
    let router = router.route(
        NUMBERS,
        "List",
        handler_fn::<_, _, ListRequest, ListResponse, ListResponse>(
            move |_: RequestContext, request: ListRequest| {
                let nth = sends.fetch_add(1, Ordering::SeqCst) + 1;
                // A source that is switched on refuses the retry this causes.
                let turned_away = armed.load(Ordering::SeqCst) && nth == 2;
                async move {
                    if turned_away {
                        return Err(ConnectError::new(ErrorCode::Unavailable, "try again"));
                    }
                    let first = request
                        .page
                        .as_option()
                        .is_none_or(|page| page.cursor.is_empty());
                    Response::ok(ListResponse {
                        items: vec![if first { 1 } else { 2 }],
                        page: buffa::MessageField::some(PageResponse {
                            next_cursor: if first { "c1" } else { "" }.to_owned(),
                            revision: "r1".to_owned(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    })
                }
            },
        ),
    );
    let router = widget_routes(router, world.sends.clone(), world.revisions_asked.clone());
    // The server ends with the scenario's runtime.
    tokio::spawn(async move {
        bound
            .serve_with_service(ConnectRpcService::new(router))
            .await
            .expect("the counting server stopped serving");
    });
    world.base_url = format!("http://{addr}");
}

fn script(world: &SourceRefusalWorld, code: ErrorCode) {
    *world.next.lock().unwrap_or_else(PoisonError::into_inner) = Some(code);
}

#[given("the server refuses the next request of that caller as unauthenticated")]
fn given_unauthenticated(world: &mut SourceRefusalWorld) {
    script(world, ErrorCode::Unauthenticated);
}

#[given("the server is unavailable for the next request of that caller")]
fn given_unavailable(world: &mut SourceRefusalWorld) {
    script(world, ErrorCode::Unavailable);
}

#[given(
    expr = "a credential source that marks its refusal of every read as {string} saying {string}"
)]
fn given_every(world: &mut SourceRefusalWorld, refused_as: String, message: String) {
    source(world, Answer::Every(code(&refused_as), message));
}

#[given(expr = "a credential source that fails every read saying {string}")]
fn given_unmarked(world: &mut SourceRefusalWorld, message: String) {
    source(world, Answer::Unmarked(message));
}

#[given(expr = "a credential source that marks its refusal to renew as {string} saying {string}")]
fn given_renewal(world: &mut SourceRefusalWorld, refused_as: String, message: String) {
    source(world, Answer::Renewal(code(&refused_as), message));
}

#[given(
    expr = "a credential source that passes on the marked refusal of another source saying {string}"
)]
fn given_passed_on(world: &mut SourceRefusalWorld, message: String) {
    source(world, Answer::PassedOn(message));
}

#[given(
    expr = "a credential source that marks its refusal, once a request was sent, as {string} saying {string} with a wait of {int} second(s)"
)]
fn given_once_sent(
    world: &mut SourceRefusalWorld,
    refused_as: String,
    message: String,
    seconds: u64,
) {
    source(world, Answer::OnceSent(code(&refused_as), message, seconds));
}

#[when("the caller reads through the refusing source")]
async fn when_read(world: &mut SourceRefusalWorld) {
    let client = api_bones_test_service_l2::WidgetsClient::new(
        &world.base_url,
        world.env.clone().expect("no credential source given"),
    )
    .expect("a loopback server");
    world.outcome = Some(client.get_widget("w1".to_owned()).await.map(drop));
}

fn failure(answer: Option<&Result<(), api_bones_sdk::Error>>) -> &api_bones_sdk::Error {
    let outcome = answer.expect("no call made");
    outcome.as_ref().expect_err("the call did not fail")
}

#[then(expr = "the caller is refused as {string} saying {string}")]
#[then(expr = "every batched widget is refused as {string} saying {string}")]
#[then(expr = "the list of parts is refused as {string} saying {string}")]
fn then_refused(world: &mut SourceRefusalWorld, refused_as: String, message: String) {
    assert_eq!(
        failure(world.outcome.as_ref()).connect_code.as_wire(),
        refused_as,
        "{:?}",
        world.outcome
    );
    assert_eq!(
        failure(world.outcome.as_ref()).message,
        message,
        "{:?}",
        world.outcome
    );
}

#[then(expr = "the caller is told {string} without the words {string}")]
fn then_told_without(world: &mut SourceRefusalWorld, emitted: String, words: String) {
    assert_eq!(
        failure(world.outcome.as_ref()).code,
        emitted,
        "{:?}",
        world.outcome
    );
    assert!(
        !failure(world.outcome.as_ref()).message.contains(&words),
        "{:?}",
        world.outcome
    );
}

#[then(expr = "the caller is told to wait {int} second(s)")]
fn then_wait(world: &mut SourceRefusalWorld, seconds: u64) {
    assert_eq!(
        failure(world.outcome.as_ref()).retry_after(),
        Some(Duration::from_secs(seconds))
    );
}

#[then(expr = "the server received {int} request(s) of that caller")]
fn then_received(world: &mut SourceRefusalWorld, requests: usize) {
    assert_eq!(world.sends.load(Ordering::SeqCst), requests);
}

#[then(expr = "the refusing source was asked to renew {int} time(s)")]
fn then_renewals(world: &mut SourceRefusalWorld, renewals: usize) {
    assert_eq!(world.renewals.load(Ordering::SeqCst), renewals);
}

#[then(expr = "the refusing source refused {int} read(s)")]
fn then_refused_reads(world: &mut SourceRefusalWorld, reads: usize) {
    assert_eq!(world.refused_reads.load(Ordering::SeqCst), reads);
}

#[then("the refusing source's host heard of no ended session")]
fn then_not_told(world: &mut SourceRefusalWorld) {
    assert_eq!(world.told.load(Ordering::SeqCst), 0);
}

/// Sends one page request of the list to the server of `config`.
fn list_send(config: ClientConfig) -> PageSend<ListRequest, ListResponse> {
    Arc::new(move |(request, attempt): (ListRequest, Attempt)| {
        let config = config.clone();
        Box::pin(async move {
            let options = attempt.options()?;
            let client = NumbersServiceClient::new(attempt.transport(HttpTransport::h2c()), config);
            let body = client
                .list_with_options(request, options)
                .await?
                .into_owned();
            Ok(Listing {
                body,
                not_modified: false,
            })
        })
    })
}

/// The list walked through the call helper of the world's env, reading
/// `ahead` pages ahead.
fn walk(world: &SourceRefusalWorld, ahead: u8) -> api_bones_sdk::ListCall<u32> {
    let config = world.config.clone().expect("a bound env");
    world
        .env
        .as_ref()
        .expect("no credential source given")
        .call(NUMBERS, "List")
        .list(
            Idempotency::NoSideEffects,
            ListRequest::default(),
            list_send(config),
            PageOptions::default(),
        )
        .with_prefetch(ahead)
}

#[given(
    expr = "a cached list of two pages read through a source that marks its refusal, once switched on and {int} requests were sent, as {string} saying {string}"
)]
async fn given_cached_list(
    world: &mut SourceRefusalWorld,
    after: usize,
    refused_as: String,
    message: String,
) {
    source(world, Answer::SwitchedOn(code(&refused_as), message, after));
    let (config, env) = world
        .env
        .take()
        .expect("the source was just given")
        .at(&world.base_url)
        .expect("a loopback server");
    let cache = RevisionCache::default();
    world.env = Some(env.with_revision_cache(cache.clone()));
    world.config = Some(config);
    world.cache = Some(cache.clone());
    let pages = walk(world, 0);
    while pages.next().await.expect("the list is read").is_some() {}
    assert!(!cache.is_empty(), "the list was not cached");
    world.sends.store(0, Ordering::SeqCst);
}

#[when(
    "the caller reads the list a page ahead, its second page once the source refused, after the server turned that page away"
)]
async fn when_read_ahead(world: &mut SourceRefusalWorld) {
    world.armed.store(true, Ordering::SeqCst);
    let pages = walk(world, 1);
    let first = pages.next().await.expect("page 1").expect("a page");
    assert_eq!(&*first.items, &[1]);
    refused_ahead(world).await;
    world.outcome = Some(pages.next().await.map(drop));
}

/// Waits until the source refused the page fetched ahead.
async fn refused_ahead(world: &SourceRefusalWorld) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while world.refused_reads.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the source never refused the page fetched ahead");
}

#[then("the caller's list cache holds nothing")]
fn then_cache_holds_nothing(world: &mut SourceRefusalWorld) {
    assert!(world.cache.as_ref().expect("a list cache").is_empty());
}

/// The widgets client of the caller.
fn widgets(world: &SourceRefusalWorld) -> WidgetsClient {
    let env = world.env.clone().expect("no credential source given");
    WidgetsClient::new(&world.base_url, env).expect("a loopback server")
}

/// Lists every part of a widget through the widgets client of the caller.
///
/// # Errors
/// The error the list ended with.
async fn list_parts(world: &SourceRefusalWorld) -> Result<(), api_bones_sdk::Error> {
    let list = widgets(world).list_widget_parts("w1".to_owned(), None);
    list.collect_all().await.map(drop)
}

fn last_revision_asked(world: &SourceRefusalWorld) -> String {
    let asked = world
        .revisions_asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    asked.last().expect("no list reached the server").clone()
}

#[given(
    expr = "a batched widgets client, its list of parts cached, whose credential source marks its refusal, once switched on and the server received {int} request(s), as {string} saying {string}"
)]
async fn given_batched(
    world: &mut SourceRefusalWorld,
    after: usize,
    refused_as: String,
    message: String,
) {
    source(world, Answer::SwitchedOn(code(&refused_as), message, after));
    let env = world.env.take().expect("the source was just given");
    world.env = Some(env.with_revision_cache(RevisionCache::default()));
    for _ in 0..2 {
        list_parts(world).await.expect("the parts are listed");
    }
    assert_eq!(
        last_revision_asked(world),
        "\"r1\"",
        "the list was not cached"
    );
    world.sends.store(0, Ordering::SeqCst);
}

#[when("the caller batch-reads widgets while the source refuses")]
async fn when_widgets_refused(world: &mut SourceRefusalWorld) {
    world.armed.store(true, Ordering::SeqCst);
    let client = widgets(world);
    let ids = vec!["w1".to_owned(), "w2".to_owned()];
    world.outcome = Some(client.batch_get_widgets(ids).next().await.map(drop));
}

#[when("the caller lists the parts while the source refuses")]
async fn when_parts_refused(world: &mut SourceRefusalWorld) {
    world.armed.store(true, Ordering::SeqCst);
    let client = widgets(world);
    let list = client.list_widget_parts("w1".to_owned(), None);
    world.outcome = Some(list.next().await.map(drop));
}

#[when(
    "the caller lists two pages of parts a page ahead, reading the second once the source answers again"
)]
async fn when_parts_ahead(world: &mut SourceRefusalWorld) {
    world.armed.store(true, Ordering::SeqCst);
    let client = widgets(world);
    let list = client.list_widget_parts("w2".to_owned(), None);
    let pages = list.with_prefetch(1);
    pages.next().await.expect("page 1").expect("a page");
    refused_ahead(world).await;
    world.armed.store(false, Ordering::SeqCst);
    world.outcome = Some(pages.next().await.map(drop));
}

#[then("the next list of parts carries no if-none-match")]
async fn then_no_revision(world: &mut SourceRefusalWorld) {
    world.armed.store(false, Ordering::SeqCst);
    world.sends.store(0, Ordering::SeqCst);
    list_parts(world).await.expect("the parts are listed again");
    assert_eq!(world.sends.load(Ordering::SeqCst), 1);
    assert_eq!(last_revision_asked(world), "");
}

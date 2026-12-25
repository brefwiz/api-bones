// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Paging on a service that declares no batch method, served by a real
//! in-process connectrpc server and called through the generated client.
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::support::serve_loopback;
use crate::world::{BearerTransport, SeenListRequest, UnbatchedPagingWorld};
use api_bones_batch::{Batched, Paged};
use api_bones_contract_rust::{
    AppendEntryRequest, AppendEntryResponse, FieldsServiceClient, JournalService,
    JournalServiceClient, JournalServiceExt, JournalServiceLists, ListEntriesRequest,
    ListEntriesResponse, ListIdempotentRequest, ListIdempotentResponse, ListNoSideEffectsRequest,
    ListNoSideEffectsResponse, ListRequest, ListResponse, NumbersService, NumbersServiceClient,
    NumbersServiceExt, NumbersServiceLists, PageResponse,
};
use api_bones_page::{CacheIdentity, IdentityFn, PageErrorKind, PageOptions, RevisionCache};
use api_bones_transport::HttpTransport;
use connectrpc::client::ClientConfig;
use connectrpc::{
    ConnectError, ErrorCode, RequestContext, Response, Router, ServiceRequest, ServiceResult,
};
use cucumber::{given, then, when};
use futures_util::StreamExt;

/// Serves the configured pages; the cursor `cN` names page `N`. A request that
/// asks to revalidate the complete chain at its revision is answered not
/// modified, as the platform's list services do.
#[derive(Clone)]
struct PagedNumbers {
    pages: Arc<Vec<Vec<u32>>>,
    requests: Arc<std::sync::atomic::AtomicUsize>,
    seen: Arc<Mutex<Vec<SeenListRequest>>>,
}

enum Answer {
    Page(Vec<u32>, PageResponse),
    NotModified,
}

fn header(ctx: &RequestContext, name: &str) -> String {
    ctx.header(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

impl PagedNumbers {
    fn answer(&self, ctx: &RequestContext, cursor: &str) -> Answer {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let asked = SeenListRequest {
            authorization: header(ctx, "authorization"),
            list_cache: header(ctx, "bones-list-cache"),
            if_none_match: header(ctx, "if-none-match"),
        };
        let revalidating =
            cursor.is_empty() && asked.list_cache == "1" && asked.if_none_match == "\"r1\"";
        self.seen.lock().expect("seen").push(asked);
        if revalidating {
            return Answer::NotModified;
        }
        let index = cursor
            .strip_prefix('c')
            .and_then(|index| index.parse::<usize>().ok())
            .unwrap_or(0);
        let next_cursor = if index + 1 < self.pages.len() {
            format!("c{}", index + 1)
        } else {
            String::new()
        };
        Answer::Page(
            self.pages.get(index).cloned().unwrap_or_default(),
            PageResponse {
                next_cursor,
                revision: "r1".into(),
                ..Default::default()
            },
        )
    }
}

/// The `$response` message of the list RPC that was called, or the not
/// modified confirmation the revalidating request asked for.
macro_rules! listed {
    ($service:expr, $ctx:expr, $request:expr, $response:ident) => {{
        let cursor = $request
            .to_owned_message()
            .page
            .into_option()
            .unwrap_or_default()
            .cursor;
        match $service.answer(&$ctx, &cursor) {
            Answer::NotModified => {
                Ok(Response::new($response::default()).with_header("bones-not-modified", "1"))
            }
            Answer::Page(items, page) => Response::ok($response {
                items,
                page: page.into(),
                ..Default::default()
            }),
        }
    }};
}

impl NumbersService for PagedNumbers {
    async fn list_no_side_effects<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListNoSideEffectsRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<ListNoSideEffectsResponse> + Send + use<'a>> {
        listed!(self, ctx, request, ListNoSideEffectsResponse)
    }

    async fn list_idempotent<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListIdempotentRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<ListIdempotentResponse> + Send + use<'a>> {
        listed!(self, ctx, request, ListIdempotentResponse)
    }

    async fn list<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<ListResponse> + Send + use<'a>> {
        listed!(self, ctx, request, ListResponse)
    }
}

fn numbers(list: &str) -> Vec<u32> {
    list.split(',')
        .filter(|number| !number.is_empty())
        .map(|number| number.parse().expect("a number"))
        .collect()
}

#[given(expr = "a list-only service whose pages are {string}")]
fn given_pages(world: &mut UnbatchedPagingWorld, pages: String) {
    world.pages = pages.split('|').map(numbers).collect();
}

/// Starts the list service for the pages the world holds and names its client
/// configuration.
async fn serve_pages(world: &mut UnbatchedPagingWorld) -> ClientConfig {
    let service = PagedNumbers {
        pages: Arc::new(world.pages.clone()),
        requests: world.requests.clone(),
        seen: world.seen.clone(),
    };
    let router = NumbersServiceExt::register(Arc::new(service), Router::new());
    let (server, address) = serve_loopback(router).await;
    world.server = Some(server);
    ClientConfig::new(format!("http://{address}").parse().expect("a loopback uri"))
}

#[when("the caller reads every item of the list-only service through its platform client")]
async fn when_read_items(world: &mut UnbatchedPagingWorld) {
    let config = serve_pages(world).await;
    let client = Batched::anonymous(NumbersServiceClient::new(HttpTransport::h2c(), config))
        .expect("a list-only client binds without a batch method");
    let results: Vec<_> = api_bones_page::ListCall::items(
        client.list_no_side_effects(ListNoSideEffectsRequest::default()),
    )
    .collect()
    .await;
    world.items = results
        .into_iter()
        .map(|item| item.expect("every page is delivered"))
        .collect();
}

#[given(expr = "a client whose transport carries the credential of {string}")]
async fn given_own_client(world: &mut UnbatchedPagingWorld, who: String) {
    world.config = Some(serve_pages(world).await);
    *world.who.lock().expect("who") = who;
}

#[given(
    expr = "a client whose transport carries the credential of {string} and whose caller holds a list cache"
)]
async fn given_cached_client(world: &mut UnbatchedPagingWorld, who: String) {
    world.config = Some(serve_pages(world).await);
    *world.who.lock().expect("who") = who;
    world.cache = Some(RevisionCache::default());
}

/// The paged client over the world's service, holding the world's list cache
/// under an identity source that answers until the world takes it down.
fn own_paged_client(
    world: &UnbatchedPagingWorld,
) -> Paged<NumbersServiceClient<BearerTransport<HttpTransport>>> {
    let transport = BearerTransport {
        inner: HttpTransport::h2c(),
        who: world.who.clone(),
    };
    let generated = NumbersServiceClient::new(transport, world.config.clone().expect("a service"));
    match world.cache.clone() {
        Some(cache) => {
            let who = world.who.clone();
            let down = world.source_down.clone();
            let identity: IdentityFn = Arc::new(move |()| {
                let answer = if down.load(Ordering::SeqCst) {
                    Err(ConnectError::unavailable("the identity source is down"))
                } else {
                    let who = who.lock().expect("who").clone();
                    Ok(CacheIdentity::new(who).expect("a named identity"))
                };
                Box::pin(async move { answer })
            });
            Paged::with_cache(generated, cache, identity)
        }
        None => Paged::new(generated),
    }
}

#[when("the caller walks the paged list-only service through that client")]
async fn when_page_own_client(world: &mut UnbatchedPagingWorld) {
    let client = own_paged_client(world);
    let pages: Vec<_> = client
        .list_no_side_effects(ListNoSideEffectsRequest::default())
        .pages()
        .collect()
        .await;
    let delivered: Vec<_> = pages
        .into_iter()
        .map(|page| page.expect("every page is delivered"))
        .collect();
    world.replayed += delivered.iter().filter(|page| page.from_cache).count();
    world.items = delivered
        .iter()
        .flat_map(|page| page.items.iter().copied())
        .collect();
}

/// Walks a list of another page size, so the walk under test finds the cache
/// occupied without having a chain of its own to replay. The requests of this
/// walk are not counted against the walk under test.
#[given("the caller's list cache holds the pages of an earlier walk")]
async fn given_occupied_cache(world: &mut UnbatchedPagingWorld) {
    let pages: Vec<_> = own_paged_client(world)
        .list_no_side_effects(ListNoSideEffectsRequest::default())
        .options(PageOptions {
            page_size: Some(7),
            ..PageOptions::default()
        })
        .pages()
        .collect()
        .await;
    assert!(pages.iter().all(Result::is_ok), "the earlier walk succeeds");
    assert!(!world.cache.as_ref().expect("a list cache").is_empty());
    world.requests.store(0, Ordering::SeqCst);
    world.seen.lock().expect("seen").clear();
}

#[then("the caller's list cache holds no pages")]
fn then_cache_empty(world: &mut UnbatchedPagingWorld) {
    assert!(world.cache.as_ref().expect("a list cache").is_empty());
}

#[when(
    expr = "the caller walks the paged list-only service while its identity source stops answering after {int} pages"
)]
async fn when_source_stops_answering(world: &mut UnbatchedPagingWorld, answered: usize) {
    let client = own_paged_client(world);
    world.source_down.store(answered == 0, Ordering::SeqCst);
    let mut pages = Box::pin(
        client
            .list_no_side_effects(ListNoSideEffectsRequest::default())
            .pages(),
    );
    let mut delivered = 0;
    while let Some(page) = pages.next().await {
        match page {
            Ok(page) => {
                world.items.extend(page.items.iter().copied());
                delivered += 1;
                if delivered == answered {
                    world.source_down.store(true, Ordering::SeqCst);
                }
            }
            Err(failure) => world.walk_failure = Some(failure),
        }
    }
}

#[then(expr = "the paged walk fails as unavailable after {int} pages")]
fn then_walk_unavailable(world: &mut UnbatchedPagingWorld, pages: u32) {
    let failure = world.walk_failure.as_ref().expect("the walk failed");
    assert!(
        matches!(
            &failure.kind,
            PageErrorKind::Rpc(error) if error.code == ErrorCode::Unavailable
        ),
        "expected unavailable, got {failure}"
    );
    assert_eq!(failure.delivered_pages, pages);
}

#[when(expr = "the credential of that client changes to {string}")]
fn when_credential_changes(world: &mut UnbatchedPagingWorld, who: String) {
    *world.who.lock().expect("who") = who;
}

#[then(expr = "the list requests carried the credentials {string}")]
fn then_credentials(world: &mut UnbatchedPagingWorld, expected: String) {
    let seen = world.seen.lock().expect("seen");
    let carried: Vec<_> = seen
        .iter()
        .map(|request| request.authorization.strip_prefix("Bearer ").unwrap_or(""))
        .collect();
    assert_eq!(carried.join(","), expected);
}

#[then("no list request asked for list caching")]
fn then_no_list_caching(world: &mut UnbatchedPagingWorld) {
    let seen = world.seen.lock().expect("seen");
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|request| request.list_cache.is_empty()));
}

#[then("every list request asked for list caching")]
fn then_every_list_caching(world: &mut UnbatchedPagingWorld) {
    let seen = world.seen.lock().expect("seen");
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|request| request.list_cache == "1"));
}

#[then("no list request carried if-none-match")]
fn then_no_if_none_match(world: &mut UnbatchedPagingWorld) {
    let seen = world.seen.lock().expect("seen");
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|request| request.if_none_match.is_empty()));
}

#[then("no page was replayed from the cache")]
fn then_nothing_replayed(world: &mut UnbatchedPagingWorld) {
    assert_eq!(world.replayed, 0);
}

#[then(expr = "the caller receives the numbers {string}")]
fn then_numbers(world: &mut UnbatchedPagingWorld, expected: String) {
    assert_eq!(world.items, numbers(&expected));
}

#[then(expr = "the list-only service answered {int} list requests")]
fn then_requests(world: &mut UnbatchedPagingWorld, count: usize) {
    assert_eq!(world.requests.load(Ordering::SeqCst), count);
}

#[given("a service with neither batch nor paging methods")]
fn given_plain_service(_world: &mut UnbatchedPagingWorld) {}

#[when("the SDK constructs a platform client for that service")]
fn when_construct_plain(world: &mut UnbatchedPagingWorld) {
    let config = ClientConfig::new("http://127.0.0.1:1".parse().expect("a loopback uri"));
    world.refusal =
        Batched::anonymous(FieldsServiceClient::new(HttpTransport::h2c(), config)).err();
}

#[then(expr = "platform client construction fails with {string}")]
fn then_refused(world: &mut UnbatchedPagingWorld, message: String) {
    let error: &ConnectError = world.refusal.as_ref().expect("construction was refused");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    assert!(
        error
            .message
            .as_deref()
            .is_some_and(|actual| actual.contains(&message)),
        "expected {message:?}, got {:?}",
        error.message
    );
}

/// A journal whose write answers every entry it holds, in the shape of a page.
#[derive(Clone)]
struct Journal {
    entries: Arc<Mutex<Vec<u32>>>,
    requests: Arc<std::sync::atomic::AtomicUsize>,
    writes: Arc<std::sync::atomic::AtomicUsize>,
}

impl Journal {
    fn held(&self) -> Vec<u32> {
        self.entries.lock().expect("entries").clone()
    }
}

impl JournalService for Journal {
    async fn list_entries<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListEntriesRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<ListEntriesResponse> + Send + use<'a>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        Response::ok(ListEntriesResponse {
            items: self.held(),
            page: PageResponse::default().into(),
            ..Default::default()
        })
    }

    async fn append_entry<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, AppendEntryRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<AppendEntryResponse> + Send + use<'a>> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let entry = request.to_owned_message().entry;
        self.entries.lock().expect("entries").push(entry);
        Response::ok(AppendEntryResponse {
            items: self.held(),
            page: PageResponse::default().into(),
            ..Default::default()
        })
    }
}

#[given(expr = "a journal service holding {string} whose write answers its entries")]
async fn given_journal(world: &mut UnbatchedPagingWorld, entries: String) {
    world.pages = vec![numbers(&entries)];
    let service = Journal {
        entries: Arc::new(Mutex::new(world.pages.concat())),
        requests: world.requests.clone(),
        writes: world.writes.clone(),
    };
    let router = JournalServiceExt::register(Arc::new(service), Router::new());
    let (server, address) = serve_loopback(router).await;
    world.server = Some(server);
    world.config = Some(ClientConfig::new(
        format!("http://{address}").parse().expect("a loopback uri"),
    ));
}

/// The paged platform client of the journal at `config`.
fn paged_journal(config: ClientConfig) -> Paged<JournalServiceClient<HttpTransport>> {
    Paged::new(JournalServiceClient::new(HttpTransport::h2c(), config))
}

#[when(expr = "the caller appends {int} to the journal")]
async fn when_append(world: &mut UnbatchedPagingWorld, entry: u32) {
    let config = world.config.clone().expect("a journal service");
    let answer = JournalServiceClient::new(HttpTransport::h2c(), config)
        .append_entry(AppendEntryRequest {
            entry,
            ..Default::default()
        })
        .await
        .expect("the write succeeds");
    world.written = answer.into_owned().items;
}

#[when("the caller then pages the journal through its platform client")]
async fn when_page_journal(world: &mut UnbatchedPagingWorld) {
    let config = world.config.clone().expect("a journal service");
    let pages: Vec<_> = paged_journal(config)
        .list_entries(ListEntriesRequest::default())
        .pages()
        .collect()
        .await;
    world.items = pages
        .into_iter()
        .flat_map(|page| page.expect("every page is delivered").items.to_vec())
        .collect();
}

#[then(expr = "the write answers the numbers {string} in one response")]
fn then_write_answer(world: &mut UnbatchedPagingWorld, expected: String) {
    assert_eq!(world.written, numbers(&expected));
}

#[then(expr = "the journal service answered {int} write requests and {int} list requests")]
fn then_journal_requests(world: &mut UnbatchedPagingWorld, writes: usize, lists: usize) {
    assert_eq!(world.writes.load(Ordering::SeqCst), writes);
    assert_eq!(world.requests.load(Ordering::SeqCst), lists);
}

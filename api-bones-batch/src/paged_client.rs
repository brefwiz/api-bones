// SPDX-License-Identifier: MIT
//! Unary paging on a generated client whose transport owns the credential.

use std::sync::{Arc, Mutex, PoisonError};

use api_bones::connect::Idempotency;
use api_bones_page::{
    CacheIdentity, Fetch, IdentityFn, ListCall, MetadataFetch, PagedRequest, PagedResponse,
    RevisionCache,
};
use connectrpc::ErrorCode;
use http::header::IF_NONE_MATCH;

use crate::header_hash;
use crate::key::CallHeaders;
use crate::paged::{BONES_LIST_CACHE, ListFn};

/// The caller's revision cache and the hook that names who it belongs to.
#[derive(Clone)]
struct Held {
    cache: RevisionCache,
    identity: IdentityFn,
}

/// A generated client paged without the platform client.
///
/// The client's transport alone owns the credential: `Paged` never reads,
/// adds or captures one, and a call that names a credential header is refused
/// before anything is sent.
///
/// [`Paged::new`] holds no cache: it never sends `bones-list-cache` or
/// `If-None-Match`, and retries a page as its RPC's declared idempotency
/// allows. [`Paged::with_cache`] keeps the caller's [`RevisionCache`] under
/// the identity the caller's hook names, read when a walk starts and before
/// every replayed or retained page. A changed identity clears the cache and
/// fails the walk as unauthenticated; so does any unauthenticated response.
/// A hook that fails clears the cache and ends the walk with its failure.
///
/// Clones share the client and the cache.
pub struct Paged<C> {
    client: Arc<C>,
    held: Option<Held>,
}

impl<C> Clone for Paged<C> {
    fn clone(&self) -> Self {
        Self {
            client: Arc::clone(&self.client),
            held: self.held.clone(),
        }
    }
}

impl<C> Paged<C> {
    /// Page `client` with no cache.
    #[must_use]
    pub fn new(client: C) -> Self {
        Self {
            client: Arc::new(client),
            held: None,
        }
    }

    /// Page `client` with `cache`, held under the identity `identity` names.
    ///
    /// There is no implicit identity source and no anonymous fallback: a hook
    /// that fails ends the walk and clears the cache.
    #[must_use]
    pub fn with_cache(client: C, cache: RevisionCache, identity: IdentityFn) -> Self {
        let seen: Arc<Mutex<Option<CacheIdentity>>> = Arc::default();
        let named: IdentityFn = {
            let cache = cache.clone();
            Arc::new(move |()| {
                let resolving = identity(());
                let cache = cache.clone();
                let seen = Arc::clone(&seen);
                Box::pin(async move {
                    match resolving.await {
                        Ok(current) => {
                            let mut last = seen.lock().unwrap_or_else(PoisonError::into_inner);
                            if last.as_ref().is_some_and(|before| *before != current) {
                                cache.clear();
                            }
                            *last = Some(current.clone());
                            Ok(current)
                        }
                        Err(error) => {
                            cache.clear();
                            Err(error)
                        }
                    }
                })
            })
        };
        Self {
            client: Arc::new(client),
            held: Some(Held {
                cache,
                identity: named,
            }),
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __inner(&self) -> Arc<C> {
        Arc::clone(&self.client)
    }

    /// Generated List adapter over the client's transport.
    #[doc(hidden)]
    #[must_use]
    pub fn __list<Req: PagedRequest, Resp: PagedResponse>(
        &self,
        method: &'static str,
        idempotency: Idempotency,
        request: Req,
        headers: &CallHeaders,
        canonical: &[u8],
        single: ListFn<Req, Resp>,
    ) -> ListCall<Req, Resp> {
        let headers = headers.continuation();
        let Some(held) = &self.held else {
            let fetch: Fetch<Req, Resp> = Arc::new(move |request| {
                let single = Arc::clone(&single);
                let headers = headers.clone();
                Box::pin(async move {
                    let options = headers.transport_options()?;
                    single(request, options).await.map(|response| response.body)
                })
            });
            return ListCall::new(method, idempotency, fetch, request);
        };
        let mut canonical = canonical.to_vec();
        canonical.extend_from_slice(&header_hash(&headers.effective()));
        let cache = held.cache.clone();
        let fetch: MetadataFetch<Req, Resp> = Arc::new(move |request, metadata| {
            let single = Arc::clone(&single);
            let mut headers = headers.clone();
            let cache = cache.clone();
            Box::pin(async move {
                if metadata.cache_opt_in {
                    headers = headers.header(BONES_LIST_CACHE.as_str(), b"1".to_vec());
                }
                if let Some(revision) = metadata.if_none_match {
                    headers = headers.header(IF_NONE_MATCH.as_str(), revision.into_bytes());
                }
                let result = match headers.transport_options() {
                    Ok(options) => single(request, options).await,
                    Err(refusal) => Err(refusal),
                };
                if result
                    .as_ref()
                    .is_err_and(|error| error.code == ErrorCode::Unauthenticated)
                {
                    cache.clear();
                }
                result
            })
        });
        ListCall::generated(
            method,
            idempotency,
            fetch,
            request,
            held.cache.clone(),
            Arc::clone(&held.identity),
            &canonical,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_bones_page::{ListResponse, PageErrorKind, PageInfo, PageOptions};
    use connectrpc::ConnectError;
    use futures_util::StreamExt as _;
    use http::HeaderMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Default)]
    struct Req(String);

    impl PagedRequest for Req {
        fn set_page(&mut self, cursor: &str, _page_size: Option<u32>) {
            cursor.clone_into(&mut self.0);
        }
    }

    struct Resp {
        item: u32,
        next: String,
    }

    impl PagedResponse for Resp {
        type Item = u32;
        fn encoded_len(_: &u32) -> usize {
            1
        }

        fn split(self) -> (Vec<u32>, PageInfo) {
            (
                vec![self.item],
                PageInfo {
                    next_cursor: self.next,
                    revision: "r1".into(),
                    total: None,
                },
            )
        }
    }

    /// Three pages, items 1 to 3. A request that asks to revalidate the
    /// complete chain is answered not modified, as the server does.
    struct Server {
        seen: Mutex<Vec<(String, HeaderMap)>>,
    }

    impl Server {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                seen: Mutex::default(),
            })
        }

        fn sender(self: &Arc<Self>) -> ListFn<Req, Resp> {
            let server = Arc::clone(self);
            Arc::new(move |request: Req, options| {
                let headers = options.headers().clone();
                server
                    .seen
                    .lock()
                    .expect("seen")
                    .push((request.0.clone(), headers.clone()));
                let revalidating = request.0.is_empty()
                    && headers.contains_key(&BONES_LIST_CACHE)
                    && headers
                        .get(IF_NONE_MATCH)
                        .is_some_and(|tag| tag == "\"r1\"");
                let index = request.0.parse::<u32>().unwrap_or(0);
                Box::pin(async move {
                    Ok(ListResponse {
                        body: Resp {
                            item: index + 1,
                            next: if index < 2 {
                                (index + 1).to_string()
                            } else {
                                String::new()
                            },
                        },
                        not_modified: revalidating,
                    })
                })
            })
        }

        fn requests(&self) -> Vec<(String, HeaderMap)> {
            self.seen.lock().expect("seen").clone()
        }
    }

    fn walk(
        paged: &Paged<()>,
        headers: &CallHeaders,
        send: ListFn<Req, Resp>,
    ) -> ListCall<Req, Resp> {
        paged
            .__list(
                "p.S/List",
                Idempotency::NoSideEffects,
                Req::default(),
                headers,
                b"query",
                send,
            )
            .options(PageOptions {
                prefetch: 0,
                ..PageOptions::default()
            })
    }

    async fn items(call: ListCall<Req, Resp>) -> Vec<u32> {
        call.items()
            .map(|item| item.expect("a delivered item"))
            .collect()
            .await
    }

    fn named(who: &Arc<Mutex<&'static str>>) -> IdentityFn {
        let who = Arc::clone(who);
        Arc::new(move |()| {
            let who = *who.lock().expect("who");
            Box::pin(async move { Ok(CacheIdentity::new(who).expect("a name")) })
        })
    }

    fn rpc_error(error: &api_bones_page::PageError) -> &ConnectError {
        match &error.kind {
            PageErrorKind::Rpc(error) => error,
            kind => panic!("expected RPC failure, got {kind:?}"),
        }
    }

    #[tokio::test]
    async fn without_a_cache_no_list_cache_header_is_ever_sent() {
        let server = Server::new();
        let paged = Paged::new(());
        let forged = CallHeaders::new()
            .header("bones-list-cache", b"1".to_vec())
            .header("if-none-match", b"\"r1\"".to_vec())
            .header("x-filter", b"kept".to_vec());
        assert_eq!(
            items(walk(&paged, &forged, server.sender())).await,
            [1, 2, 3]
        );
        assert_eq!(
            items(walk(&paged, &forged, server.sender())).await,
            [1, 2, 3]
        );
        let seen = server.requests();
        assert_eq!(seen.len(), 6);
        for (_, headers) in &seen {
            assert!(!headers.contains_key(&BONES_LIST_CACHE));
            assert!(!headers.contains_key(IF_NONE_MATCH));
            assert_eq!(headers["x-filter"], "kept");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn new_retries_a_transient_error_only_as_the_declared_idempotency_allows() {
        for (idempotency, attempts_expected) in [
            (Idempotency::NoSideEffects, 3),
            (Idempotency::Idempotent, 3),
            (Idempotency::NonIdempotent, 1),
            (Idempotency::Unspecified, 1),
        ] {
            let attempts = Arc::new(AtomicUsize::new(0));
            let flaky: ListFn<Req, Resp> = {
                let attempts = Arc::clone(&attempts);
                Arc::new(move |_, _| {
                    let attempt = attempts.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move {
                        if attempt < 2 {
                            Err(ConnectError::unavailable("temporarily unavailable"))
                        } else {
                            Ok(ListResponse {
                                body: Resp {
                                    item: 7,
                                    next: String::new(),
                                },
                                not_modified: false,
                            })
                        }
                    })
                })
            };
            let page = Paged::new(())
                .__list(
                    "p.S/List",
                    idempotency,
                    Req::default(),
                    &CallHeaders::new(),
                    b"query",
                    flaky,
                )
                .first_page()
                .await;
            assert_eq!(attempts.load(Ordering::SeqCst), attempts_expected);
            if attempts_expected == 1 {
                let error = page.expect_err("an unsafe method is not replayed");
                assert_eq!(rpc_error(&error).code, ErrorCode::Unavailable);
            } else {
                assert_eq!(&*page.expect("retried to success").items, &[7]);
            }
        }
    }

    #[tokio::test]
    async fn a_credential_header_is_refused_before_anything_is_sent() {
        for with_cache in [false, true] {
            let server = Server::new();
            let who = Arc::new(Mutex::new("ada"));
            let paged = if with_cache {
                Paged::with_cache((), RevisionCache::default(), named(&who))
            } else {
                Paged::new(())
            };
            for name in crate::CREDENTIAL_HEADERS {
                let error = walk(
                    &paged,
                    &CallHeaders::new().header(name, b"Bearer other".to_vec()),
                    server.sender(),
                )
                .first_page()
                .await
                .expect_err("a per-call credential");
                assert_eq!(rpc_error(&error).code, ErrorCode::InvalidArgument);
            }
            assert_eq!(server.requests().len(), 0);
        }
    }

    /// A walk by "ada" over three pages that has filled the cache.
    struct Primed {
        server: Arc<Server>,
        who: Arc<Mutex<&'static str>>,
        cache: RevisionCache,
        client: Paged<()>,
    }

    async fn primed() -> Primed {
        let server = Server::new();
        let who = Arc::new(Mutex::new("ada"));
        let cache = RevisionCache::default();
        let client = Paged::with_cache((), cache.clone(), named(&who));
        assert_eq!(
            items(walk(&client, &CallHeaders::new(), server.sender())).await,
            [1, 2, 3]
        );
        assert!(!cache.is_empty());
        Primed {
            server,
            who,
            cache,
            client,
        }
    }

    #[tokio::test]
    async fn a_cached_walk_revalidates_and_replays_for_the_same_identity() {
        let Primed { server, client, .. } = primed().await;
        let clone = client.clone();
        let replay = walk(&clone, &CallHeaders::new(), server.sender())
            .pages()
            .collect::<Vec<_>>()
            .await;
        assert!(
            replay
                .iter()
                .all(|page| page.as_ref().expect("page").from_cache)
        );
        let seen = server.requests();
        assert_eq!(seen.len(), 4);
        assert!(
            seen.iter()
                .all(|(_, headers)| headers[&BONES_LIST_CACHE] == "1")
        );
        assert_eq!(seen[3].1[IF_NONE_MATCH], "\"r1\"");
        assert!(!seen[0].1.contains_key(IF_NONE_MATCH));
    }

    #[tokio::test]
    async fn another_identity_never_replays_and_the_old_chain_is_cleared() {
        let Primed {
            server,
            who,
            client,
            ..
        } = primed().await;
        *who.lock().expect("who") = "bob";
        assert_eq!(
            items(walk(&client, &CallHeaders::new(), server.sender())).await,
            [1, 2, 3]
        );
        let seen = server.requests();
        assert_eq!(seen.len(), 6);
        assert!(
            seen[3..]
                .iter()
                .all(|(_, headers)| !headers.contains_key(IF_NONE_MATCH))
        );
    }

    #[tokio::test]
    async fn an_identity_change_mid_walk_fails_unauthenticated_and_clears_the_cache() {
        let Primed {
            server,
            who,
            cache,
            client,
        } = primed().await;
        let mut walking = Box::pin(walk(&client, &CallHeaders::new(), server.sender()).pages());
        assert!(walking.next().await.expect("first").is_ok());
        *who.lock().expect("who") = "bob";
        let error = walking
            .next()
            .await
            .expect("an error")
            .expect_err("the identity changed");
        assert_eq!(rpc_error(&error).code, ErrorCode::Unauthenticated);
        assert!(cache.is_empty());
        assert!(walking.next().await.is_none());
    }

    #[tokio::test]
    async fn an_identity_hook_that_fails_ends_the_walk_and_clears_the_cache() {
        let Primed { server, cache, .. } = primed().await;
        let failing: IdentityFn =
            Arc::new(|()| Box::pin(async { Err(ConnectError::unavailable("no session")) }));
        let client = Paged::with_cache((), cache.clone(), failing);
        let sent = server.requests().len();
        let error = walk(&client, &CallHeaders::new(), server.sender())
            .first_page()
            .await
            .expect_err("no identity");
        assert_eq!(rpc_error(&error).code, ErrorCode::Unavailable);
        assert!(cache.is_empty());
        assert_eq!(server.requests().len(), sent);
    }

    #[tokio::test]
    async fn an_unauthenticated_answer_clears_the_cache() {
        let Primed { cache, client, .. } = primed().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let refused: ListFn<Req, Resp> = {
            let calls = Arc::clone(&calls);
            Arc::new(move |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(ConnectError::unauthenticated("expired")) })
            })
        };
        let error = walk(&client, &CallHeaders::new(), refused)
            .first_page()
            .await
            .expect_err("refused");
        assert_eq!(rpc_error(&error).code, ErrorCode::Unauthenticated);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(cache.is_empty());
    }

    #[tokio::test]
    async fn caller_headers_partition_the_cache() {
        let server = Server::new();
        let who = Arc::new(Mutex::new("ada"));
        let paged = Paged::with_cache((), RevisionCache::default(), named(&who));
        let plain = CallHeaders::new();
        let other = CallHeaders::new().header("x-filter", b"other".to_vec());
        assert_eq!(
            items(walk(&paged, &plain, server.sender())).await,
            [1, 2, 3]
        );
        let page = walk(&paged, &other, server.sender())
            .first_page()
            .await
            .expect("first page");
        assert!(!page.from_cache);
        let page = walk(&paged, &plain, server.sender())
            .first_page()
            .await
            .expect("first page");
        assert!(page.from_cache);
    }
}

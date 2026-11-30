// SPDX-License-Identifier: MIT
//! The two-page list the list-handle tests walk, here and in
//! `api-bones-sdk-ffi`, which includes this file by path.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use api_bones::connect::Idempotency;
use api_bones_page::{Fetch, ListCall as PageWalk, PageInfo, PagedRequest, PagedResponse};

#[derive(Clone)]
pub struct Request {
    pub cursor: String,
}

impl PagedRequest for Request {
    fn set_page(&mut self, cursor: &str, _: Option<u32>) {
        cursor.clone_into(&mut self.cursor);
    }
}

pub struct Response<I> {
    pub items: Vec<I>,
    pub next: &'static str,
}

impl<I: Send + Sync + 'static> PagedResponse for Response<I> {
    type Item = I;

    fn encoded_len(_: &I) -> usize {
        1
    }

    fn split(self) -> (Vec<I>, PageInfo) {
        let info = PageInfo {
            next_cursor: self.next.to_owned(),
            revision: "r1".to_owned(),
            ..PageInfo::default()
        };
        (self.items, info)
    }
}

/// The walk of the list `fetch` serves, from its first page.
pub fn walk_of<I: Send + Sync + 'static>(
    fetch: Fetch<Request, Response<I>>,
) -> PageWalk<Request, Response<I>> {
    PageWalk::new(
        "/contract.v1.Numbers/List",
        Idempotency::NoSideEffects,
        fetch,
        Request {
            cursor: String::new(),
        },
    )
}

/// Two pages, `[1, 2]` then `[3]`, and the number of fetches served.
pub fn counted_pages<I>() -> (PageWalk<Request, Response<I>>, Arc<AtomicUsize>)
where
    I: From<u8> + Send + Sync + 'static,
{
    let fetched = Arc::new(AtomicUsize::new(0));
    let served = Arc::clone(&fetched);
    let fetch: Fetch<Request, Response<I>> = Arc::new(move |request: Request| {
        served.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let (items, next): (&[u8], _) = if request.cursor.is_empty() {
                (&[1, 2], "c2")
            } else {
                (&[3], "")
            };
            Ok(Response {
                items: items.iter().copied().map(I::from).collect(),
                next,
            })
        })
    });
    (walk_of(fetch), fetched)
}

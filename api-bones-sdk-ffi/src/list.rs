// SPDX-License-Identifier: MIT
//! The list a call returns: one page per read.

use std::sync::Arc;

use api_bones_page::Page;
use api_bones_rt::BoxFuture;
use api_bones_sdk::{Error, ListCall};

use crate::FfiError;

/// What a host does to a list, whatever its item type.
trait Source: Send + Sync {
    fn next(&self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>>;
    fn first_page(&self) -> BoxFuture<'_, Result<Vec<u8>, Error>>;
    fn set_prefetch(&self, pages: u8);
    fn resume_at(&self, cursor: String);
    fn cancel(&self);
    fn leave(&self);
    fn span(&self) -> Option<String>;
}

/// A [`ListCall`] with the encoding of its pages.
struct Encoded<T, F> {
    list: ListCall<T>,
    encode: F,
}

impl<T, F> Source for Encoded<T, F>
where
    T: Send + Sync + 'static,
    F: Fn(&Page<T>) -> Vec<u8> + Send + Sync,
{
    fn next(&self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async move { Ok(self.list.next().await?.map(|page| (self.encode)(&page))) })
    }

    fn first_page(&self) -> BoxFuture<'_, Result<Vec<u8>, Error>> {
        Box::pin(async move { Ok((self.encode)(&self.list.first_page().await?)) })
    }

    fn set_prefetch(&self, pages: u8) {
        self.list.set_prefetch(pages);
    }

    fn resume_at(&self, cursor: String) {
        self.list.set_resume_at(cursor);
    }

    fn cancel(&self) {
        self.list.cancel();
    }

    fn leave(&self) {
        api_bones_sdk::__private::leave(&self.list);
    }

    fn span(&self) -> Option<String> {
        self.list.span()
    }
}

/// A list the host reads page by page.
///
/// Every read is a thin call into one Rust walk, and every rule stays in Rust:
/// `HANDLE_BUSY`, `CANCELED`, `READ_STARTED`, the late binding of the
/// prefetch and the end of the walk. A page crosses as the encoded
/// `bones.sdk.v1.Page`; a failure as the `bones.sdk.v1.CallError` bytes of an
/// [`FfiError`].
#[derive(uniffi::Object)]
pub struct FfiListCall {
    source: Arc<dyn Source>,
}

impl FfiListCall {
    /// A list over `list`, whose pages cross as `encode` writes them.
    ///
    /// The walk is open as soon as this returns and sends nothing: its first
    /// request is made by the first read.
    pub fn new<T, F>(list: ListCall<T>, encode: F) -> Arc<Self>
    where
        T: Send + Sync + 'static,
        F: Fn(&Page<T>) -> Vec<u8> + Send + Sync + 'static,
    {
        Arc::new(Self {
            source: Arc::new(Encoded { list, encode }),
        })
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl FfiListCall {
    /// The next page; `None` once the walk ended or was canceled.
    ///
    /// # Errors
    /// `HANDLE_BUSY` while another read is pending, `canceled` when this one
    /// was abandoned by `cancel`, or the walk's own failure.
    pub async fn next(&self) -> Result<Option<Vec<u8>>, FfiError> {
        Ok(self.source.next().await?)
    }

    /// The first page alone, read with prefetch 0 whatever was asked; the walk
    /// then ends and every later `next` is `None` with no request.
    ///
    /// # Errors
    /// `canceled` after `cancel` (checked first, whether or not a read began),
    /// else `READ_STARTED` once any read has begun, or the walk's own failure.
    pub async fn first_page(&self) -> Result<Vec<u8>, FfiError> {
        Ok(self.source.first_page().await?)
    }

    /// The pages read ahead of the host: 0 reads only the pages asked for, any
    /// larger value one ahead. Taken at the first page request; later it
    /// changes nothing.
    pub fn with_prefetch(&self, pages: u8) {
        self.source.set_prefetch(pages);
    }

    /// Starts the walk at `cursor`, as a former page named it; empty = the
    /// first page. A non-empty cursor neither reads nor writes the revision
    /// cache. Once any read has begun it changes nothing.
    pub fn resume_at(&self, cursor: String) {
        self.source.resume_at(cursor);
    }

    /// Ends the walk, abandoning a pending read; idempotent. A `next` asked
    /// before that read has ended is refused `HANDLE_BUSY`; a `first_page` is
    /// refused `canceled`.
    pub fn cancel(&self) {
        self.source.cancel();
    }

    /// For a generated adapter whose consumer leaves the list: `cancel` while
    /// the walk is open, nothing once it has ended. Not called after
    /// `HANDLE_BUSY`: the pending read owns the walk.
    pub fn leave(&self) {
        self.source.leave();
    }

    /// The `traceparent` of the span covering the walk; none when it is not
    /// recording.
    #[must_use]
    pub fn span(&self) -> Option<String> {
        self.source.span()
    }
}

#[cfg(test)]
#[path = "../../api-bones-sdk/src/test_pages.rs"]
mod test_pages;

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};

    use api_bones_sdk::__private::decode_call_error;
    use api_bones_sdk::{Attributes, CallCtx, SpanKind, Tracer};
    use futures_util::stream;
    use futures_util::task::noop_waker_ref;

    use super::test_pages::counted_pages;
    use super::*;

    fn span() -> api_bones_sdk::ActiveSpan {
        Tracer::default()
            .start(
                "walk",
                SpanKind::Internal,
                &CallCtx::default(),
                Attributes::new(),
            )
            .expect("the test host draws random ids")
    }

    /// Two pages, `[1, 2]` then `[3]`, and the number of fetches served.
    fn numbers() -> (Arc<FfiListCall>, Arc<AtomicUsize>) {
        let (call, fetched) = counted_pages::<u8>();
        let list = FfiListCall::new(ListCall::pages(call, span()), |page: &Page<u8>| {
            page.items.to_vec()
        });
        (list, fetched)
    }

    /// A list whose first read stays pending.
    fn stalled() -> Arc<FfiListCall> {
        FfiListCall::new(
            ListCall::<u8>::new(Box::pin(stream::pending()), span()),
            |page: &Page<u8>| page.items.to_vec(),
        )
    }

    async fn settle() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }

    fn code_of(error: FfiError) -> String {
        let FfiError::Call { bytes } = error;
        decode_call_error(&bytes).expect("decodes").code
    }

    #[tokio::test]
    async fn a_resumed_list_reads_from_its_cursor() {
        let (list, fetched) = numbers();
        list.resume_at("c2".to_owned());
        assert_eq!(list.next().await.expect("one"), Some(vec![3]));
        assert_eq!(list.next().await.expect("end"), None);
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn pages_cross_encoded_and_the_end_is_none_as_often_as_asked() {
        let (list, _) = numbers();
        assert_eq!(list.next().await.expect("one"), Some(vec![1, 2]));
        assert_eq!(list.next().await.expect("two"), Some(vec![3]));
        assert_eq!(list.next().await.expect("end"), None);
        assert_eq!(list.next().await.expect("still the end"), None);
    }

    #[tokio::test]
    async fn the_walk_sends_nothing_until_the_first_read() {
        let (list, fetched) = numbers();
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 0);
        list.next().await.expect("one");
        assert!(fetched.load(Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn the_first_page_is_one_request_then_the_walk_is_over() {
        let (list, fetched) = numbers();
        list.with_prefetch(1);
        assert_eq!(list.first_page().await.expect("first"), vec![1, 2]);
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        assert_eq!(list.next().await.expect("over"), None);
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_first_page_after_a_read_is_refused_read_started_in_rust() {
        let (list, _) = numbers();
        list.next().await.expect("one");
        let refusal = list.first_page().await.expect_err("a read began");
        assert_eq!(code_of(refusal), api_bones_sdk::READ_STARTED);
        assert_eq!(list.next().await.expect("two"), Some(vec![3]));
    }

    #[tokio::test]
    async fn a_first_page_on_an_ended_walk_is_refused_read_started_with_no_request() {
        let (list, fetched) = numbers();
        while list.next().await.expect("a page or the end").is_some() {}
        let served = fetched.load(Ordering::SeqCst);
        let refusal = list.first_page().await.expect_err("a read began");
        assert_eq!(code_of(refusal), api_bones_sdk::READ_STARTED);
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), served);
        assert_eq!(list.next().await.expect("still the end"), None);
    }

    #[tokio::test]
    async fn a_prefetch_of_zero_reads_only_the_pages_asked_for() {
        let (list, fetched) = numbers();
        list.with_prefetch(0);
        list.next().await.expect("one");
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        list.next().await.expect("two");
        assert_eq!(fetched.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn cancel_is_idempotent_ends_the_walk_and_refuses_a_first_page() {
        let (list, _) = numbers();
        list.cancel();
        list.cancel();
        assert_eq!(list.next().await.expect("canceled"), None);
        let refusal = list.first_page().await.expect_err("canceled");
        assert_eq!(code_of(refusal), api_bones_sdk::CANCELED);
    }

    #[tokio::test]
    async fn leave_cancels_an_open_walk() {
        let (list, _) = numbers();
        list.with_prefetch(0);
        list.next().await.expect("one");
        list.leave();
        list.leave();
        assert_eq!(list.next().await.expect("canceled"), None);
        let refusal = list.first_page().await.expect_err("canceled");
        assert_eq!(code_of(refusal), api_bones_sdk::CANCELED);
    }

    #[tokio::test]
    async fn leave_changes_nothing_on_an_ended_walk() {
        let (list, _) = numbers();
        while list.next().await.expect("a page or the end").is_some() {}
        list.leave();
        let refusal = list.first_page().await.expect_err("a read began");
        assert_eq!(code_of(refusal), api_bones_sdk::READ_STARTED);
        assert_eq!(list.next().await.expect("still the end"), None);
    }

    #[tokio::test]
    async fn leave_abandons_a_pending_read() {
        let list = stalled();
        let mut pending = pin!(list.next());
        let mut cx = Context::from_waker(noop_waker_ref());
        assert!(pending.as_mut().poll(&mut cx).is_pending());
        list.leave();
        let Poll::Ready(outcome) = pending.as_mut().poll(&mut cx) else {
            panic!("leaving abandoned the pending read");
        };
        assert_eq!(
            code_of(outcome.expect_err("abandoned")),
            api_bones_sdk::CANCELED
        );
        assert_eq!(list.next().await.expect("ended"), None);
    }

    #[tokio::test]
    async fn a_read_while_another_is_pending_is_refused_handle_busy() {
        let list = stalled();
        let mut pending = pin!(list.next());
        let mut cx = Context::from_waker(noop_waker_ref());
        assert!(pending.as_mut().poll(&mut cx).is_pending());
        let refusal = list.next().await.expect_err("busy");
        assert_eq!(code_of(refusal), api_bones_sdk::HANDLE_BUSY);
        list.cancel();
        let Poll::Ready(outcome) = pending.as_mut().poll(&mut cx) else {
            panic!("the cancel abandoned the pending read");
        };
        assert_eq!(
            code_of(outcome.expect_err("abandoned")),
            api_bones_sdk::CANCELED
        );
    }

    #[tokio::test]
    async fn after_cancel_a_next_is_busy_until_the_abandoned_read_ends_and_a_first_page_is_canceled()
     {
        let list = stalled();
        let mut pending = pin!(list.next());
        let mut cx = Context::from_waker(noop_waker_ref());
        assert!(pending.as_mut().poll(&mut cx).is_pending());
        list.cancel();
        let busy = list.next().await.expect_err("busy");
        assert_eq!(code_of(busy), api_bones_sdk::HANDLE_BUSY);
        let refusal = list.first_page().await.expect_err("canceled");
        assert_eq!(code_of(refusal), api_bones_sdk::CANCELED);
        assert!(pending.as_mut().poll(&mut cx).is_ready());
        assert_eq!(list.next().await.expect("ended"), None);
    }

    #[test]
    fn a_list_that_is_not_recording_has_no_span() {
        assert_eq!(numbers().0.span(), None);
    }
}

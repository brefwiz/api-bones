// SPDX-License-Identifier: MIT
//! The handle a call returns when its result arrives over time.
//!
//! A list, a stream and a batch are all a [`Handle`]: a source of results with
//! `next()`, `cancel()` and `span()`. The contract is the same for each:
//!
//! - `next()` after the end gives `None`, as often as it is asked.
//! - A `next()` that starts while another is pending is refused with
//!   `HANDLE_BUSY`; the pending one is unaffected.
//! - `cancel()` is idempotent. It abandons a pending `next()`, which fails with
//!   `canceled`; a `next()` asked before that read has ended is refused
//!   `HANDLE_BUSY` like any second read, and every `next()` after the read
//!   has ended gives `None`.
//! - Dropping a pending `next()` abandons the walk the same way as `cancel()`;
//!   a dropped read is no longer pending, so the next `next()` gives `None`.
//! - A list whose caller's abort signal ends it is canceled the
//!   same way, with one difference: when no read was pending, the next read is
//!   refused `canceled` exactly once, never answered `None`, and every
//!   `next()` after it gives `None`. A pending read is that refusal. A
//!   `first_page()` is refused `canceled` and counts as that next read. A
//!   `cancel()` after the abort drops a refusal not yet delivered, and an
//!   abort of a walk that has ended owes none.
//! - A list's `first_page()` reads its first page alone and ends the walk; it is
//!   refused `canceled` once `cancel()` or an abandoned read has happened,
//!   whether or not a read started, else `READ_STARTED` once any read has begun.
//! - `span()` is the `traceparent` of the span covering the whole walk, or
//!   `None` when that span is not recording.
//!
//! The walk span ends exactly once: `ok` when the source runs out, `error`
//! when it fails, `unset` when the walk is abandoned.

use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use api_bones_page::{ListCall as PageWalk, Page, PagedRequest, PagedResponse};
use api_bones_rt::{BoxStream, MaybeSend, MaybeSync};
use futures_util::StreamExt as _;
use futures_util::future::{AbortHandle, AbortRegistration, Abortable};

use crate::call::{AbortFlag, LatestAttempt};
use crate::error::Error;
use crate::span::{ActiveSpan, SpanStatus};

/// A list: one [`Page`] per `next()`.
pub type ListCall<T> = Handle<Page<T>>;

/// A stream: one item per `next()`.
pub type Stream<T> = Handle<T>;

/// A batch: the next delivered chunk per `next()`, in request order.
pub type Batch<T> = Handle<Vec<Result<T, Error>>>;

/// A source that has not run out, and the span of its walk.
struct Live<T> {
    stream: BoxStream<'static, Result<T, Error>>,
    /// `None` for a handle that refused before any span could open.
    span: Option<ActiveSpan>,
}

impl<T> Live<T> {
    /// Ends the walk. The source is released before its span ends.
    fn finish(self, status: SpanStatus, error: Option<&Error>) {
        let Self { stream, span } = self;
        drop(stream);
        match (span, error) {
            (Some(span), Some(error)) => span.fail(error),
            (Some(span), None) => span.end(status),
            (None, _) => {}
        }
    }
}

enum Phase<T> {
    /// Waiting for a `next()`.
    Idle(Live<T>),
    /// A `next()` is pending and holds the source.
    Busy,
    /// Ran out, failed or was abandoned.
    Finished,
}

struct Inner<T> {
    phase: Phase<T>,
    /// Aborts the pending `next()`.
    abort: Option<AbortHandle>,
    canceled: bool,
    /// An abort ended the walk with no read pending, so the next read still
    /// has to be refused `canceled`.
    abort_unreported: bool,
    /// A read began: a `next()` that found the source, or a `first_page()`.
    started: bool,
    /// The record of the latest send of the source: what a `canceled` of the
    /// handle's own states the socket facts from.
    latest: Arc<LatestAttempt>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A source taken for one read, and what lets `cancel()` abandon that read.
type Claim<T> = (Live<T>, AbortRegistration);

/// What a read leaves of its walk once it delivered a result.
#[derive(Clone, Copy)]
enum Read {
    /// The walk goes on.
    Next,
    /// The walk ends `ok`: a first page read alone.
    Only,
}

/// Frees a handle whose pending read was dropped before it finished, and marks
/// the walk canceled as `cancel()` does.
struct Release<'a, T> {
    inner: &'a Mutex<Inner<T>>,
    /// Cleared once the read ran to its end.
    armed: bool,
}

impl<T> Drop for Release<'_, T> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut inner = locked(self.inner);
        inner.abort = None;
        if matches!(inner.phase, Phase::Busy) {
            inner.phase = Phase::Finished;
            inner.canceled = true;
        }
    }
}

/// A source of results with `next()`, `cancel()` and `span()`.
pub struct Handle<T> {
    inner: Mutex<Inner<T>>,
    span: Option<String>,
    /// The pages a list reads ahead, read when its first page is requested.
    prefetch: Option<Arc<AtomicU8>>,
    /// Where a list starts, read when its first page is requested.
    start: Option<StartCell>,
    /// The caller's abort signal, looked at when a read is asked for: the
    /// task that reacts to it may not have run yet.
    signal: Option<AbortFlag>,
    /// The span host the handle was opened at, which a read that starts no
    /// span of its own relays its events to.
    #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
    origin: Option<wasm_bindgen::JsValue>,
}

impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle")
            .field("span", &self.span)
            .finish_non_exhaustive()
    }
}

impl<T: MaybeSend + 'static> Handle<T> {
    /// A handle over `stream`, whose walk `span` ends with the handle.
    #[must_use]
    pub fn new(stream: BoxStream<'static, Result<T, Error>>, span: ActiveSpan) -> Self {
        let traceparent = span.recorded_traceparent();
        let live = Live {
            stream,
            span: Some(span),
        };
        Self::idle(traceparent, live)
    }

    /// A handle with no span whose first `next()` fails with `error`: a call
    /// refused before its walk could open. Every `next()` after it gives
    /// `None`.
    #[must_use]
    pub fn refused(error: Error) -> Self {
        let live = Live {
            stream: Box::pin(futures_util::stream::once(std::future::ready(Err(error)))),
            span: None,
        };
        Self::idle(None, live)
    }

    /// A handle that has read nothing from `live`.
    fn idle(traceparent: Option<String>, live: Live<T>) -> Self {
        Self {
            span: traceparent,
            inner: Mutex::new(Inner {
                phase: Phase::Idle(live),
                abort: None,
                canceled: false,
                abort_unreported: false,
                started: false,
                latest: Arc::default(),
            }),
            prefetch: None,
            start: None,
            signal: None,
            #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
            origin: None,
        }
    }

    /// A handle for a call whose abort signal had already fired, so it was
    /// never made: it is aborted before its first read.
    #[must_use]
    pub(crate) fn born_aborted() -> Self {
        let handle = Self::refused(Error::canceled());
        handle.abort();
        handle
    }

    /// This handle, over a source whose sends `latest` records.
    #[must_use]
    pub(crate) fn recording(self, latest: Arc<LatestAttempt>) -> Self {
        locked(&self.inner).latest = latest;
        self
    }

    /// This handle, which is aborted by the first read asked for once
    /// `signal` has fired. A read already pending is abandoned by whoever
    /// waits for the signal.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    #[must_use]
    pub(crate) fn watching(mut self, signal: AbortFlag) -> Self {
        self.signal = Some(signal);
        self
    }

    /// This handle, opened at the span host `origin`.
    #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
    #[must_use]
    pub(crate) fn opened_at(mut self, origin: Option<wasm_bindgen::JsValue>) -> Self {
        self.origin = origin;
        self
    }

    /// Binds the poll under way to the span host the handle was opened at.
    #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
    fn bind_origin(&self) {
        if let Some(origin) = &self.origin {
            crate::span::bind(origin);
        }
    }

    fn observe_signal(&self) {
        if self.signal.as_ref().is_some_and(AbortFlag::is_aborted) {
            self.abort();
        }
    }

    /// Ends the walk because its caller's abort signal fired:
    /// [`Handle::cancel`], except that with no read pending on an open walk
    /// the next read is refused `canceled` once. Safe to call again.
    pub(crate) fn abort(&self) {
        let inner = locked(&self.inner);
        let unreported = inner.abort_unreported || matches!(inner.phase, Phase::Idle(_));
        Self::abandon(inner, unreported);
    }

    /// This handle, whose source reads the pages it fetches ahead from
    /// `ahead`, and where it starts from `start`, when its first result is
    /// requested.
    #[must_use]
    pub(crate) fn reading_ahead(mut self, ahead: Arc<AtomicU8>, start: StartCell) -> Self {
        self.prefetch = Some(ahead);
        self.start = Some(start);
        self
    }

    /// The next result; `None` once the source has run out or the handle was
    /// canceled.
    ///
    /// # Errors
    /// `HANDLE_BUSY` when another `next()` is pending, `canceled` when this
    /// one was abandoned by `cancel()` or is the one read an abort refuses, and the source's own failure, after
    /// which the handle is finished.
    pub async fn next(&self) -> Result<Option<T>, Error> {
        #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
        self.bind_origin();
        self.observe_signal();
        let claim = Self::claim(&mut locked(&self.inner))?;
        match claim {
            Some(claim) => self.drive(claim, Read::Next).await,
            None => Ok(None),
        }
    }

    /// Takes the source for one read; `None` once the walk is over. The caller
    /// holds the lock, so what it checked and set under it holds for this read.
    fn claim(inner: &mut Inner<T>) -> Result<Option<Claim<T>>, Error> {
        match std::mem::replace(&mut inner.phase, Phase::Busy) {
            Phase::Finished => {
                inner.phase = Phase::Finished;
                if std::mem::take(&mut inner.abort_unreported) {
                    Err(inner.latest.canceled())
                } else {
                    Ok(None)
                }
            }
            Phase::Busy => Err(Error::handle_busy()),
            Phase::Idle(live) => {
                inner.started = true;
                let (abort, registration) = AbortHandle::new_pair();
                inner.abort = Some(abort);
                Ok(Some((live, registration)))
            }
        }
    }

    /// Runs a claimed read to its end.
    async fn drive(
        &self,
        (mut live, registration): Claim<T>,
        read: Read,
    ) -> Result<Option<T>, Error> {
        let mut release = Release {
            inner: &self.inner,
            armed: true,
        };
        let outcome = Abortable::new(
            async move {
                let item = live.stream.next().await;
                (live, item)
            },
            registration,
        )
        .await;
        // The read ran to its end: what follows settles the phase itself, and
        // once the lock is free the handle may belong to the next read.
        release.armed = false;
        let mut inner = locked(&self.inner);
        inner.abort = None;
        let Ok((live, item)) = outcome else {
            inner.phase = Phase::Finished;
            return Err(inner.latest.canceled());
        };
        let canceled = inner.canceled;
        match item {
            Some(Ok(value)) if !canceled && matches!(read, Read::Only) => {
                inner.phase = Phase::Finished;
                drop(inner);
                live.finish(SpanStatus::Ok, None);
                Ok(Some(value))
            }
            Some(Ok(value)) if !canceled => {
                inner.phase = Phase::Idle(live);
                Ok(Some(value))
            }
            Some(Err(error)) => {
                inner.phase = Phase::Finished;
                drop(inner);
                live.finish(SpanStatus::Error, Some(&error));
                Err(error)
            }
            _ => {
                inner.phase = Phase::Finished;
                let latest = Arc::clone(&inner.latest);
                drop(inner);
                live.finish(
                    if canceled {
                        SpanStatus::Unset
                    } else {
                        SpanStatus::Ok
                    },
                    None,
                );
                if canceled {
                    // The source is dropped, so its send has its record.
                    Err(latest.canceled())
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// Abandons the walk. A pending `next()` fails with `canceled`; a `next()`
    /// asked before that read has ended is refused `HANDLE_BUSY`, and every
    /// one after it gives `None`. Safe to call again.
    pub fn cancel(&self) {
        #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
        self.bind_origin();
        Self::abandon(locked(&self.inner), false);
    }

    /// What `cancel()` and an abort share, under the lock the caller already
    /// holds. `abort_unreported` says whether a read is still to be refused.
    fn abandon(mut inner: MutexGuard<'_, Inner<T>>, abort_unreported: bool) {
        inner.canceled = true;
        inner.abort_unreported = abort_unreported;
        if let Some(abort) = inner.abort.take() {
            abort.abort();
        }
        let idle = if matches!(inner.phase, Phase::Idle(_)) {
            Some(std::mem::replace(&mut inner.phase, Phase::Finished))
        } else {
            None
        };
        drop(inner);
        drop(idle);
    }

    /// The `traceparent` of the walk's span; `None` when it is not recording.
    #[must_use]
    pub fn span(&self) -> Option<String> {
        self.span.clone()
    }
}

/// The prefetch cell of a list that has not been given one.
pub(crate) const PREFETCH_UNSET: u8 = u8::MAX;

/// The prefetch cell of a list asked for its first page alone.
const PREFETCH_FIRST_PAGE: u8 = u8::MAX - 1;

/// How a list's first request reads, decided when it is made.
#[derive(Clone, Copy)]
pub(crate) enum Reading {
    /// Every page, with the prefetch the handle was given (`None` when none).
    Walk(Option<u8>),
    /// The first page alone: one request, no cursor followed, nothing fetched
    /// ahead.
    FirstPage,
}

/// The start cursor of a list: `None` until the handle is given one.
pub(crate) type StartCell = Arc<Mutex<Option<String>>>;

/// The pages of `call` as `reading` says, from `start` when one was given.
pub(crate) fn read_pages<Req, Resp>(
    call: PageWalk<Req, Resp>,
    reading: Reading,
    start: Option<String>,
) -> BoxStream<'static, Result<Page<Resp::Item>, Error>>
where
    Req: PagedRequest,
    Resp: PagedResponse,
    Resp::Item: MaybeSend + MaybeSync + 'static,
{
    let call = match start {
        Some(cursor) => call.resume_at(cursor),
        None => call,
    };
    match reading {
        Reading::FirstPage => Box::pin(
            futures_util::stream::once(call.first_page()).map(|page| page.map_err(Error::from)),
        ),
        Reading::Walk(chosen) => {
            let call = match chosen {
                Some(pages) => call.prefetch(pages),
                None => call,
            };
            Box::pin(call.pages().map(|page| page.map_err(Error::from)))
        }
    }
}

/// A page stream built when its first result is requested, from the reading
/// its handle was given by then.
pub(crate) fn opened_late<Item: MaybeSend + 'static>(
    ahead: Arc<AtomicU8>,
    start: StartCell,
    build: impl FnOnce(Reading, Option<String>) -> BoxStream<'static, Result<Page<Item>, Error>>
    + MaybeSend
    + 'static,
) -> BoxStream<'static, Result<Page<Item>, Error>> {
    Box::pin(
        futures_util::stream::once(async move {
            let reading = match ahead.load(Ordering::Acquire) {
                PREFETCH_FIRST_PAGE => Reading::FirstPage,
                PREFETCH_UNSET => Reading::Walk(None),
                chosen => Reading::Walk(Some(chosen)),
            };
            let start = locked(&start).take();
            build(reading, start)
        })
        .flatten(),
    )
}

impl<Item: MaybeSend + MaybeSync + 'static> Handle<Page<Item>> {
    /// A list handle that walks the pages of `call`.
    #[must_use]
    pub fn pages<Req, Resp>(call: PageWalk<Req, Resp>, span: ActiveSpan) -> Self
    where
        Req: PagedRequest,
        Resp: PagedResponse<Item = Item>,
    {
        let ahead = Arc::new(AtomicU8::new(PREFETCH_UNSET));
        let start = StartCell::default();
        let stream = opened_late(
            Arc::clone(&ahead),
            Arc::clone(&start),
            move |reading, from| read_pages(call, reading, from),
        );
        Self::new(stream, span).reading_ahead(ahead, start)
    }

    /// This list reading `pages` ahead of its consumer: 0 reads only the pages
    /// asked for, any larger value reads one ahead. It takes effect when the
    /// first page is requested; after that it changes nothing.
    #[must_use]
    pub fn with_prefetch(self, pages: u8) -> Self {
        self.set_prefetch(pages);
        self
    }

    /// [`Handle::with_prefetch`] on a list that is kept. A list asked for its
    /// first page alone ignores it.
    pub fn set_prefetch(&self, pages: u8) {
        if let Some(ahead) = &self.prefetch {
            // A first page already asked for reads none ahead whatever is
            // set, so the value is left alone then.
            let mut now = ahead.load(Ordering::Acquire);
            while now != PREFETCH_FIRST_PAGE {
                match ahead.compare_exchange_weak(
                    now,
                    pages.min(1),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(seen) => now = seen,
                }
            }
        }
    }

    /// This list starting at `cursor`, as a former page named it; empty = the
    /// first page. A list started at a non-empty cursor neither reads nor
    /// writes the revision cache. Once any read has begun it changes nothing.
    #[must_use]
    pub fn resume_at(self, cursor: String) -> Self {
        self.set_resume_at(cursor);
        self
    }

    /// [`Handle::resume_at`] on a list that is kept.
    pub fn set_resume_at(&self, cursor: String) {
        let Some(start) = &self.start else {
            return;
        };
        let inner = locked(&self.inner);
        if !inner.started {
            *locked(start) = Some(cursor);
        }
    }

    /// Every item of every page left to read, in order. A page that fails
    /// fails the whole read: no partial list is returned.
    ///
    /// # Errors
    ///
    /// As [`Handle::next`].
    pub async fn collect_all(&self) -> Result<Vec<Item>, Error>
    where
        Item: Clone,
    {
        let mut all = Vec::new();
        while let Some(page) = self.next().await? {
            all.extend_from_slice(&page.items);
        }
        Ok(all)
    }

    /// The first page alone: exactly one request with nothing fetched ahead,
    /// whatever prefetch was set. The walk then ends, so its span ends `ok`
    /// once and a later `next()` gives `None` with no request.
    ///
    /// # Errors
    /// `canceled` once `cancel()` was called or a read was abandoned, whether
    /// or not a read started (checked first), else `READ_STARTED` once any read
    /// has begun, `canceled` when this read is abandoned, and the source's own failure, after which
    /// the handle is finished.
    pub async fn first_page(&self) -> Result<Page<Item>, Error> {
        #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
        self.bind_origin();
        self.observe_signal();
        let claim = {
            let mut inner = locked(&self.inner);
            if inner.canceled {
                // This is the read an abort refuses.
                inner.abort_unreported = false;
                return Err(inner.latest.canceled());
            }
            if inner.started {
                return Err(Error::read_started());
            }
            // Set before the claim frees the lock: no other read can build the
            // walk from this value, and none can precede it.
            if let Some(ahead) = &self.prefetch {
                ahead.store(PREFETCH_FIRST_PAGE, Ordering::Release);
            }
            Self::claim(&mut inner)?
        };
        let page = match claim {
            Some(claim) => self.drive(claim, Read::Only).await?,
            None => None,
        };
        page.ok_or_else(|| Error::internal("the list ended before its first page"))
    }

    /// [`Handle::cancel`] for a walk that is still open, a pending read
    /// included; nothing for one that has ended, so a later `first_page()` is
    /// refused as it was before. A fired signal is looked at first, so the
    /// walk it ended keeps its refusal.
    pub(crate) fn leave(&self) {
        #[cfg(all(feature = "testkit", feature = "wasm", target_arch = "wasm32"))]
        self.bind_origin();
        self.observe_signal();
        let inner = locked(&self.inner);
        if !matches!(inner.phase, Phase::Finished) {
            Self::abandon(inner, false);
        }
    }
}

impl<Item: MaybeSend + MaybeSync + Clone + 'static> Handle<Item> {
    /// A stream handle that walks every item of `call`.
    #[must_use]
    pub fn items<Req, Resp>(call: PageWalk<Req, Resp>, span: ActiveSpan) -> Self
    where
        Req: PagedRequest,
        Resp: PagedResponse<Item = Item>,
    {
        Self::new(
            Box::pin(call.items().map(|item| item.map_err(Error::from))),
            span,
        )
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::{Context, Poll};

    use api_bones_page::Fetch;
    use connectrpc::ConnectError;
    use futures_util::FutureExt as _;
    use futures_util::stream;
    use futures_util::task::noop_waker_ref;

    use crate::ctx::CallCtx;
    use crate::span::{Attributes, SpanEnd, SpanKind, SpanSink, SpanStart, SpanStarted, Tracer};
    use crate::test_pages::{Request, Response, counted_pages, walk_of};

    const WALK: &str = "00-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-bbbbbbbbbbbbbbbb-01";

    #[derive(Default)]
    struct Sink {
        ends: Mutex<Vec<SpanEnd>>,
    }

    impl SpanSink for Sink {
        fn start(&self, _: &SpanStart) -> SpanStarted {
            SpanStarted::recording(WALK)
        }

        fn end(&self, end: &SpanEnd) {
            self.ends.lock().unwrap().push(end.clone());
        }
    }

    impl Sink {
        fn statuses(&self) -> Vec<SpanStatus> {
            self.ends
                .lock()
                .unwrap()
                .iter()
                .map(|end| end.status)
                .collect()
        }
    }

    fn walk(sink: &Arc<Sink>) -> ActiveSpan {
        Tracer::new(Arc::<Sink>::clone(sink))
            .start(
                "walk",
                SpanKind::Internal,
                &CallCtx::default(),
                Attributes::new(),
            )
            .unwrap()
    }

    fn handle_of(results: Vec<Result<u32, Error>>, sink: &Arc<Sink>) -> Handle<u32> {
        Handle::new(Box::pin(stream::iter(results)), walk(sink))
    }

    fn poll_once<F: Future>(future: &mut Pin<Box<F>>) -> Poll<F::Output> {
        future
            .as_mut()
            .poll(&mut Context::from_waker(noop_waker_ref()))
    }

    #[tokio::test]
    async fn a_handle_yields_its_results_then_none_forever() {
        let sink = Arc::new(Sink::default());
        let handle = handle_of(vec![Ok(1), Ok(2)], &sink);
        assert_eq!(handle.next().await, Ok(Some(1)));
        assert_eq!(handle.next().await, Ok(Some(2)));
        assert!(sink.statuses().is_empty(), "the walk is still open");
        assert_eq!(handle.next().await, Ok(None));
        assert_eq!(handle.next().await, Ok(None));
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok], "the span ends once");
    }

    #[tokio::test]
    async fn a_failure_ends_the_walk_and_its_span_as_an_error() {
        let sink = Arc::new(Sink::default());
        let handle = handle_of(vec![Ok(1), Err(Error::internal("boom")), Ok(3)], &sink);
        assert_eq!(handle.next().await, Ok(Some(1)));
        assert_eq!(handle.next().await, Err(Error::internal("boom")));
        assert_eq!(handle.next().await, Ok(None));
        let ends = sink.ends.lock().unwrap();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].status, SpanStatus::Error);
        assert_eq!(
            ends[0].error.as_deref(),
            Some("internal INTERNAL_SERVER_ERROR")
        );
    }

    #[tokio::test]
    async fn a_refused_handle_fails_its_first_next_and_has_no_span() {
        let handle: Handle<u32> = Handle::refused(Error::internal("no ids"));
        assert_eq!(handle.span(), None);
        assert_eq!(handle.next().await, Err(Error::internal("no ids")));
        assert_eq!(handle.next().await, Ok(None));
        handle.cancel();
        assert_eq!(handle.next().await, Ok(None));
    }

    #[tokio::test]
    async fn an_overlapping_next_is_refused_and_cancel_abandons_the_pending_one() {
        let sink = Arc::new(Sink::default());
        let handle: Handle<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut first = Box::pin(handle.next());
        assert!(poll_once(&mut first).is_pending());
        assert_eq!(
            handle.next().now_or_never(),
            Some(Err(Error::handle_busy()))
        );
        assert!(
            poll_once(&mut first).is_pending(),
            "the refusal left it alone"
        );
        handle.cancel();
        handle.cancel();
        assert_eq!(poll_once(&mut first), Poll::Ready(Err(Error::canceled())));
        assert_eq!(handle.next().await, Ok(None));
        assert_eq!(sink.statuses(), vec![SpanStatus::Unset]);
    }

    #[tokio::test]
    async fn leave_cancels_a_walk_still_open_whether_or_not_a_read_started() {
        for read_first in [false, true] {
            let sink = Arc::new(Sink::default());
            let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
            if read_first {
                handle.next().await.unwrap().expect("a page");
            }
            handle.leave();
            handle.leave();
            assert_eq!(
                handle.first_page().await.expect_err("canceled"),
                Error::canceled()
            );
            assert!(handle.next().await.unwrap().is_none());
            assert_eq!(
                sink.statuses(),
                vec![SpanStatus::Unset],
                "read first: {read_first}"
            );
        }
    }

    #[tokio::test]
    async fn leave_changes_nothing_on_a_walk_that_has_ended() {
        for (fails, status) in [(false, SpanStatus::Ok), (true, SpanStatus::Error)] {
            let sink = Arc::new(Sink::default());
            let handle: ListCall<u32> = Handle::pages(list(fails), walk(&sink));
            while let Ok(Some(_)) = handle.next().await {}
            handle.leave();
            assert_eq!(
                handle.first_page().await.expect_err("a read began"),
                Error::read_started()
            );
            assert!(handle.next().await.unwrap().is_none());
            assert_eq!(sink.statuses(), vec![status], "fails: {fails}");
        }
    }

    #[tokio::test]
    async fn leave_changes_nothing_after_a_first_page_ended_the_walk() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.first_page().await.expect("the first page");
        handle.leave();
        assert_eq!(
            handle.first_page().await.expect_err("a read began"),
            Error::read_started()
        );
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok]);
    }

    #[tokio::test]
    async fn leave_abandons_a_pending_read() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut pending = Box::pin(handle.next());
        assert!(poll_once(&mut pending).is_pending());
        handle.leave();
        let Poll::Ready(outcome) = poll_once(&mut pending) else {
            panic!("leaving abandoned the pending read");
        };
        assert_eq!(outcome.expect_err("abandoned"), Error::canceled());
        assert!(handle.next().await.unwrap().is_none());
        assert_eq!(
            handle.first_page().await.expect_err("canceled"),
            Error::canceled()
        );
        assert_eq!(sink.statuses(), vec![SpanStatus::Unset]);
    }

    #[tokio::test]
    async fn a_dropped_next_abandons_the_walk() {
        let sink = Arc::new(Sink::default());
        let handle: Handle<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut pending = Box::pin(handle.next());
        assert!(poll_once(&mut pending).is_pending());
        drop(pending);
        assert_eq!(
            handle.next().await,
            Ok(None),
            "no HANDLE_BUSY after the drop"
        );
        assert_eq!(sink.statuses(), vec![SpanStatus::Unset]);
    }

    #[tokio::test]
    async fn cancel_between_results_is_idempotent_and_ends_the_span_unset() {
        let sink = Arc::new(Sink::default());
        let handle = handle_of(vec![Ok(1), Ok(2)], &sink);
        assert_eq!(handle.next().await, Ok(Some(1)));
        handle.cancel();
        handle.cancel();
        assert_eq!(handle.next().await, Ok(None));
        assert_eq!(sink.statuses(), vec![SpanStatus::Unset]);
    }

    #[test]
    fn span_is_the_walk_traceparent_when_recording() {
        let sink = Arc::new(Sink::default());
        let handle = handle_of(vec![], &sink);
        assert_eq!(handle.span().as_deref(), Some(WALK));
        assert!(format!("{handle:?}").contains(WALK));
        let silent: Handle<u32> = Handle::new(
            Box::pin(stream::empty()),
            Tracer::default()
                .start(
                    "walk",
                    SpanKind::Internal,
                    &CallCtx::default(),
                    Attributes::new(),
                )
                .unwrap(),
        );
        assert_eq!(silent.span(), None);
    }

    fn list(fail_on_second: bool) -> PageWalk<Request, Response<u32>> {
        let fetch: Fetch<Request, Response<u32>> = Arc::new(move |request: Request| {
            Box::pin(async move {
                match request.cursor.as_str() {
                    "" => Ok(Response {
                        items: vec![1, 2],
                        next: "c2",
                    }),
                    _ if fail_on_second => Err(ConnectError::internal("page two failed")),
                    _ => Ok(Response {
                        items: vec![3],
                        next: "",
                    }),
                }
            })
        });
        walk_of(fetch)
    }

    #[tokio::test]
    async fn a_list_handle_yields_one_page_per_next() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        let first = handle.next().await.unwrap().unwrap();
        assert_eq!(&*first.items, &[1, 2]);
        assert!(first.has_next);
        assert_eq!(first.revision, "r1");
        let second = handle.next().await.unwrap().unwrap();
        assert_eq!(&*second.items, &[3]);
        assert!(!second.has_next);
        assert!(handle.next().await.unwrap().is_none());
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok]);
    }

    #[tokio::test]
    async fn a_list_failure_names_the_pages_delivered_before_it() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(true), walk(&sink));
        handle.next().await.unwrap().unwrap();
        let error = handle.next().await.unwrap_err();
        assert_eq!(error.platform, "INTERNAL_SERVER_ERROR");
        let page = error.page().unwrap();
        assert_eq!(page.delivered_pages, 1);
        assert_eq!(page.delivered_items, 2);
        assert_eq!(sink.statuses(), vec![SpanStatus::Error]);
    }

    #[tokio::test]
    async fn a_list_reads_one_page_ahead_unless_told_not_to() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages();
        let ahead: ListCall<u32> = Handle::pages(call, walk(&sink));
        ahead.next().await.unwrap().unwrap();
        for _ in 0..100 {
            if fetched.load(Ordering::SeqCst) == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fetched.load(Ordering::SeqCst), 2);

        let (call, fetched) = counted_pages();
        let asked: ListCall<u32> = Handle::pages(call, walk(&sink)).with_prefetch(0);
        asked.next().await.unwrap().unwrap();
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        asked.next().await.unwrap().unwrap();
        assert_eq!(fetched.load(Ordering::SeqCst), 2);

        // A larger value is one page ahead, and a later setting wins.
        let (call, fetched) = counted_pages();
        let reset: ListCall<u32> = Handle::pages(call, walk(&sink))
            .with_prefetch(0)
            .with_prefetch(9);
        reset.next().await.unwrap().unwrap();
        for _ in 0..100 {
            if fetched.load(Ordering::SeqCst) == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fetched.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_handle_that_is_no_list_ignores_a_prefetch() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::new(Box::pin(stream::empty()), walk(&sink));
        assert!(handle.with_prefetch(0).next().await.unwrap().is_none());
    }

    /// Lets every task the runtime has ready run, so a fetch ahead would show.
    async fn settle() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }

    fn page_of(items: Vec<u32>) -> Page<u32> {
        Page {
            from_cache: false,
            has_next: false,
            items: items.into(),
            revision: String::new(),
            total: None,
        }
    }

    #[tokio::test]
    async fn a_first_page_makes_one_request_reads_nothing_ahead_and_ends_the_walk_ok() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages();
        let handle: ListCall<u32> = Handle::pages(call, walk(&sink));
        let first = handle.first_page().await.unwrap();
        assert_eq!(&*first.items, &[1, 2]);
        assert!(first.has_next, "the list has a page after it");
        settle().await;
        assert_eq!(
            fetched.load(Ordering::SeqCst),
            1,
            "no cursor, nothing ahead"
        );
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok], "the span ends once");
        assert!(handle.next().await.unwrap().is_none());
        assert!(handle.next().await.unwrap().is_none());
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1, "no request after it");
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok]);
    }

    #[tokio::test]
    async fn a_first_page_ignores_the_prefetch_set_before_and_after_it() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages();
        let handle: ListCall<u32> = Handle::pages(call, walk(&sink));
        handle.set_prefetch(1);
        handle.first_page().await.unwrap();
        handle.set_prefetch(0);
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        let prefetch = handle.prefetch.as_ref().unwrap();
        assert_eq!(prefetch.load(Ordering::SeqCst), PREFETCH_FIRST_PAGE);
    }

    #[tokio::test]
    async fn a_list_resumed_at_a_cursor_reads_from_it_until_a_read_began() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages::<u32>();
        let list: ListCall<u32> = Handle::pages(call, walk(&sink)).resume_at("c2".to_owned());
        assert_eq!(list.next().await.unwrap().unwrap().items.to_vec(), vec![3]);
        list.set_resume_at(String::new());
        assert!(list.next().await.unwrap().is_none());
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_first_page_is_read_at_the_cursor_the_list_was_resumed_at() {
        let sink = Arc::new(Sink::default());
        let (call, _) = counted_pages::<u32>();
        let list: ListCall<u32> = Handle::pages(call, walk(&sink)).resume_at("c2".to_owned());
        assert_eq!(list.first_page().await.unwrap().items.to_vec(), vec![3]);
    }

    #[tokio::test]
    async fn an_empty_cursor_resumes_at_the_first_page() {
        let sink = Arc::new(Sink::default());
        let (call, _) = counted_pages::<u32>();
        let list: ListCall<u32> = Handle::pages(call, walk(&sink))
            .resume_at("c2".to_owned())
            .resume_at(String::new());
        assert_eq!(
            list.next().await.unwrap().unwrap().items.to_vec(),
            vec![1, 2]
        );
    }

    #[tokio::test]
    async fn a_handle_that_is_no_list_ignores_a_resume_cursor() {
        let sink = Arc::new(Sink::default());
        let handle: Handle<Page<u32>> =
            Handle::new(Box::pin(futures_util::stream::empty()), walk(&sink));
        handle.set_resume_at("c2".to_owned());
        assert!(handle.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_prefetch_set_on_a_kept_list_is_read_at_its_first_page() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages();
        let handle: ListCall<u32> = Handle::pages(call, walk(&sink));
        handle.set_prefetch(0);
        handle.next().await.unwrap().unwrap();
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        handle.set_prefetch(1);
        handle.next().await.unwrap().unwrap();
        assert_eq!(fetched.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_first_page_after_a_read_began_is_refused_read_started() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.next().await.unwrap().unwrap();
        let refusal = handle.first_page().await.unwrap_err();
        assert_eq!(refusal, Error::read_started());
        assert_eq!(refusal.platform, "CONFLICT");
        assert!(
            handle.next().await.unwrap().is_some(),
            "the refusal left the walk alone"
        );

        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.first_page().await.unwrap();
        assert_eq!(
            handle.first_page().await.unwrap_err(),
            Error::read_started()
        );
    }

    /// Reads pages until the walk ends or fails, as a `pages()` adapter does:
    /// it never cancels a walk the core ended.
    async fn walk_out(handle: &ListCall<u32>) -> Result<(), Error> {
        while handle.next().await?.is_some() {}
        Ok(())
    }

    #[tokio::test]
    async fn a_first_page_after_a_walk_that_ran_out_is_read_started_not_canceled() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages();
        let handle: ListCall<u32> = Handle::pages(call, walk(&sink)).with_prefetch(0);
        walk_out(&handle).await.unwrap();
        assert_eq!(
            handle.first_page().await.unwrap_err(),
            Error::read_started()
        );
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 2);
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok]);
    }

    #[tokio::test]
    async fn a_first_page_after_a_refused_walk_is_read_started_not_canceled() {
        let sink = Arc::new(Sink::default());
        let fetched = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let served = Arc::clone(&fetched);
        let fetch: Fetch<Request, Response<u32>> = Arc::new(move |request: Request| {
            served.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if request.cursor.is_empty() {
                    Ok(Response {
                        items: vec![1, 2],
                        next: "c2",
                    })
                } else {
                    Err(ConnectError::failed_precondition("the cursor expired"))
                }
            })
        });
        let handle: ListCall<u32> = Handle::pages(walk_of(fetch), walk(&sink)).with_prefetch(0);
        let refusal = walk_out(&handle).await.unwrap_err();
        assert_ne!(refusal, Error::canceled());
        assert_eq!(
            handle.first_page().await.unwrap_err(),
            Error::read_started()
        );
        assert!(handle.next().await.unwrap().is_none());
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 2);
        assert_eq!(sink.statuses(), vec![SpanStatus::Error]);

        // A `cancel()` is still remembered over a walk that already ended.
        handle.cancel();
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
    }

    #[tokio::test]
    async fn a_read_beside_a_pending_first_page_is_busy_and_cannot_widen_it() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages();
        let handle: ListCall<u32> = Handle::pages(call, walk(&sink));
        let mut first = Box::pin(handle.first_page());
        let polled = poll_once(&mut first);
        if polled.is_pending() {
            assert_eq!(handle.next().await.unwrap_err(), Error::handle_busy());
        }
        let page = match polled {
            Poll::Ready(outcome) => outcome,
            Poll::Pending => first.await,
        }
        .unwrap();
        assert_eq!(&*page.items, &[1, 2]);
        assert!(handle.next().await.unwrap().is_none());
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_list_given_an_out_of_range_prefetch_still_walks_every_page() {
        let sink = Arc::new(Sink::default());
        for pages in [u8::MAX - 1, u8::MAX] {
            let (call, fetched) = counted_pages();
            let handle: ListCall<u32> = Handle::pages(call, walk(&sink)).with_prefetch(pages);
            walk_out(&handle).await.unwrap();
            assert_eq!(fetched.load(Ordering::SeqCst), 2);
        }
    }

    #[tokio::test]
    async fn a_first_page_while_a_read_is_pending_is_refused_and_leaves_it_alone() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut pending = Box::pin(handle.next());
        assert!(poll_once(&mut pending).is_pending());
        assert_eq!(
            handle.first_page().await.unwrap_err(),
            Error::read_started()
        );
        assert!(poll_once(&mut pending).is_pending());
    }

    #[tokio::test]
    async fn a_first_page_after_cancel_is_canceled_and_a_pending_one_is_abandoned() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.cancel();
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
        assert!(handle.next().await.unwrap().is_none());

        let handle: ListCall<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut pending = Box::pin(handle.first_page());
        assert!(poll_once(&mut pending).is_pending());
        handle.cancel();
        let Poll::Ready(outcome) = poll_once(&mut pending) else {
            panic!("the cancel abandoned the pending read");
        };
        assert_eq!(outcome.unwrap_err(), Error::canceled());
    }

    #[tokio::test]
    async fn cancel_wins_over_a_started_read_and_an_abandoned_read_keeps_the_handle_busy() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.next().await.unwrap().unwrap();
        handle.cancel();
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());

        let handle: ListCall<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut pending = Box::pin(handle.next());
        assert!(poll_once(&mut pending).is_pending());
        handle.cancel();
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
        assert_eq!(
            handle
                .next()
                .now_or_never()
                .map(|read| read.map(|page| page.map(|page| page.items))),
            Some(Err(Error::handle_busy())),
            "the abandoned read has not ended"
        );
        assert_eq!(
            poll_once(&mut pending).map(|read| read.map(|page| page.map(|page| page.items))),
            Poll::Ready(Err(Error::canceled()))
        );
        assert_eq!(
            handle.next().await.map(|page| page.map(|page| page.items)),
            Ok(None)
        );
    }

    /// Reads an aborted list that had no read pending: one refusal, then the
    /// end, and a first page refused throughout.
    async fn refuses_once_then_ends(handle: &ListCall<u32>) {
        assert_eq!(handle.next().await.unwrap_err(), Error::canceled());
        assert!(handle.next().await.unwrap().is_none());
        assert!(handle.next().await.unwrap().is_none());
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
        assert!(handle.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_abort_before_the_list_call_refuses_one_read_then_ends() {
        refuses_once_then_ends(&Handle::born_aborted()).await;

        let handle: ListCall<u32> = Handle::born_aborted();
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
        assert!(handle.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_abort_before_any_read_or_between_reads_refuses_one_read_then_ends() {
        for reads in [0, 1, 2] {
            let sink = Arc::new(Sink::default());
            let (call, fetched) = counted_pages();
            let handle: ListCall<u32> = Handle::pages(call, walk(&sink)).with_prefetch(0);
            for _ in 0..reads {
                handle.next().await.unwrap().unwrap();
            }
            handle.abort();
            handle.abort();
            assert_eq!(sink.statuses(), vec![SpanStatus::Unset]);
            refuses_once_then_ends(&handle).await;
            settle().await;
            assert_eq!(fetched.load(Ordering::SeqCst), reads);
        }
    }

    #[tokio::test]
    async fn a_first_page_after_an_abort_is_the_one_refused_read() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.abort();
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
        handle.abort();
        assert!(handle.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_abort_refuses_a_pending_read_and_every_later_next_is_the_end() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut pending = Box::pin(handle.next());
        assert!(poll_once(&mut pending).is_pending());
        handle.abort();
        let Poll::Ready(outcome) = poll_once(&mut pending) else {
            panic!("the abort abandoned the pending read");
        };
        assert_eq!(outcome.map(|_| ()), Err(Error::canceled()));
        handle.abort();
        assert!(handle.next().await.unwrap().is_none());
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
        assert_eq!(sink.statuses(), vec![SpanStatus::Unset]);
    }

    #[tokio::test]
    async fn a_cancel_after_an_abort_ends_the_list_with_nothing_left_to_refuse() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.abort();
        handle.cancel();
        assert!(handle.next().await.unwrap().is_none());

        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink));
        handle.cancel();
        handle.abort();
        assert!(handle.next().await.unwrap().is_none());
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
    }

    #[tokio::test]
    async fn a_fired_signal_ends_the_list_before_a_read_asked_for_can_start() {
        let sink = Arc::new(Sink::default());
        let (call, fetched) = counted_pages();
        let signal = AbortFlag::new();
        let handle: ListCall<u32> = Handle::pages(call, walk(&sink))
            .with_prefetch(0)
            .watching(signal.clone());
        handle.next().await.unwrap().unwrap();
        signal.abort();
        refuses_once_then_ends(&handle).await;
        settle().await;
        assert_eq!(fetched.load(Ordering::SeqCst), 1);

        let signal = AbortFlag::new();
        let handle: ListCall<u32> =
            Handle::pages(list(false), walk(&sink)).watching(signal.clone());
        signal.abort();
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
        assert!(handle.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn leaving_after_the_signal_fired_keeps_the_one_refusal() {
        let sink = Arc::new(Sink::default());
        let signal = AbortFlag::new();
        let handle: ListCall<u32> = Handle::pages(list(false), walk(&sink))
            .with_prefetch(0)
            .watching(signal.clone());
        handle.next().await.unwrap().unwrap();
        signal.abort();
        handle.leave();
        refuses_once_then_ends(&handle).await;
        assert_eq!(sink.statuses(), vec![SpanStatus::Unset]);
    }

    #[tokio::test]
    async fn a_first_page_after_a_dropped_read_is_canceled() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::new(Box::pin(stream::pending()), walk(&sink));
        let mut pending = Box::pin(handle.next());
        assert!(poll_once(&mut pending).is_pending());
        drop(pending);
        assert_eq!(handle.first_page().await.unwrap_err(), Error::canceled());
    }

    #[tokio::test]
    async fn a_first_page_on_a_handle_that_is_no_list_reads_one_page_and_ends_it() {
        let sink = Arc::new(Sink::default());
        let handle: ListCall<u32> = Handle::new(
            Box::pin(stream::iter(vec![
                Ok(page_of(vec![7])),
                Ok(page_of(vec![8])),
            ])),
            walk(&sink),
        );
        let first = handle.first_page().await.unwrap();
        assert_eq!(&*first.items, &[7]);
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok]);
        assert!(handle.next().await.unwrap().is_none());
        assert_eq!(sink.statuses(), vec![SpanStatus::Ok]);
    }

    #[tokio::test]
    async fn a_first_page_of_a_source_that_fails_or_is_empty_fails_the_read() {
        let sink = Arc::new(Sink::default());
        let refused: ListCall<u32> = Handle::refused(Error::internal("no ids"));
        assert_eq!(
            refused.first_page().await.unwrap_err(),
            Error::internal("no ids")
        );
        assert!(refused.next().await.unwrap().is_none());

        let empty: ListCall<u32> = Handle::new(Box::pin(stream::empty()), walk(&sink));
        let error = empty.first_page().await.unwrap_err();
        assert_eq!(error.platform, "INTERNAL_SERVER_ERROR");
        assert!(error.message.contains("before its first page"));
    }

    #[tokio::test]
    async fn a_stream_handle_yields_one_item_per_next() {
        let sink = Arc::new(Sink::default());
        let handle: Stream<u32> = Handle::items(list(false), walk(&sink));
        let mut seen = Vec::new();
        while let Some(item) = handle.next().await.unwrap() {
            seen.push(item);
        }
        assert_eq!(seen, vec![1, 2, 3]);
    }
}

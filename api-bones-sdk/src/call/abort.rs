// SPDX-License-Identifier: MIT
//! Abandoning a call from outside.
//!
//! The browser binding gives every async call an `AbortSignal`. It becomes an
//! [`AbortFlag`] the export offers to the call it makes: when it fires, the
//! call abandons its send (the transport aborts it on drop) and fails with
//! `canceled`, carrying the socket facts of that send. Work no call holds the
//! flag for is dropped and fails with `canceled`. Natively a caller aborts a
//! call by dropping its future; there is no token type, though a flag works
//! there too.

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use api_bones_rt::BoxStream;
use futures_util::StreamExt as _;
use futures_util::future::{Either, select};
use futures_util::stream::unfold;

use super::attempt::LatestAttempt;
use crate::error::Error;

#[derive(Default)]
struct State {
    fired: bool,
    wakers: Vec<Waker>,
}

fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An abort that has or has not happened. Clones share one state.
#[derive(Clone, Default)]
pub struct AbortFlag {
    state: Arc<Mutex<State>>,
    #[cfg(all(feature = "wasm", target_arch = "wasm32"))]
    listener: Option<Arc<signal::Listener>>,
    /// Shared by every clone of a flag an export offers, so the export knows
    /// whether a call holds it.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    lease: Option<Arc<()>>,
}

impl std::fmt::Debug for AbortFlag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AbortFlag")
            .field("fired", &locked(&self.state).fired)
            .finish_non_exhaustive()
    }
}

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
thread_local! {
    static OFFERED: RefCell<Option<AbortFlag>> = const { RefCell::new(None) };
}

/// The flag the export being polled on this thread offers its call; none
/// outside an export.
pub(crate) fn offered() -> Option<AbortFlag> {
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    {
        OFFERED.with(|offered| offered.borrow().clone())
    }
    #[cfg(not(any(test, all(feature = "wasm", target_arch = "wasm32"))))]
    {
        None
    }
}

/// Puts the previous offer back when a poll ends, by returning, by pending or
/// by panicking.
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
struct Restore(Option<AbortFlag>);

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
impl Drop for Restore {
    fn drop(&mut self) {
        OFFERED.with(|offered| *offered.borrow_mut() = self.0.take());
    }
}

/// What `work` gives, with `abort` offered to the call it makes: a call started
/// without [`Call::with_abort`](super::Call::with_abort) takes the flag and
/// answers the abort itself. While no call holds the flag, an abort drops
/// `work` and gives `canceled`; under a flag that already fired, `work` never
/// runs.
///
/// The offer is installed for the duration of each poll only, so two exports
/// interleaved on one thread each see their own.
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
pub(crate) async fn offering<T>(
    abort: AbortFlag,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    let offer = AbortFlag {
        lease: Some(Arc::default()),
        ..abort
    };
    let mut aborted = offer.aborted();
    let mut work = std::pin::pin!(work);
    std::future::poll_fn(move |task| {
        if !offer.is_held() && Pin::new(&mut aborted).poll(task).is_ready() {
            return Poll::Ready(Err(Error::canceled()));
        }
        let polled = {
            let previous = OFFERED.with(|offered| offered.borrow_mut().replace(offer.clone()));
            let _restore = Restore(previous);
            work.as_mut().poll(task)
        };
        // A call may have let the flag go in the poll that left `work` waiting.
        if polled.is_pending() && !offer.is_held() && Pin::new(&mut aborted).poll(task).is_ready() {
            return Poll::Ready(Err(Error::canceled()));
        }
        polled
    })
    .await
}

impl AbortFlag {
    /// Whether anything but the offer itself holds this flag's lease.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    fn is_held(&self) -> bool {
        self.lease
            .as_ref()
            .is_some_and(|lease| Arc::strong_count(lease) > 1)
    }

    /// A flag that has not fired.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Fires the flag. Safe to call again.
    pub fn abort(&self) {
        let wakers = {
            let mut state = locked(&self.state);
            state.fired = true;
            std::mem::take(&mut state.wakers)
        };
        for waker in wakers {
            waker.wake();
        }
    }

    /// Whether the flag has fired.
    #[must_use]
    pub fn is_aborted(&self) -> bool {
        locked(&self.state).fired
    }

    /// A future that is ready once the flag has fired.
    #[must_use]
    pub fn aborted(&self) -> Aborted {
        Aborted(Arc::clone(&self.state))
    }
}

/// Ready once its [`AbortFlag`] has fired.
pub struct Aborted(Arc<Mutex<State>>);

impl Future for Aborted {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = locked(&self.0);
        if state.fired {
            return Poll::Ready(());
        }
        if !state.wakers.iter().any(|waker| waker.will_wake(cx.waker())) {
            state.wakers.push(cx.waker().clone());
        }
        Poll::Pending
    }
}

/// `stream`, whose next item is `canceled` once `abort` has fired, with the
/// socket facts of the send `latest` records. The handle that carries it
/// finishes on that error, as it does for `cancel()`.
pub(crate) fn abortable<T: api_bones_rt::MaybeSend + 'static>(
    stream: BoxStream<'static, Result<T, Error>>,
    abort: AbortFlag,
    latest: Arc<LatestAttempt>,
) -> BoxStream<'static, Result<T, Error>> {
    let state = (Some(stream), abort, latest);
    Box::pin(unfold(state, |(mut stream, abort, latest)| async move {
        let step = match stream.as_mut() {
            Some(live) => match select(abort.aborted(), live.next()).await {
                Either::Left(_) => None,
                Either::Right((item, _)) => Some(item),
            },
            None => None,
        };
        match step {
            None => {
                // Dropping the source is what records its abandoned send.
                drop(stream.take());
                Some((Err(latest.canceled()), (stream, abort, latest)))
            }
            Some(item) => item.map(|item| (item, (stream, abort, latest))),
        }
    }))
}

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
mod signal {
    use super::AbortFlag;
    use std::sync::Arc;
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::closure::Closure;

    /// The `abort` listener on a signal, removed when the flag is dropped.
    pub(super) struct Listener {
        signal: web_sys::AbortSignal,
        closure: Closure<dyn FnMut()>,
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // A signal that refuses the removal has nothing left to leak.
            let _ = self.signal.remove_event_listener_with_callback(
                "abort",
                self.closure.as_ref().unchecked_ref(),
            );
        }
    }

    impl AbortFlag {
        /// A flag that fires when `signal` aborts, or already has when
        /// `signal` is aborted already. With no signal it never fires on its
        /// own.
        #[must_use]
        pub fn from_signal(signal: Option<&web_sys::AbortSignal>) -> Self {
            let mut flag = Self::new();
            let Some(signal) = signal else {
                return flag;
            };
            if signal.aborted() {
                flag.abort();
                return flag;
            }
            let target = flag.clone();
            let closure = Closure::<dyn FnMut()>::new(move || target.abort());
            if signal
                .add_event_listener_with_callback("abort", closure.as_ref().unchecked_ref())
                .is_ok()
            {
                flag.listener = Some(Arc::new(Listener {
                    signal: signal.clone(),
                    closure,
                }));
            }
            flag
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::call::CallEnv;
    use futures_util::FutureExt as _;
    use futures_util::future::join;
    use futures_util::stream;

    #[test]
    fn a_flag_that_has_not_fired_is_pending_and_one_that_has_is_ready() {
        let flag = AbortFlag::new();
        assert!(!flag.is_aborted());
        assert!(flag.aborted().now_or_never().is_none());
        flag.abort();
        flag.abort();
        assert!(flag.is_aborted());
        assert!(flag.aborted().now_or_never().is_some());
        assert!(flag.clone().aborted().now_or_never().is_some());
    }

    #[tokio::test]
    async fn firing_wakes_every_waiter() {
        let flag = AbortFlag::new();
        let waiters = [flag.aborted(), flag.aborted()];
        let all = tokio::spawn(async move {
            for waiter in waiters {
                waiter.await;
            }
        });
        tokio::task::yield_now().await;
        flag.abort();
        all.await.expect("both waiters woke");
    }

    #[tokio::test]
    async fn a_stream_delivers_until_the_abort_and_then_says_canceled() {
        let flag = AbortFlag::new();
        let items: BoxStream<'static, Result<u32, Error>> =
            Box::pin(stream::iter([Ok(1), Ok(2)]).chain(stream::pending()));
        let mut gated = abortable(items, flag.clone(), Arc::default());
        assert_eq!(gated.next().await.expect("an item").expect("ok"), 1);
        assert_eq!(gated.next().await.expect("an item").expect("ok"), 2);
        flag.abort();
        let refusal = gated
            .next()
            .await
            .expect("the abort")
            .expect_err("canceled");
        assert_eq!(refusal.code, crate::error::CANCELED);
    }

    /// What `work` gives under an export whose signal fires once it waits.
    async fn aborted_while_waiting(
        flag: AbortFlag,
        work: impl Future<Output = Result<(), Error>>,
    ) -> Error {
        let fire = async {
            tokio::task::yield_now().await;
            flag.abort();
        };
        let (outcome, ()) = join(offering(flag.clone(), work), fire).await;
        outcome.expect_err("a failure")
    }

    fn call() -> crate::call::Call {
        CallEnv::anonymous().call("a.v1.Widgets", "GetWidget")
    }

    #[test]
    fn outside_an_export_no_call_takes_an_abort() {
        assert!(offered().is_none());
        assert!(call().abort.is_none());
    }

    #[tokio::test]
    async fn work_that_makes_no_call_is_dropped_by_an_abort() {
        let alive = Arc::new(());
        let kept = Arc::clone(&alive);
        let work = async move {
            std::future::pending::<()>().await;
            drop(kept);
            Ok::<(), Error>(())
        };
        let refusal = aborted_while_waiting(AbortFlag::new(), work).await;
        assert_eq!(refusal.code, crate::error::CANCELED);
        assert_eq!(Arc::strong_count(&alive), 1);
        assert!(offered().is_none());
    }

    #[tokio::test]
    async fn work_under_a_flag_that_already_fired_never_runs() {
        let flag = AbortFlag::new();
        flag.abort();
        let work = async { Err::<(), _>(Error::internal("ran")) };
        let refusal = offering(flag, work).await.expect_err("aborted");
        assert_eq!(refusal.code, crate::error::CANCELED);
    }

    #[tokio::test]
    async fn the_call_work_makes_takes_the_abort_and_answers_it_itself() {
        let work = async {
            let call = call();
            let taken = call.abort.clone().expect("the call took the offered flag");
            taken.aborted().await;
            tokio::task::yield_now().await;
            Err(Error::internal("the call answered"))
        };
        let answer = aborted_while_waiting(AbortFlag::new(), work).await;
        assert_eq!(answer.message, "the call answered");
    }

    #[tokio::test]
    async fn a_call_given_its_own_abort_leaves_the_offered_one_to_drop_the_work() {
        let own = AbortFlag::new();
        let work = async {
            let _call = call().with_abort(own.clone());
            std::future::pending::<Result<(), Error>>().await
        };
        let refusal = aborted_while_waiting(AbortFlag::new(), work).await;
        assert_eq!(refusal.code, crate::error::CANCELED);
        assert!(!own.is_aborted());
    }

    #[tokio::test]
    async fn work_waiting_after_its_call_ended_is_dropped_by_an_abort() {
        let work = async {
            drop(call());
            std::future::pending::<Result<(), Error>>().await
        };
        let refusal = aborted_while_waiting(AbortFlag::new(), work).await;
        assert_eq!(refusal.code, crate::error::CANCELED);
    }

    #[tokio::test]
    async fn a_stream_that_runs_out_ends() {
        let items: BoxStream<'static, Result<u32, Error>> = Box::pin(stream::iter([Ok(1)]));
        let mut gated = abortable(items, AbortFlag::new(), Arc::default());
        assert_eq!(gated.next().await.expect("an item").expect("ok"), 1);
        assert!(gated.next().await.is_none());
    }
}

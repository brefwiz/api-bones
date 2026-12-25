// SPDX-License-Identifier: MIT
//! What the calls of one client share about retrying: the pause an origin
//! asked for, the retry budget, and who is told of each retry.

use core::fmt;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use api_bones_rt::Instant;
use connectrpc::{ConnectError, ErrorCode};

const BUDGET_TOKENS: f64 = 10.0;
const TOKENS_PER_SUCCESS: f64 = 0.1;
const PAUSE_JITTER_FRACTION: f64 = 0.25;

/// What a failure proves about how far its request got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// No server processed the request, so any method may be sent again.
    Undelivered,
    /// The connection was reset before any response byte: a read with no side
    /// effects is sent again once, anything else is not.
    ResetBeforeResponse,
    /// The connection failed after the response began: never sent again.
    ResponseBegun,
    /// Nothing is proven; the method's declaration decides.
    Unproven,
}

/// One retried attempt, reported before the wait that precedes the replay.
#[derive(Debug, Clone)]
pub struct RetryEvent {
    /// `/package.Service/Method`, empty when the caller named none.
    pub method: String,
    /// The failed attempt that is being retried, counted from 1.
    pub attempt: u8,
    /// How long the call waits before it is sent again.
    pub delay: Duration,
    /// The failure of the attempt as received.
    pub error: ConnectError,
}

impl RetryEvent {
    /// The failure's code.
    #[must_use]
    pub fn code(&self) -> ErrorCode {
        self.error.code
    }
}

type Observe = dyn Fn(&RetryEvent) + Send + Sync;

#[derive(Debug, Clone, Copy)]
struct Pause {
    until: Instant,
    pushback: Duration,
}

struct Shared {
    tokens: Mutex<f64>,
    pauses: Mutex<HashMap<String, Pause>>,
}

/// The retry state the calls of one client share; a clone shares it.
#[derive(Clone)]
pub struct RetryState {
    shared: Arc<Shared>,
    observer: Option<Arc<Observe>>,
}

impl Default for RetryState {
    fn default() -> Self {
        Self {
            shared: Arc::new(Shared {
                tokens: Mutex::new(BUDGET_TOKENS),
                pauses: Mutex::default(),
            }),
            observer: None,
        }
    }
}

impl fmt::Debug for RetryState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RetryState")
            .field("tokens", &self.tokens())
            .field("observed", &self.observer.is_some())
            .finish_non_exhaustive()
    }
}

impl RetryState {
    /// The same state, telling `observer` of each retried attempt. An observer
    /// that panics is ignored: it never turns a retried call into a failed one.
    #[must_use]
    pub fn observed_by(mut self, observer: impl Fn(&RetryEvent) + Send + Sync + 'static) -> Self {
        self.observer = Some(Arc::new(observer));
        self
    }

    /// A state with a full budget and no origin pause of its own, telling the
    /// same observer.
    #[must_use]
    pub fn renewed(&self) -> Self {
        Self {
            observer: self.observer.clone(),
            ..Self::default()
        }
    }

    /// The tokens left in the retry budget.
    #[must_use]
    pub fn tokens(&self) -> f64 {
        *self
            .shared
            .tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn adjust(&self, by: f64) -> f64 {
        let mut tokens = self
            .shared
            .tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *tokens = (*tokens + by).clamp(0.0, BUDGET_TOKENS);
        *tokens
    }

    pub(super) fn succeeded(&self) {
        self.adjust(TOKENS_PER_SUCCESS);
    }

    /// Draws a token for a retry and says whether the budget still permits it:
    /// retries stop once half of it is gone.
    pub(super) fn draw(&self) -> bool {
        self.adjust(-1.0) > BUDGET_TOKENS / 2.0
    }

    /// Records that `origin` refused a call and asked for `pushback`.
    pub(super) fn pause(&self, origin: &str, pushback: Duration) {
        let Some(until) = Instant::now().checked_add(pushback) else {
            return;
        };
        self.shared
            .pauses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(origin.to_owned())
            .and_modify(|pause| {
                if until > pause.until {
                    *pause = Pause { until, pushback };
                }
            })
            .or_insert(Pause { until, pushback });
    }

    /// What is left of the pause on `origin`, and the pushback that set it.
    pub(super) fn paused(&self, origin: &str) -> Option<(Duration, Duration)> {
        let pause = self
            .shared
            .pauses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(origin)
            .copied()?;
        let left = pause.until.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some((left, pause.pushback))
    }

    pub(super) fn report(&self, event: &RetryEvent) {
        if let Some(observer) = &self.observer {
            // An observer is instrumentation: its panic stays its own.
            drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || observer(event),
            )));
        }
    }
}

/// The extra wait that keeps the calls a pause held from landing together.
pub(super) fn spread(pushback: Duration, sample: f64) -> Duration {
    pushback.mul_f64(PAUSE_JITTER_FRACTION * sample.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_stops_retries_at_half() {
        let state = RetryState::default();
        for _ in 0..4 {
            assert!(state.draw());
        }
        assert!(!state.draw());
    }

    #[test]
    fn a_success_returns_a_tenth_of_a_token() {
        let state = RetryState::default();
        state.succeeded();
        assert!((state.tokens() - 10.0).abs() < 1e-9);
        state.draw();
        state.succeeded();
        assert!((state.tokens() - 9.1).abs() < 1e-9);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_covers_its_own_origin_only() {
        let state = RetryState::default();
        state.pause("http://a", Duration::from_secs(2));
        state.pause("http://a", Duration::from_secs(1));
        assert_eq!(state.paused("http://b"), None);
        let (left, pushback) = state.paused("http://a").expect("paused");
        assert!(left > Duration::from_secs(1));
        assert_eq!(pushback, Duration::from_secs(2));
        api_bones_rt::sleep(Duration::from_secs(2)).await;
        assert_eq!(state.paused("http://a"), None);
    }
}

#[cfg(test)]
mod loop_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::super::{Idempotency, RetryPlan, fetch_with_retry_in};
    use super::*;

    async fn sends(state: &RetryState, origin: &str, fail: Option<ConnectError>) -> usize {
        let calls = AtomicUsize::new(0);
        let plan = RetryPlan::new(state, 3, None).to(origin, "/s/M", Idempotency::Idempotent);
        let _ = fetch_with_retry_in(
            || {
                let first = calls.fetch_add(1, Ordering::SeqCst) == 0;
                let fail = fail.clone().filter(|_| first || fail_always(&fail));
                async move { fail.map_or(Ok(()), Err) }
            },
            plan,
        )
        .await;
        calls.load(Ordering::SeqCst)
    }

    fn fail_always(fail: &Option<ConnectError>) -> bool {
        fail.as_ref()
            .is_some_and(|error| error.code == ErrorCode::Unavailable)
    }

    #[tokio::test(start_paused = true)]
    async fn a_spent_budget_stops_the_retries_of_later_calls() {
        let state = RetryState::default();
        let down = Some(ConnectError::new(ErrorCode::Unavailable, "down"));
        assert_eq!(sends(&state, "http://a", down.clone()).await, 4);
        assert_eq!(sends(&state, "http://a", down.clone()).await, 2);
        assert_eq!(sends(&state, "http://a", down).await, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_throttle_holds_later_calls_to_its_origin_only() {
        let state = RetryState::default();
        state.pause("http://a", Duration::from_secs(2));
        let started = Instant::now();
        assert_eq!(sends(&state, "http://b", None).await, 1);
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert_eq!(sends(&state, "http://a", None).await, 1);
        assert!(started.elapsed() >= Duration::from_secs(2));
    }
}

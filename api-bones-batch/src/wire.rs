// SPDX-License-Identifier: MIT
//! One client's wire: admission, the chunk send and the explicit batch call.

use std::sync::Arc;

use api_bones_rt::{BoxFuture, Instant, MaybeSend};
use connectrpc::ConnectError;
use connectrpc::client::CallOptions;

use crate::admit::Admission;
use crate::chunk::{self, delimited_bytes};
use crate::item_error;
use crate::key::{CallHeaders, CredentialGuard, CredentialSource, QueueKey};
use crate::lane::{CredentialLane, Lane, Rpc, SendFn};
use crate::span::{BatchRecord, Completion, Observer, Outcome};

/// A boxed future: sendable natively, not `Send` on `wasm32`.
pub type Boxed<T> = BoxFuture<'static, T>;

/// What a batch RPC answered: each requested element with its own outcome, in
/// the order the server returned them. `K` is the element: an id, or the
/// single's request message of a message-item batch, echoed positionally.
pub type WireResults<K, R> = Vec<(K, Result<R, ConnectError>)>;

/// Sends one batch RPC: the template, the elements to put in it, what the lane
/// sends the attempt with.
#[cfg(not(target_arch = "wasm32"))]
pub type BatchFn<Tmpl, K, R, A = CallOptions> =
    Arc<dyn Fn(Tmpl, Vec<K>, A) -> Boxed<Result<WireResults<K, R>, ConnectError>> + Send + Sync>;
/// Sends one batch RPC: the template, the elements to put in it, what the lane
/// sends the attempt with.
#[cfg(target_arch = "wasm32")]
pub type BatchFn<Tmpl, K, R, A = CallOptions> =
    Arc<dyn Fn(Tmpl, Vec<K>, A) -> Boxed<Result<WireResults<K, R>, ConnectError>>>;

/// Everything one client instance shares across its methods.
pub struct Wire<L = CredentialLane> {
    pub(crate) admission: Admission,
    pub(crate) observer: Option<Observer>,
    pub(crate) lane: L,
}

/// One batch request about to be sent.
pub(crate) struct ChunkCall<'a, L: Lane> {
    pub caller: &'a L::Caller,
    pub queue: &'a QueueKey,
    pub rpc: &'static str,
    pub single: &'static str,
    pub requested: usize,
    pub calls: usize,
    pub chunk_index: usize,
    pub chunks: usize,
    pub bytes: usize,
    pub opened: Instant,
}

/// How an explicit batch is sent.
#[doc(hidden)]
pub struct Explicit<'a, Tmpl, K, R, A = CallOptions> {
    /// Full name of the batch RPC.
    pub rpc: &'static str,
    /// Full name of the single RPC.
    pub single: &'static str,
    /// Sends one batch request.
    pub batch: &'a BatchFn<Tmpl, K, R, A>,
    /// Encoded size of the template, with no elements.
    pub template_bytes: usize,
}

impl<L> std::fmt::Debug for Wire<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wire").finish_non_exhaustive()
    }
}

impl Wire<CredentialLane> {
    pub(crate) fn new(credentials: Arc<dyn CredentialSource>, observer: Option<Observer>) -> Self {
        Self {
            observer,
            ..Self::over(CredentialLane::new(credentials))
        }
    }
}

impl<L> Wire<L> {
    /// A wire that sends through `lane` and tells no observer.
    #[doc(hidden)]
    #[must_use]
    pub fn over(lane: L) -> Self {
        Self {
            admission: Admission::default(),
            observer: None,
            lane,
        }
    }
}

impl<L: Lane> Wire<L> {
    /// Send one batch request under a wire slot, through the lane.
    ///
    /// The result holds one outcome per id, in `ids` order; an `Err` fails
    /// every position of the chunk.
    pub(crate) async fn send_chunk<Tmpl, K, R>(
        &self,
        call: &ChunkCall<'_, L>,
        batch: &BatchFn<Tmpl, K, R, L::Attempt>,
        template: Tmpl,
        ids: Vec<K>,
    ) -> Result<Vec<Result<R, ConnectError>>, ConnectError>
    where
        Tmpl: Clone + MaybeSend,
        K: Clone + PartialEq + MaybeSend,
        R: MaybeSend,
    {
        let _slot = self.admission.acquire(call.queue).await?;
        self.lane.ready(call.caller).await?;
        let begun = record(call, ids.len(), 0, Outcome::Ok);
        let mut completion = Completion::begin(begun, self.observer.clone());
        let chunk = ids.clone();
        let send: SendFn<'_, WireResults<K, R>, L::Attempt> =
            Box::new(move |attempt| batch(template.clone(), chunk.clone(), attempt));
        let answer = completion
            .instrument(self.lane.run(call.caller, Rpc::Batch, send))
            .await;
        let results = match answer {
            Ok(results) => results,
            Err(error) => {
                let outcome = if item_error::is_response_mismatch(&error) {
                    Outcome::Mismatch
                } else {
                    Outcome::Error
                };
                completion.finish(0, outcome);
                return Err(error);
            }
        };
        let answers_ids = results.len() == ids.len()
            && results
                .iter()
                .zip(&ids)
                .all(|((answered, _), asked)| answered == asked);
        if !answers_ids {
            completion.finish(0, Outcome::Mismatch);
            return Err(item_error::response_mismatch());
        }
        let outcomes: Vec<Result<R, ConnectError>> =
            results.into_iter().map(|(_, outcome)| outcome).collect();
        let item_errors = outcomes.iter().filter(|o| o.is_err()).count();
        completion.finish(item_errors, Outcome::Ok);
        Ok(outcomes)
    }

    /// An explicit batch of ids sent as `caller`: one outcome per input id, in
    /// input order. Ids are deduplicated; `tag_len` is the size of the tag of
    /// the field they repeat in.
    #[doc(hidden)]
    pub async fn run_ids_as<Tmpl, R>(
        &self,
        explicit: &Explicit<'_, Tmpl, String, R, L::Attempt>,
        template: Tmpl,
        ids: &[String],
        tag_len: usize,
        caller: &L::Caller,
    ) -> Vec<Result<R, ConnectError>>
    where
        Tmpl: Clone + MaybeSend,
        R: Clone + MaybeSend,
    {
        let (distinct, positions) = chunk::dedup(ids);
        let sizes: Vec<usize> = distinct
            .iter()
            .map(|id| delimited_bytes(tag_len, id.len()))
            .collect();
        self.run_elements(explicit, template, distinct, &sizes, &positions, caller)
            .await
    }

    /// An explicit batch of message items sent as `caller`: one outcome per
    /// input item, in input order. Items are never deduplicated: every position
    /// is sent and answered on its own. `sizes[i]` is the encoded size of item
    /// `i` as one element of the request.
    #[doc(hidden)]
    pub async fn run_items_as<Tmpl, K, R>(
        &self,
        explicit: &Explicit<'_, Tmpl, K, R, L::Attempt>,
        template: Tmpl,
        items: Vec<K>,
        sizes: &[usize],
        caller: &L::Caller,
    ) -> Vec<Result<R, ConnectError>>
    where
        Tmpl: Clone + MaybeSend,
        K: Clone + PartialEq + MaybeSend,
        R: Clone + MaybeSend,
    {
        let positions: Vec<usize> = (0..items.len()).collect();
        self.run_elements(explicit, template, items, sizes, &positions, caller)
            .await
    }

    /// Chunk `elements`, send the chunks in order and fan each element's
    /// outcome back out to the input `positions` that share it. The identity
    /// is checked before every chunk: once it changed, every unsent chunk fails
    /// without being sent, and answers already delivered stay.
    async fn run_elements<Tmpl, K, R>(
        &self,
        explicit: &Explicit<'_, Tmpl, K, R, L::Attempt>,
        template: Tmpl,
        elements: Vec<K>,
        sizes: &[usize],
        positions: &[usize],
        caller: &L::Caller,
    ) -> Vec<Result<R, ConnectError>>
    where
        Tmpl: Clone + MaybeSend,
        K: Clone + PartialEq + MaybeSend,
        R: Clone + MaybeSend,
    {
        let requested = positions.len();
        let queue = self.lane.joined(caller).queue;
        let plan = chunk::plan(explicit.template_bytes, sizes.iter().copied());
        let mut slots: Vec<Option<Result<R, ConnectError>>> =
            elements.iter().map(|_| None).collect();
        for &index in &plan.too_large {
            slots[index] = Some(Err(item_error::item_too_large(sizes[index])));
        }
        let opened = Instant::now();
        let chunks = plan.chunks.len();
        let mut stopped: Option<ConnectError> = None;
        for (chunk_index, members) in plan.chunks.iter().enumerate() {
            let outcome = if let Some(error) = &stopped {
                Err(error.clone())
            } else {
                let sent: Vec<K> = members.iter().map(|&i| elements[i].clone()).collect();
                let bytes =
                    explicit.template_bytes + members.iter().map(|&i| sizes[i]).sum::<usize>();
                let call = ChunkCall {
                    caller,
                    queue: &queue,
                    rpc: explicit.rpc,
                    single: explicit.single,
                    requested,
                    calls: 1,
                    chunk_index,
                    chunks,
                    bytes,
                    opened,
                };
                self.send_chunk(&call, explicit.batch, template.clone(), sent)
                    .await
            };
            match outcome {
                Ok(results) => {
                    for (&index, result) in members.iter().zip(results) {
                        slots[index] = Some(result);
                    }
                }
                Err(error) => {
                    if item_error::is_identity_changed(&error) {
                        stopped = Some(error.clone());
                    }
                    for &index in members {
                        slots[index] = Some(Err(error.clone()));
                    }
                }
            }
        }
        positions
            .iter()
            .map(|&p| {
                slots[p].clone().unwrap_or_else(|| {
                    Err(ConnectError::internal("a batch position was not answered"))
                })
            })
            .collect()
    }
}

impl Wire {
    /// An explicit batch of ids under the client's credential: one outcome per
    /// input id, in input order, with the identity the batch was sent as.
    pub(crate) async fn run_explicit<Tmpl, R>(
        &self,
        explicit: &Explicit<'_, Tmpl, String, R>,
        template: Tmpl,
        ids: &[String],
        headers: &CallHeaders,
    ) -> (Vec<Result<R, ConnectError>>, Option<CredentialGuard>)
    where
        Tmpl: Clone + MaybeSend,
        R: Clone + MaybeSend,
    {
        if ids.is_empty() {
            return (Vec::new(), None);
        }
        let caller = match self.lane.open(headers).await {
            Ok(caller) => caller,
            Err(error) => return (failed(ids.len(), &error), None),
        };
        let outcomes = self.run_ids_as(explicit, template, ids, 1, &caller).await;
        (outcomes, Some(caller.guard))
    }

    /// As [`Wire::run_explicit`], for message items.
    pub(crate) async fn run_items<Tmpl, K, R>(
        &self,
        explicit: &Explicit<'_, Tmpl, K, R>,
        template: Tmpl,
        items: Vec<K>,
        sizes: &[usize],
        headers: &CallHeaders,
    ) -> (Vec<Result<R, ConnectError>>, Option<CredentialGuard>)
    where
        Tmpl: Clone + MaybeSend,
        K: Clone + PartialEq + MaybeSend,
        R: Clone + MaybeSend,
    {
        if items.is_empty() {
            return (Vec::new(), None);
        }
        let caller = match self.lane.open(headers).await {
            Ok(caller) => caller,
            Err(error) => return (failed(items.len(), &error), None),
        };
        let outcomes = self
            .run_items_as(explicit, template, items, sizes, &caller)
            .await;
        (outcomes, Some(caller.guard))
    }
}

/// `error` at every one of `requested` positions.
fn failed<R>(requested: usize, error: &ConnectError) -> Vec<Result<R, ConnectError>> {
    (0..requested).map(|_| Err(error.clone())).collect()
}

fn record<L: Lane>(
    call: &ChunkCall<'_, L>,
    items: usize,
    item_errors: usize,
    outcome: Outcome,
) -> BatchRecord {
    BatchRecord {
        rpc_method: call.rpc,
        single_method: call.single,
        requested: call.requested,
        items,
        calls: call.calls,
        chunk_index: call.chunk_index,
        chunks: call.chunks,
        bytes: call.bytes,
        wait_ms: u64::try_from(call.opened.elapsed().as_millis()).unwrap_or(u64::MAX),
        item_errors,
        outcome,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use connectrpc::ErrorCode;

    use super::*;
    use crate::key::{Anonymous, Credential, CredentialAsk};

    #[tokio::test(start_paused = true)]
    async fn batch_chunk_uses_existing_retry_policy_and_one_span() {
        for (code, expected_attempts) in [(ErrorCode::Unavailable, 2), (ErrorCode::Internal, 1)] {
            let (attempts, batch) = fails_once(ConnectError::new(code, "chunk failed"));
            let records = Arc::new(Mutex::new(Vec::new()));
            let sink = records.clone();
            let wire = Wire::new(
                Arc::new(Anonymous),
                Some(Arc::new(move |record| {
                    sink.lock().expect("records").push(record.clone());
                })),
            );
            let explicit = Explicit {
                rpc: "/contract.Widgets/BatchGetWidgets",
                single: "/contract.Widgets/GetWidget",
                batch: &batch,
                template_bytes: 0,
            };
            let started = Instant::now();
            let (results, _) = wire
                .run_explicit(
                    &explicit,
                    (),
                    &["w1".into(), "w2".into()],
                    &CallHeaders::new(),
                )
                .await;
            assert_eq!(attempts.load(Ordering::SeqCst), expected_attempts);
            let records = records.lock().expect("records");
            assert_eq!(records.len(), 1);
            if code == ErrorCode::Unavailable {
                assert_eq!(
                    results
                        .into_iter()
                        .collect::<Result<Vec<_>, _>>()
                        .expect("retried"),
                    [7, 7]
                );
                // One backoff of 50 ms plus jitter of up to the same again.
                let elapsed = started.elapsed();
                assert!(
                    (Duration::from_millis(50)..Duration::from_millis(150)).contains(&elapsed),
                    "{elapsed:?} is outside the jittered backoff bounds"
                );
                assert_eq!(records[0].outcome, Outcome::Ok);
            } else {
                assert!(
                    results
                        .iter()
                        .all(|result| result.as_ref().expect_err("failed chunk").code == code)
                );
                assert_eq!(started.elapsed(), Duration::ZERO);
                assert_eq!(records[0].outcome, Outcome::Error);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn identity_is_checked_before_a_chunk_retry() {
        let current = Arc::new(Mutex::new(Credential::default()));
        let source = current.clone();
        let wire = Wire::new(
            Arc::new(move |_: CredentialAsk| {
                let held = source.lock().expect("credential").clone();
                async move { Ok(held) }
            }),
            None,
        );
        let attempts = Arc::new(AtomicUsize::new(0));
        let observed = attempts.clone();
        let batch: BatchFn<(), String, u32> = Arc::new(move |(), _, _| {
            observed.fetch_add(1, Ordering::SeqCst);
            current.lock().expect("credential").identity.subject = "different".into();
            Box::pin(async { Err(ConnectError::unavailable("retry after identity change")) })
        });
        let explicit = Explicit {
            rpc: "/contract.Widgets/BatchGetWidgets",
            single: "/contract.Widgets/GetWidget",
            batch: &batch,
            template_bytes: 0,
        };
        let (results, _) = wire
            .run_explicit(&explicit, (), &["w1".into()], &CallHeaders::new())
            .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(item_error::is_identity_changed(
            results[0].as_ref().expect_err("identity changed")
        ));
    }

    /// A refusal from a platform limiter that names when it will be ready.
    fn throttled(retry_after: &'static str) -> ConnectError {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::RETRY_AFTER,
            http::HeaderValue::from_static(retry_after),
        );
        ConnectError::new(ErrorCode::ResourceExhausted, "limit reached").with_headers(headers)
    }

    /// A batch that fails its first call with `failure`, then answers every id
    /// with 7; the counter reports how many calls it received.
    fn fails_once(failure: ConnectError) -> (Arc<AtomicUsize>, BatchFn<(), String, u32>) {
        let attempts = Arc::new(AtomicUsize::new(0));
        let observed = attempts.clone();
        let batch: BatchFn<(), String, u32> = Arc::new(move |(), ids, _| {
            let attempt = observed.fetch_add(1, Ordering::SeqCst);
            let failure = failure.clone();
            Box::pin(async move {
                if attempt == 0 {
                    Err(failure)
                } else {
                    Ok(ids.into_iter().map(|id| (id, Ok(7))).collect())
                }
            })
        });
        (attempts, batch)
    }

    /// Sends one id through `batch` under `headers`; returns its outcome and
    /// how far the paused clock moved.
    async fn send_one(
        batch: &BatchFn<(), String, u32>,
        headers: &CallHeaders,
    ) -> (Result<u32, ConnectError>, Duration) {
        let wire = Wire::new(Arc::new(Anonymous), None);
        let explicit = Explicit {
            rpc: "/contract.Widgets/BatchGetWidgets",
            single: "/contract.Widgets/GetWidget",
            batch,
            template_bytes: 0,
        };
        let started = Instant::now();
        let (mut results, _) = wire
            .run_explicit(&explicit, (), &["w1".into()], headers)
            .await;
        (results.remove(0), started.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn a_throttle_is_retried_after_its_retry_after_for_a_batch() {
        let (attempts, batch) = fails_once(throttled("2"));
        let (outcome, elapsed) = send_one(&batch, &CallHeaders::new()).await;
        assert_eq!(outcome.expect("replayed"), 7);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert!(
            (Duration::from_millis(2050)..=Duration::from_millis(2100)).contains(&elapsed),
            "{elapsed:?} is outside the retry-after plus jitter bounds"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_call_timeout_ends_a_batch_whose_retry_wait_would_pass_it() {
        for (failure, timeout) in [
            (throttled("3"), Duration::from_secs(2)),
            (
                ConnectError::unavailable("draining"),
                Duration::from_millis(10),
            ),
        ] {
            let attempts = Arc::new(AtomicUsize::new(0));
            let observed = attempts.clone();
            let batch: BatchFn<(), String, u32> = Arc::new(move |(), _, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                let failure = failure.clone();
                Box::pin(async move { Err(failure) })
            });
            let (outcome, elapsed) = send_one(&batch, &CallHeaders::new().timeout(timeout)).await;
            assert_eq!(
                outcome.expect_err("deadline").code,
                ErrorCode::DeadlineExceeded
            );
            assert_eq!(attempts.load(Ordering::SeqCst), 1);
            assert_eq!(elapsed, Duration::ZERO);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_timeout_that_covers_the_wait_leaves_the_retry() {
        let (attempts, batch) = fails_once(throttled("1"));
        let headers = CallHeaders::new().timeout(Duration::from_secs(30));
        let (outcome, _) = send_one(&batch, &headers).await;
        assert_eq!(outcome.expect("replayed"), 7);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_lane_that_reports_a_mismatch_is_recorded_as_a_mismatch() {
        let (attempts, batch) = fails_once(item_error::response_mismatch());
        let outcomes = Arc::new(Mutex::new(Vec::new()));
        let sink = outcomes.clone();
        let wire = Wire::new(
            Arc::new(Anonymous),
            Some(Arc::new(move |record| {
                sink.lock().expect("outcomes").push(record.outcome);
            })),
        );
        let error = run_one(&wire, &batch).await.expect_err("mismatch");
        assert!(item_error::is_response_mismatch(&error));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(*outcomes.lock().expect("outcomes"), [Outcome::Mismatch]);
    }

    fn bearer(subject: &str, token: usize) -> Credential {
        Credential {
            identity: crate::key::Identity {
                subject: subject.to_owned(),
                org: "org".to_owned(),
            },
            headers: vec![(
                "authorization".to_owned(),
                format!("Bearer {token}").into_bytes(),
            )],
        }
    }

    /// A source holding `bearer("a", 1)` that answers a refresh with `renewed`;
    /// the counter reports how many refreshes were asked.
    fn renewing_source(
        renewed: Result<Credential, ConnectError>,
    ) -> (Arc<AtomicUsize>, Arc<Mutex<Credential>>, Wire) {
        let refreshes = Arc::new(AtomicUsize::new(0));
        let asked = refreshes.clone();
        let held = Arc::new(Mutex::new(bearer("a", 1)));
        let source = held.clone();
        let wire = Wire::new(
            Arc::new(move |ask: CredentialAsk| {
                let answer = if ask.refresh {
                    asked.fetch_add(1, Ordering::SeqCst);
                    renewed.clone().inspect(|next| {
                        *source.lock().expect("credential") = next.clone();
                    })
                } else {
                    Ok(source.lock().expect("credential").clone())
                };
                async move { answer }
            }),
            None,
        );
        (refreshes, held, wire)
    }

    /// A batch that refuses its first `refused` calls as unauthenticated, then
    /// answers every id with 7.
    fn refuses(refused: usize) -> (Arc<AtomicUsize>, BatchFn<(), String, u32>) {
        let attempts = Arc::new(AtomicUsize::new(0));
        let observed = attempts.clone();
        let batch: BatchFn<(), String, u32> = Arc::new(move |(), ids, _| {
            let attempt = observed.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if attempt < refused {
                    Err(ConnectError::unauthenticated("credential refused"))
                } else {
                    Ok(ids.into_iter().map(|id| (id, Ok(7))).collect())
                }
            })
        });
        (attempts, batch)
    }

    async fn run_one(wire: &Wire, batch: &BatchFn<(), String, u32>) -> Result<u32, ConnectError> {
        let explicit = Explicit {
            rpc: "/contract.Widgets/BatchGetWidgets",
            single: "/contract.Widgets/GetWidget",
            batch,
            template_bytes: 0,
        };
        let (mut results, _) = wire
            .run_explicit(&explicit, (), &["w1".into()], &CallHeaders::new())
            .await;
        results.remove(0)
    }

    #[tokio::test]
    async fn a_refused_credential_is_renewed_once_and_the_chunk_sent_again() {
        let (refreshes, held, wire) = renewing_source(Ok(bearer("a", 2)));
        let (attempts, batch) = refuses(1);
        assert_eq!(run_one(&wire, &batch).await.expect("renewed"), 7);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(*held.lock().expect("credential"), bearer("a", 2));
    }

    #[tokio::test]
    async fn a_refusal_that_outlives_the_renewal_reaches_the_caller_after_two_sends() {
        let (refreshes, _, wire) = renewing_source(Ok(bearer("a", 2)));
        let (attempts, batch) = refuses(usize::MAX);
        let refusal = run_one(&wire, &batch).await.expect_err("still refused");
        assert_eq!(refusal.code, ErrorCode::Unauthenticated);
        assert!(!item_error::is_identity_changed(&refusal));
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_renewal_for_another_caller_is_refused_and_nothing_more_is_sent() {
        let (_, _, wire) = renewing_source(Ok(bearer("b", 2)));
        let (attempts, batch) = refuses(1);
        let refusal = run_one(&wire, &batch).await.expect_err("another caller");
        assert!(item_error::is_identity_changed(&refusal));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_source_that_cannot_renew_fails_the_call_closed_without_a_second_send() {
        let (refreshes, _, wire) =
            renewing_source(Err(ConnectError::internal("secret detail of the source")));
        let (attempts, batch) = refuses(1);
        let refusal = run_one(&wire, &batch).await.expect_err("closed");
        assert_eq!(refusal.code, ErrorCode::Unavailable);
        assert!(!item_error::is_identity_changed(&refusal));
        assert!(!format!("{refusal:?}").contains("secret detail"));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_source_that_cannot_answer_ends_the_call_as_unavailable_and_sends_nothing() {
        let wire = Wire::new(
            Arc::new(|_: CredentialAsk| async {
                Err::<Credential, ConnectError>(ConnectError::unauthenticated(
                    "secret detail of the source",
                ))
            }),
            None,
        );
        let (attempts, batch) = refuses(0);
        let refusal = run_one(&wire, &batch).await.expect_err("closed");
        assert_eq!(refusal.code, ErrorCode::Unavailable);
        assert!(!item_error::is_identity_changed(&refusal));
        assert!(!format!("{refusal:?}").contains("secret detail"));
        assert_eq!(attempts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_source_that_fails_while_the_server_answers_discards_the_answer_as_unavailable() {
        let failing = Arc::new(AtomicBool::new(false));
        let flag = failing.clone();
        let wire = Wire::new(
            Arc::new(move |_: CredentialAsk| {
                let answer = if flag.load(Ordering::SeqCst) {
                    Err(ConnectError::internal("secret detail of the source"))
                } else {
                    Ok(bearer("a", 1))
                };
                async move { answer }
            }),
            None,
        );
        let batch: BatchFn<(), String, u32> = Arc::new(move |(), ids, _| {
            failing.store(true, Ordering::SeqCst);
            Box::pin(async move { Ok(ids.into_iter().map(|id| (id, Ok(7))).collect()) })
        });
        let refusal = run_one(&wire, &batch).await.expect_err("discarded");
        assert_eq!(refusal.code, ErrorCode::Unavailable);
        assert!(!item_error::is_identity_changed(&refusal));
        assert!(!format!("{refusal:?}").contains("secret detail"));
    }

    #[tokio::test]
    async fn a_source_with_nothing_newer_ends_the_call_with_the_servers_refusal() {
        let (_, _, wire) = renewing_source(Ok(bearer("a", 1)));
        let (attempts, batch) = refuses(1);
        let refusal = run_one(&wire, &batch).await.expect_err("nothing newer");
        assert_eq!(refusal.code, ErrorCode::Unauthenticated);
        assert!(!item_error::is_identity_changed(&refusal));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_answer_that_is_not_a_refusal_never_asks_for_a_renewal() {
        let (refreshes, _, wire) = renewing_source(Ok(bearer("a", 2)));
        let (attempts, batch) = refuses(0);
        assert_eq!(run_one(&wire, &batch).await.expect("served"), 7);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(refreshes.load(Ordering::SeqCst), 0);
    }

    /// A source that claims no refusal as its credential's.
    struct Disclaiming(Arc<AtomicUsize>);

    impl CredentialSource for Disclaiming {
        fn current(&self, ask: CredentialAsk) -> crate::key::CredentialFuture<'_> {
            self.0.fetch_add(usize::from(ask.refresh), Ordering::SeqCst);
            Box::pin(std::future::ready(Ok(bearer("a", 1))))
        }

        fn refuses_credential(&self, _: &ConnectError) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn an_unclaimed_refusal_reaches_the_caller_after_one_send() {
        let refreshes = Arc::new(AtomicUsize::new(0));
        let wire = Wire::new(Arc::new(Disclaiming(refreshes.clone())), None);
        let (attempts, batch) = refuses(1);
        let refusal = run_one(&wire, &batch).await.expect_err("not renewed");
        assert_eq!(refusal.code, ErrorCode::Unauthenticated);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(refreshes.load(Ordering::SeqCst), 0);
    }

    /// A source that starts declaring peers once `pinned` is set; its renewal
    /// answers a newer token and sets it.
    struct Flipping {
        pinned: Arc<AtomicBool>,
    }

    impl CredentialSource for Flipping {
        fn current(&self, ask: CredentialAsk) -> crate::key::CredentialFuture<'_> {
            if ask.refresh {
                self.pinned.store(true, Ordering::SeqCst);
            }
            let token = if self.pinned.load(Ordering::SeqCst) {
                2
            } else {
                1
            };
            Box::pin(std::future::ready(Ok(bearer("a", token))))
        }

        fn peers(&self) -> Option<std::collections::BTreeSet<String>> {
            self.pinned
                .load(Ordering::SeqCst)
                .then(std::collections::BTreeSet::new)
        }
    }

    fn flipping() -> (Arc<AtomicBool>, Wire) {
        let pinned = Arc::new(AtomicBool::new(false));
        let source = Flipping {
            pinned: pinned.clone(),
        };
        (pinned, Wire::new(Arc::new(source), None))
    }

    fn assert_unanchored(refusal: &ConnectError) {
        assert_eq!(refusal.code, ErrorCode::FailedPrecondition);
        let info = api_bones::connect::error_info(refusal).expect("coded");
        assert_eq!(
            info.code,
            api_bones_transport::identity::PEER_SET_UNANCHORED
        );
        assert!(!format!("{refusal:?}").contains("Bearer"));
    }

    #[tokio::test]
    async fn a_source_that_starts_declaring_peers_sends_nothing_more() {
        let (pinned, wire) = flipping();
        let (attempts, batch) = refuses(0);
        assert_eq!(run_one(&wire, &batch).await.expect("unpinned"), 7);
        pinned.store(true, Ordering::SeqCst);
        let refusal = run_one(&wire, &batch).await.expect_err("pinned");
        assert_unanchored(&refusal);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_renewal_that_starts_declaring_peers_is_not_replayed() {
        let (_, wire) = flipping();
        let (attempts, batch) = refuses(1);
        let refusal = run_one(&wire, &batch).await.expect_err("pinned");
        assert_unanchored(&refusal);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }
}

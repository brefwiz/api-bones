// SPDX-License-Identifier: MIT
//! One client's wire: credential checks, admission, the chunk send and the
//! explicit batch call.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use api_bones::connect::{Idempotency, fetch_with_retry, retries_for};
use api_bones_rt::{BoxFuture, Instant};
use connectrpc::ConnectError;
use connectrpc::client::CallOptions;
use tracing::Instrument as _;

use crate::admit::Admission;
use crate::chunk::{self, element_bytes};
use crate::item_error;
use crate::key::{
    CallHeaders, Credential, CredentialAsk, CredentialGuard, CredentialSource, QueueKey,
};
use crate::refresh::{RefreshFlights, Refreshed};
use crate::span::{self, BatchRecord, Observer, Outcome};

/// A boxed future: sendable natively, not `Send` on `wasm32`.
pub type Boxed<T> = BoxFuture<'static, T>;

/// What a batch RPC answered: each requested element with its own outcome, in
/// the order the server returned them. `K` is the element: an id, or the
/// single's request message of a message-item batch, echoed positionally.
pub type WireResults<K, R> = Vec<(K, Result<R, ConnectError>)>;

/// Sends one batch RPC: the template, the elements to put in it, the call
/// options.
#[cfg(not(target_arch = "wasm32"))]
pub type BatchFn<Tmpl, K, R> = Arc<
    dyn Fn(Tmpl, Vec<K>, CallOptions) -> Boxed<Result<WireResults<K, R>, ConnectError>>
        + Send
        + Sync,
>;
/// Sends one batch RPC: the template, the elements to put in it, the call
/// options.
#[cfg(target_arch = "wasm32")]
pub type BatchFn<Tmpl, K, R> =
    Arc<dyn Fn(Tmpl, Vec<K>, CallOptions) -> Boxed<Result<WireResults<K, R>, ConnectError>>>;

/// Everything one client instance shares across its methods.
pub struct Wire {
    pub(crate) admission: Admission,
    pub(crate) credentials: Arc<dyn CredentialSource>,
    pub(crate) observer: Option<Observer>,
    flights: RefreshFlights,
}

/// The credential one call sends: what the source holds, or the one it renewed
/// after the server refused the first. Remembers what the latest send carried,
/// which is what a refusal refused.
#[derive(Clone, Default)]
pub(crate) struct Lease {
    renewed: Arc<Mutex<Option<Credential>>>,
    carried: Arc<Mutex<Option<Credential>>>,
}

impl Lease {
    /// The credential for the next send: the renewed one the first time after a
    /// renewal, otherwise the source's current one checked against `guard`.
    pub(crate) async fn credential(
        &self,
        wire: &Wire,
        guard: &CredentialGuard,
    ) -> Result<Credential, ConnectError> {
        let renewed = self
            .renewed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let credential = match renewed {
            Some(credential) => credential,
            None => wire.verify(guard).await?,
        };
        *self.carried.lock().unwrap_or_else(PoisonError::into_inner) = Some(credential.clone());
        Ok(credential)
    }

    fn carried(&self) -> Option<Credential> {
        self.carried
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn renew(&self, credential: Credential) {
        *self.renewed.lock().unwrap_or_else(PoisonError::into_inner) = Some(credential);
    }
}

/// One batch request about to be sent.
pub(crate) struct ChunkCall<'a> {
    pub guard: &'a CredentialGuard,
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
pub(crate) struct Explicit<'a, Tmpl, K, R> {
    pub rpc: &'static str,
    pub single: &'static str,
    pub batch: &'a BatchFn<Tmpl, K, R>,
    pub template_bytes: usize,
}

/// Completes every started wire span exactly once, including future drop.
struct Completion {
    span: tracing::Span,
    observer: Option<Observer>,
    record: BatchRecord,
    finished: bool,
}

impl Completion {
    fn finish(&mut self, item_errors: usize, outcome: Outcome) {
        self.record.item_errors = item_errors;
        self.record.outcome = outcome;
        self.finished = true;
        span::finish(&self.span, self.observer.as_ref(), &self.record);
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(0, Outcome::Cancelled);
        }
    }
}

impl Wire {
    pub(crate) fn new(credentials: Arc<dyn CredentialSource>, observer: Option<Observer>) -> Self {
        Self {
            admission: Admission::default(),
            credentials,
            observer,
            flights: RefreshFlights::default(),
        }
    }

    /// Runs `send`; when the server refused the credential that send carried,
    /// the source is asked once to renew it, together with every other call
    /// refused on the same credential, and `send` runs once more with the
    /// renewed one.
    ///
    /// A renewal that speaks for another caller than `guard` captured, or a
    /// source that cannot answer, fails the call closed: nothing more is sent.
    /// A source with nothing newer, or a second refusal, ends the call with the
    /// server's refusal. A call is sent at most twice.
    pub(crate) async fn renewing<T, F, Fut>(
        &self,
        guard: &CredentialGuard,
        mut send: F,
    ) -> Result<T, ConnectError>
    where
        F: FnMut(Lease) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let lease = Lease::default();
        let answer = send(lease.clone()).await;
        let refused = match &answer {
            Err(error) if item_error::refused_credential(&*self.credentials, error) => {
                Some(error.clone())
            }
            _ => None,
        };
        let Some(refused) = refused else {
            return answer;
        };
        // No send carried a credential: nothing renewable was refused.
        let Some(held) = lease.carried() else {
            return answer;
        };
        match self
            .flights
            .refresh(guard, &self.credentials, &held)
            .await?
        {
            Refreshed::Replay(credential) => {
                self.unpinned()?;
                lease.renew(credential);
                send(lease).await
            }
            Refreshed::Ended { error, .. } => Err(error.unwrap_or(refused)),
        }
    }

    /// Send one request of a single-call RPC under the renewing rule, then
    /// check the credential still names the caller the call was started for.
    /// `single` receives the request with the options the held credential
    /// calls for; the call is retried once on a renewed credential.
    pub(crate) async fn send_single<Req, T, S, Fut>(
        &self,
        guard: &CredentialGuard,
        headers: &CallHeaders,
        request: Req,
        single: &S,
    ) -> Result<T, ConnectError>
    where
        Req: Clone,
        S: Fn(Req, CallOptions) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let response = self
            .renewing(guard, move |lease| {
                let request = request.clone();
                async move {
                    let credential = lease.credential(self, guard).await?;
                    headers.validate(&credential.headers)?;
                    single(request, headers.call_options(&credential.headers)?).await
                }
            })
            .await;
        self.verify(guard).await?;
        response
    }

    /// The current credential, when its captured identity and required headers remain valid.
    pub(crate) async fn verify(&self, guard: &CredentialGuard) -> Result<Credential, ConnectError> {
        let credential = self.read().await?;
        guard.verify(&credential)?;
        Ok(credential)
    }

    /// The credential the source holds now. A source that cannot answer ends
    /// the call as the fixed `unavailable` refusal unless it marked the
    /// refusal it means the caller to see; only a credential for a
    /// different caller reads as a changed identity, and a source that
    /// declares peers is refused.
    pub(crate) async fn read(&self) -> Result<Credential, ConnectError> {
        let credential = self
            .credentials
            .current(CredentialAsk::default())
            .await
            .map_err(item_error::source_failure)?;
        self.unpinned()?;
        Ok(credential)
    }

    /// Refuses a source that declares peers, which this wire cannot verify.
    fn unpinned(&self) -> Result<(), ConnectError> {
        match self.credentials.peers() {
            Some(_) => Err(item_error::peer_set_unanchored()),
            None => Ok(()),
        }
    }

    /// Send one batch request under a wire slot. The credential is re-read and
    /// re-checked before every send or retry and before the answer is delivered.
    ///
    /// The result holds one outcome per id, in `ids` order; an `Err` fails
    /// every position of the chunk.
    pub(crate) async fn send_chunk<Tmpl: Clone, K: Clone + PartialEq, R>(
        &self,
        call: &ChunkCall<'_>,
        batch: &BatchFn<Tmpl, K, R>,
        template: Tmpl,
        ids: Vec<K>,
        headers: &CallHeaders,
    ) -> Result<Vec<Result<R, ConnectError>>, ConnectError> {
        let _slot = self.admission.acquire(call.queue).await?;
        let credential = self.verify(call.guard).await?;
        headers.validate(&credential.headers)?;
        let begun = record(call, ids.len(), 0, Outcome::Ok);
        let span = span::open(&begun);
        let mut completion = Completion {
            span: span.clone(),
            observer: self.observer.clone(),
            record: begun,
            finished: false,
        };
        let (template, retry_ids) = (template, ids.clone());
        // The call's own timeout bounds every retry wait: the batch ends rather
        // than sleeping past it, with the refusal when it was throttled and as
        // `deadline_exceeded` otherwise.
        let deadline = headers
            .timeout_budget()
            .and_then(|timeout| Instant::now().checked_add(timeout));
        let answer = self
            .renewing(call.guard, move |lease| {
                let (template, ids) = (template.clone(), retry_ids.clone());
                fetch_with_retry(
                    move || {
                        let template = template.clone();
                        let ids = ids.clone();
                        let lease = lease.clone();
                        async move {
                            let credential = lease.credential(self, call.guard).await?;
                            let options = headers.call_options(&credential.headers)?;
                            batch(template, ids, options).await
                        }
                    },
                    retries_for(Idempotency::NoSideEffects),
                    deadline,
                )
                .instrument(span.clone())
            })
            .await;
        if let Err(error) = self.verify(call.guard).await {
            completion.finish(0, Outcome::Error);
            return Err(error);
        }
        let results = match answer {
            Ok(results) => results,
            Err(error) => {
                completion.finish(0, Outcome::Error);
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

    /// An explicit batch of ids: one outcome per input id, in input order.
    ///
    /// Ids are deduplicated, split into chunks and sent one chunk after the
    /// other. The identity is checked before every chunk: once it changed,
    /// every unsent chunk fails without being sent, and answers already
    /// delivered stay.
    pub(crate) async fn run_explicit<Tmpl: Clone, R: Clone>(
        &self,
        explicit: &Explicit<'_, Tmpl, String, R>,
        template: Tmpl,
        ids: &[String],
        headers: &CallHeaders,
    ) -> (Vec<Result<R, ConnectError>>, Option<CredentialGuard>) {
        if ids.is_empty() {
            return (Vec::new(), None);
        }
        let (distinct, positions) = chunk::dedup(ids);
        let sizes: Vec<usize> = distinct.iter().map(|id| element_bytes(id)).collect();
        self.run_elements(explicit, template, distinct, &sizes, &positions, headers)
            .await
    }

    /// An explicit batch of message items: one outcome per input item, in
    /// input order. Items are never deduplicated: every position is sent and
    /// answered on its own. `sizes[i]` is the encoded size of item `i` as one
    /// element of the request.
    pub(crate) async fn run_items<Tmpl: Clone, K: Clone + PartialEq, R: Clone>(
        &self,
        explicit: &Explicit<'_, Tmpl, K, R>,
        template: Tmpl,
        items: Vec<K>,
        sizes: &[usize],
        headers: &CallHeaders,
    ) -> (Vec<Result<R, ConnectError>>, Option<CredentialGuard>) {
        if items.is_empty() {
            return (Vec::new(), None);
        }
        let positions: Vec<usize> = (0..items.len()).collect();
        self.run_elements(explicit, template, items, sizes, &positions, headers)
            .await
    }

    /// Chunk `elements`, send the chunks in order and fan each element's
    /// outcome back out to the input `positions` that share it.
    async fn run_elements<Tmpl: Clone, K: Clone + PartialEq, R: Clone>(
        &self,
        explicit: &Explicit<'_, Tmpl, K, R>,
        template: Tmpl,
        elements: Vec<K>,
        sizes: &[usize],
        positions: &[usize],
        headers: &CallHeaders,
    ) -> (Vec<Result<R, ConnectError>>, Option<CredentialGuard>) {
        let requested = positions.len();
        let failed = |error: &ConnectError| -> Vec<Result<R, ConnectError>> {
            (0..requested).map(|_| Err(error.clone())).collect()
        };
        let credential = match self.read().await {
            Ok(credential) => credential,
            Err(error) => return (failed(&error), None),
        };
        let guard = match CredentialGuard::capture(&credential) {
            Ok(guard) => guard,
            Err(error) => return (failed(&error), None),
        };
        if let Err(error) = headers.validate(&credential.headers) {
            return (failed(&error), None);
        }
        let queue = QueueKey::of(&credential);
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
                    guard: &guard,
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
                self.send_chunk(&call, explicit.batch, template.clone(), sent, headers)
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
        let outcomes = positions
            .iter()
            .map(|&p| {
                slots[p].clone().unwrap_or_else(|| {
                    Err(ConnectError::internal("a batch position was not answered"))
                })
            })
            .collect();
        (outcomes, Some(guard))
    }
}

fn record(call: &ChunkCall<'_>, items: usize, item_errors: usize, outcome: Outcome) -> BatchRecord {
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
    use crate::key::Anonymous;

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
        for (failure, timeout, ends_as, names) in [
            (
                throttled("3"),
                Duration::from_secs(2),
                ErrorCode::ResourceExhausted,
                Some("3"),
            ),
            (
                ConnectError::unavailable("draining"),
                Duration::from_millis(10),
                ErrorCode::DeadlineExceeded,
                None,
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
            let refused = outcome.expect_err("deadline");
            assert_eq!(refused.code, ends_as);
            let named = refused.response_headers().get("retry-after");
            assert_eq!(named.map(|value| value.to_str().expect("ascii")), names);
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

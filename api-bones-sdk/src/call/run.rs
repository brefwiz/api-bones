// SPDX-License-Identifier: MIT
//! One RPC under the call helper: its span, its budget, its identity checks.

use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use api_bones::Reach;
use api_bones::connect::{Delivery, Idempotency, RetryPlan, fetch_with_retry_in};
use api_bones_batch::{Credential, CredentialSource, HeaderPair, Refreshed};
use api_bones_rt as rt;
use api_bones_transport::Deadline;
#[cfg(not(target_arch = "wasm32"))]
use api_bones_transport::{connection_reset, reach_of};
use connectrpc::{ConnectError, ErrorCode};
use futures_util::future::{Either, select};
use serde_json::json;

use super::abort::AbortFlag;
use super::attempt::{Attempt, LatestAttempt};
use super::identity::{IdentityGuard, WalkGuard};
#[cfg(exchange)]
use super::peers;
use super::{CallEnv, refusal};
use crate::baggage::{self, Baggage};
use crate::ctx::CallCtx;
use crate::error::{CANCELED, Error};
use crate::span::{ActiveSpan, Attributes, SpanKind, SpanStatus, Tracer};

/// The RPC a call makes: its `package.Service` and its method.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Route {
    pub(crate) service: &'static str,
    pub(crate) method: &'static str,
}

impl Route {
    /// The span name: `<package.Service>/<Method>`.
    pub(crate) fn name(&self) -> String {
        format!("{}/{}", self.service, self.method)
    }

    /// The attributes of the spans the RPC opens.
    pub(crate) fn attributes(&self) -> Attributes {
        Attributes::from([
            ("rpc.system".to_owned(), json!("connect_rpc")),
            ("rpc.service".to_owned(), json!(self.service)),
            ("rpc.method".to_owned(), json!(self.method)),
        ])
    }
}

/// What a run's send answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expects {
    /// The RPC's one response.
    Response,
    /// A stream's open: the server is told no deadline, since the one it would
    /// apply bounds the whole stream, not just the open. The open stays inside
    /// the budget.
    StreamOpen,
}

/// What one RPC attempt-set runs under.
pub(crate) struct Plan<'a> {
    pub(crate) env: &'a CallEnv,
    pub(crate) route: Route,
    /// The context the RPC's span opens under.
    pub(crate) parent: &'a CallCtx,
    /// When the budget runs out; fixed by the caller, once.
    pub(crate) deadline: Option<rt::Instant>,
    /// Repeats the method's idempotency permits.
    pub(crate) retries: u8,
    pub(crate) idempotency: Idempotency,
    /// Whether a changed identity is the batch's own refusal.
    pub(crate) batch: bool,
    pub(crate) expects: Expects,
    /// Whether the deadline is the whole call's, a raw call's timeout, and so
    /// is stated to the server for a stream too.
    pub(crate) whole: bool,
    /// Whether the env's sink sees the RPC's span. A call whose root span the
    /// sink did not record opens its spans unreported: the request still
    /// carries a trace context, and the host never hears of the children.
    pub(crate) record: bool,
    pub(crate) abort: Option<&'a AbortFlag>,
    /// The identity a whole list walk runs as; `None` when the RPC captures
    /// its own.
    pub(crate) walk: Option<&'a WalkGuard>,
    /// Keeps the record of the latest send: what an abandonment of the caller's
    /// reads the socket facts from.
    pub(crate) latest: &'a LatestAttempt,
}

/// What a replaying caller keeps across the sends of one run.
struct Replay<'r> {
    /// The credential the latest send carried.
    carried: &'r Mutex<Option<Credential>>,
    /// Set once the call's one renewal is used.
    spent: &'r AtomicBool,
    /// A renewed credential the first send carries.
    renewed: Option<Credential>,
    /// The credential the caller already read, which the first send carries
    /// when nothing renewed is held; the renewal stays unspent.
    seed: Option<Credential>,
    /// Whether the identity is checked once more after an answer arrived. A
    /// flight shared by several callers leaves that check to each of them,
    /// against the identity each started as.
    checked: bool,
}

impl Plan<'_> {
    /// Runs the RPC as one `client` span: every attempt, the whole of it
    /// inside the budget, abandonable by the abort.
    ///
    /// A refusal of the core comes back as a `ConnectError` carrying its
    /// `ErrorInfo`, which `Error::from` turns into the vocabulary's error.
    pub(crate) async fn run<T, F, Fut>(self, send: F) -> Result<T, ConnectError>
    where
        F: FnMut(Attempt) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        self.run_with(send, &Mutex::new(None), &AtomicBool::new(false), None)
            .await
    }

    /// As [`Plan::run`], for a flight several callers share: the identity is
    /// not checked after the answer arrived, since each caller checks it
    /// against its own before it is delivered. The first send carries `credential`,
    /// the credential the launching caller read in its own task.
    pub(crate) async fn run_shared<T, F, Fut>(
        self,
        credential: Credential,
        send: F,
    ) -> Result<T, ConnectError>
    where
        F: FnMut(Attempt) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let carried = Mutex::new(None);
        let spent = AtomicBool::new(false);
        self.run_replay(
            send,
            Replay {
                carried: &carried,
                spent: &spent,
                renewed: None,
                seed: Some(credential),
                checked: false,
            },
        )
        .await
    }

    /// As [`Plan::run`], for a caller that keeps what the sends carried and
    /// may replay the RPC: `carried` is left holding the credential the latest
    /// send carried, and a `renewed` credential is what the first send
    /// carries, with the renewal already spent. `spent` is set once the call's
    /// one renewal is used; set on entry, no send of this run asks again.
    pub(crate) async fn run_with<T, F, Fut>(
        self,
        send: F,
        carried: &Mutex<Option<Credential>>,
        spent: &AtomicBool,
        renewed: Option<Credential>,
    ) -> Result<T, ConnectError>
    where
        F: FnMut(Attempt) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        self.run_replay(
            send,
            Replay {
                carried,
                spent,
                renewed,
                seed: None,
                checked: true,
            },
        )
        .await
    }

    async fn run_replay<T, F, Fut>(self, send: F, replay: Replay<'_>) -> Result<T, ConnectError>
    where
        F: FnMut(Attempt) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let env = self.env;
        let tracer = if self.record {
            env.tracer.clone()
        } else {
            Tracer::default()
        };
        let span = tracer
            .start(
                &self.route.name(),
                SpanKind::Client,
                self.parent,
                self.route.attributes(),
            )
            .map_err(|_| crate::error::no_random_source())?;
        let local = WalkGuard::default();
        let walk = self.walk.unwrap_or(&local);
        // Set when a shared renewal already told the host of this refusal.
        let told = AtomicBool::new(false);
        let outcome = guarded(
            self.deadline,
            self.abort,
            // Boxed once here: the generic attempts future is large, and every
            // awaiter of an RPC would otherwise carry it inline.
            Box::pin(async {
                // The facts are attached before the expiry is judged: the
                // budget's refusal replaces the error they are matched to.
                self.attempts(&span, walk, &told, send, replay)
                    .await
                    .map_err(|error| self.latest.wire().attach(error))
            }),
        )
        .await
        // The work is dropped by now, so an abandoned send has its record.
        .map_err(|error| self.latest.wire().delivered(error));
        match &outcome {
            Ok(_) => {
                // A stream's open is answered only by its first frame.
                #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
                if self.expects == Expects::Response {
                    env.answered();
                }
                span.end(SpanStatus::Ok);
            }
            Err(error) if refusal::is(error, CANCELED) => span.end(SpanStatus::Unset),
            Err(error) => span.fail(&Error::from(error.clone())),
        }
        if let Err(error) = &outcome {
            if !told.load(Ordering::SeqCst) {
                env.refused(error, Some(walk), true);
            }
        }
        outcome
    }

    /// Every send of the RPC. The identity is read first (a list walk reads
    /// it once, on its first read), checked again before each send and retry,
    /// and checked once more after an answer arrived, before it is delivered.
    ///
    /// A server that refuses the credential as unauthenticated is asked once
    /// to have it renewed, together with every other call refused on the same
    /// credential. A renewal for the same caller is sent first, apart from the
    /// retry budget; one that has nothing newer, or another caller's, ends the
    /// call with the server's refusal or `IDENTITY_CHANGED`. `told` is set
    /// when the renewal already reported the refusal. `carried` holds the
    /// credential the latest send carried: what a refusal refused.
    async fn attempts<T, F, Fut>(
        &self,
        span: &ActiveSpan,
        walk: &WalkGuard,
        told: &AtomicBool,
        send: F,
        replay: Replay<'_>,
    ) -> Result<T, ConnectError>
    where
        F: FnMut(Attempt) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let Replay {
            carried,
            spent,
            mut renewed,
            mut seed,
            checked,
        } = replay;
        let source: &dyn CredentialSource = &*self.env.credentials;
        let guard = walk.get(source, self.batch).await?;
        self.env.record(walk);
        let language = walk.language(self.env.locale.as_ref());
        let baggage = baggage::parse(self.parent.baggage.as_deref());
        let trace = trace_headers(span, baggage.as_ref());
        let stated = self.stated_deadline();
        // A client identity that is unusable sends nothing, bound or not.
        #[cfg(exchange)]
        let presentation = self.env.admitted()?;
        #[cfg(not(exchange))]
        self.env.admitted()?;
        #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
        let server_trust = self.env.lone_server_trust()?;
        #[cfg(exchange)]
        let declared = self.env.peers.as_ref();
        // The sends take turns, but each one is made after an await.
        let send = Mutex::new(send);
        let latest = self.latest;
        // A seeded renewal is the one this call may ask for, already spent.
        if renewed.is_some() {
            spent.store(true, Ordering::SeqCst);
        }
        let origin = self.env.origin.as_deref().unwrap_or_default();
        let method = format!("/{}/{}", self.route.service, self.route.method);
        let proof = |error: &ConnectError| delivery(error, latest);
        loop {
            // Only the first send carries the renewed or the seeded credential;
            // a retry reads the source again.
            let mut first = renewed.take().or_else(|| seed.take());
            let answer = fetch_with_retry_in(
                || {
                    let first = first.take();
                    let (guard, send, trace, carried) = (&guard, &send, &trace, carried);
                    #[cfg(exchange)]
                    let (jar, presentation, declared) = (&self.env.jar, &presentation, declared);
                    #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
                    let server_trust = &server_trust;
                    async move {
                        let credential = match first {
                            Some(credential) => credential,
                            None => guard.verify(source).await?,
                        };
                        #[cfg(exchange)]
                        let attempt = Attempt::new(
                            credential.clone(),
                            trace,
                            stated,
                            jar.clone(),
                            presentation.clone(),
                        )?
                        .pinned(peers::carried(declared, &credential.headers)?);
                        #[cfg(not(exchange))]
                        let attempt = Attempt::new(credential.clone(), trace, stated)?;
                        let attempt = attempt.speaking(language).background(self.env.background);
                        #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
                        let attempt = attempt.under(server_trust.clone());
                        *carried.lock().unwrap_or_else(PoisonError::into_inner) = Some(credential);
                        latest.sending(&attempt);
                        let wire = latest.wire();
                        let pending = {
                            let mut send = send.lock().unwrap_or_else(PoisonError::into_inner);
                            (*send)(attempt)
                        };
                        let answer = pending.await;
                        if answer.is_err() {
                            wire.failed();
                        }
                        answer
                    }
                },
                RetryPlan::new(&self.env.retry, self.retries, self.deadline)
                    .to(origin, &method, self.idempotency)
                    .proven_by(&proof),
            )
            .await;
            match answer {
                Err(refused)
                    if refused_credential(source, &refused)
                        && !spent.swap(true, Ordering::SeqCst) =>
                {
                    renewed = Some(
                        self.renewal_of_carried(walk, told, &guard, carried, refused)
                            .await?,
                    );
                }
                answer => {
                    let answer = answer?;
                    if checked {
                        guard.verify(source).await?;
                    }
                    return Ok(answer);
                }
            }
        }
    }
}

impl Plan<'_> {
    /// The deadline the server is told.
    fn stated_deadline(&self) -> Option<Deadline> {
        self.deadline
            .filter(|_| self.whole || self.expects == Expects::Response)
            .map(Deadline)
    }

    /// The renewal of the credential the latest send `carried`. When no send
    /// carried one, nothing renewable was refused and the call ends with
    /// `refused`.
    async fn renewal_of_carried(
        &self,
        walk: &WalkGuard,
        told: &AtomicBool,
        guard: &IdentityGuard,
        carried: &Mutex<Option<Credential>>,
        refused: ConnectError,
    ) -> Result<Credential, ConnectError> {
        let held = carried
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(held) = held else {
            return Err(refused);
        };
        self.renewal(walk, told, guard, &held, refused).await
    }

    /// The credential that replaces `held`, which the server `refused`, shared
    /// with every other call refused on it. When none comes, the call ends with
    /// the error returned, and `told` is set: the host has heard of it.
    async fn renewal(
        &self,
        walk: &WalkGuard,
        told: &AtomicBool,
        guard: &IdentityGuard,
        held: &Credential,
        refused: ConnectError,
    ) -> Result<Credential, ConnectError> {
        let refreshed = self
            .env
            .flights
            .refresh(guard, &self.env.credentials, held)
            .await;
        match refreshed {
            Err(error) => {
                // The caller's credential cannot be renewed: its slot goes,
                // and the host is not told twice.
                self.env.clear_slot(walk);
                told.store(true, Ordering::SeqCst);
                Err(error)
            }
            Ok(Refreshed::Replay(credential)) => Ok(credential),
            Ok(Refreshed::Ended { error, first }) => {
                // The renewal is shared: every waiter clears its own walk's
                // cache slot, only the first tells the host.
                let error = error.unwrap_or(refused);
                self.env.clear_slot(walk);
                self.env.refused(&error, Some(walk), first);
                told.store(true, Ordering::SeqCst);
                Err(error)
            }
        }
    }
}

/// Whether `error` is a server refusing the credential `source` sent it, which
/// neither identity change of the SDK is.
pub(super) fn refused_credential(source: &dyn CredentialSource, error: &ConnectError) -> bool {
    !refusal::is_identity_changed(error) && api_bones_batch::refused_credential(source, error)
}

/// Whether `error` is the expiry of the budget ending at `deadline`, as the
/// transport or the server reports it. A server is told the time left in whole
/// milliseconds, rounded down, so its expiry may come up to one early.
fn reports_expiry(error: &ConnectError, deadline: rt::Instant) -> bool {
    error.code == ErrorCode::DeadlineExceeded
        && rt::Instant::now() + Duration::from_millis(1) >= deadline
}

/// `work` inside the deadline, abandoned when the abort fires. Losing either
/// race drops `work`, which aborts whatever it has in flight.
pub(super) async fn guarded<T>(
    deadline: Option<rt::Instant>,
    abort: Option<&AbortFlag>,
    work: impl Future<Output = Result<T, ConnectError>>,
) -> Result<T, ConnectError> {
    let bounded = async {
        let Some(deadline) = deadline else {
            return work.await;
        };
        let left = deadline.saturating_duration_since(rt::Instant::now());
        match rt::timeout(left, work).await {
            // The transport and the server hold the same deadline and may
            // report its passing first.
            Ok(Err(error)) if reports_expiry(&error, deadline) => {
                Err(refusal::budget_elapsed_as(&error))
            }
            Ok(outcome) => outcome,
            Err(_) => Err(refusal::budget_elapsed()),
        }
    };
    let Some(abort) = abort else {
        return bounded.await;
    };
    let bounded = pin!(bounded);
    match select(abort.aborted(), bounded).await {
        Either::Left(_) => Err(refusal::canceled()),
        Either::Right((outcome, _)) => outcome,
    }
}

impl CallEnv {
    /// Drops the revision cache slot of the identity `walk` captured; nothing
    /// when it captured none.
    pub(super) fn clear_slot(&self, walk: &WalkGuard) {
        if let (Some(cache), Some(identity)) = (&self.cache, walk.cache_identity()) {
            cache.clear_identity(identity.as_str());
        }
    }

    /// Notes that `walk`'s identity filled a slot of the env's session.
    fn record(&self, walk: &WalkGuard) {
        if let (Some(session), Some(identity)) = (&self.session, walk.cache_identity()) {
            session.record(&identity);
        }
    }

    /// What a failed RPC touches: a changed identity or a refused credential
    /// drops the revision cache slot of the call's own identity and no other
    /// (nothing when its credential was never read), and a refused credential
    /// tells the host when `notify`. An unauthenticated answer the source does
    /// not claim touches neither.
    pub(super) fn refused(&self, error: &ConnectError, walk: Option<&WalkGuard>, notify: bool) {
        let identity_changed = refusal::is_identity_changed(error);
        let refused = refused_credential(&*self.credentials, error);
        if identity_changed || refused {
            if let Some(walk) = walk {
                self.clear_slot(walk);
            }
        }
        if refused && notify {
            self.session_ended();
        }
    }

    /// A call of the env was answered: one sent with credentials proves the
    /// session live, so its next end is told.
    #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
    pub(super) fn answered(&self) {
        if self.credentialed
            && let Some(signals) = &self.signals
        {
            signals.live();
        }
    }

    /// Tells the host the session ended: through the signals of the origin
    /// when the env joined them, which tell every instance once, else at once.
    fn session_ended(&self) {
        #[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
        if let Some(signals) = &self.signals {
            signals.ended_here();
            return;
        }
        if let Some(notify) = &self.unauthenticated {
            notify();
        }
    }
}

/// The trace context a request carries: the `traceparent` of the span it runs
/// under and, when there is one, its `tracestate` and the call's `baggage`.
fn trace_headers(span: &ActiveSpan, baggage: Option<&Baggage>) -> Vec<HeaderPair> {
    let mut headers = vec![("traceparent".to_owned(), span.traceparent().into_bytes())];
    if let Some(state) = span.tracestate() {
        headers.push(("tracestate".to_owned(), state.as_bytes().to_vec()));
    }
    if let Some(baggage) = baggage {
        headers.push(("baggage".to_owned(), baggage.as_bytes().to_vec()));
    }
    headers
}

/// What the transport can prove about the failed attempt `latest` last sent.
/// A browser or Node host proves nothing, so the method's declaration decides.
#[cfg(not(target_arch = "wasm32"))]
fn delivery(error: &ConnectError, latest: &LatestAttempt) -> Delivery {
    if latest.wire().body_failed() {
        Delivery::ResponseBegun
    } else if reach_of(error) == Reach::Unreached {
        Delivery::Undelivered
    } else if connection_reset(error) {
        Delivery::ResetBeforeResponse
    } else {
        Delivery::Unproven
    }
}

#[cfg(target_arch = "wasm32")]
fn delivery(_: &ConnectError, _: &LatestAttempt) -> Delivery {
    Delivery::Unproven
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use api_bones::connect::Idempotency;
    use api_bones::connect::SendsThrough;
    use api_bones_batch::{CredentialAsk, Identity};
    use bytes::Bytes;
    use connectrpc::client::{BoxFuture, ClientBody, ClientTransport};
    use http::{Request, Response};
    use http_body_util::{BodyExt as _, Empty};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn an_expiry_reported_at_the_deadline_is_the_budgets() {
        let budget = Duration::from_secs(1);
        for (spent, expected) in [
            (budget, refusal::budget_elapsed()),
            (Duration::from_millis(999), refusal::budget_elapsed()),
            (budget / 2, ConnectError::deadline_exceeded("upstream")),
        ] {
            let deadline = rt::Instant::now() + budget;
            let ended = guarded(Some(deadline), None, async {
                rt::sleep(spent).await;
                Err::<(), _>(ConnectError::deadline_exceeded("upstream"))
            })
            .await
            .expect_err("expired");
            assert_eq!(Error::from(ended), Error::from(expected), "{spent:?}");
        }
    }

    /// An env whose credential carries the header `name`, with another value
    /// once it was renewed.
    fn env(name: &'static str) -> CallEnv {
        CallEnv::new(move |ask: CredentialAsk| {
            let value: &[u8] = if ask.refresh { b"renewed" } else { b"first" };
            let credential = Credential {
                identity: Identity {
                    subject: "a".to_owned(),
                    org: "org".to_owned(),
                },
                headers: vec![(name.to_owned(), value.to_vec())],
            };
            async move { Ok::<_, ConnectError>(credential) }
        })
    }

    fn named<'a>(headers: &'a [HeaderPair], name: &str) -> Vec<&'a [u8]> {
        headers
            .iter()
            .filter(|(present, _)| present == name)
            .map(|(_, value)| value.as_slice())
            .collect()
    }

    /// Records whether each request it is handed is marked [`Background`].
    ///
    /// [`Background`]: api_bones_transport::Background
    #[derive(Clone, Default)]
    struct Marks(Arc<Mutex<Vec<bool>>>);

    impl SendsThrough for Marks {
        fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
            visit(self);
        }
    }

    impl ClientTransport for Marks {
        type ResponseBody = Empty<Bytes>;
        type Error = ConnectError;

        fn send(
            &self,
            request: Request<ClientBody>,
        ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
            let marked = request
                .extensions()
                .get::<api_bones_transport::Background>()
                .is_some();
            self.0.lock().expect("marks").push(marked);
            Box::pin(async { Err(ConnectError::invalid_argument("recorded")) })
        }
    }

    #[tokio::test]
    async fn a_background_call_marks_its_sends_and_no_other_call_does() {
        let env = env("x-request");
        let marks = Marks::default();
        for background in [true, false] {
            let call = env.call("pkg.Service", "Method");
            let call = if background {
                call.in_background()
            } else {
                call
            };
            let transport = marks.clone();
            call.unary(Idempotency::Unspecified, move |attempt| {
                let transport = attempt.transport(transport.clone());
                async move {
                    let body: ClientBody = Empty::<Bytes>::new()
                        .map_err(|never| match never {})
                        .boxed();
                    transport.send(Request::new(body)).await.map(drop)
                }
            })
            .await
            .expect_err("recorded failure");
        }
        assert_eq!(*marks.0.lock().expect("marks"), vec![true, false]);
    }

    #[test]
    fn baggage_follows_tracestate_and_is_left_out_when_there_is_none() {
        let parent = CallCtx {
            traceparent: Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_owned()),
            tracestate: Some("vendor=1".to_owned()),
            ..CallCtx::default()
        };
        let span = Tracer::default()
            .start("x", SpanKind::Client, &parent, Attributes::new())
            .expect("a random source");
        let names = |headers: &[HeaderPair]| -> Vec<String> {
            headers.iter().map(|(name, _)| name.clone()).collect()
        };
        let carried = baggage::parse(Some("user=alice"));
        let with = trace_headers(&span, carried.as_ref());
        assert_eq!(names(&with), ["traceparent", "tracestate", "baggage"]);
        assert_eq!(named(&with, "baggage"), [b"user=alice".as_slice()]);
        let without = trace_headers(&span, None);
        assert_eq!(names(&without), ["traceparent", "tracestate"]);
    }

    #[tokio::test(start_paused = true)]
    async fn every_send_of_a_call_carries_the_baggage_it_started_with() {
        let env = env("x-session");
        let ctx = CallCtx {
            baggage: Some("user=alice, bad member".to_owned()),
            ..CallCtx::default()
        };
        // Started inside the caller's context, sent outside it.
        let call = CallCtx::with(ctx, || env.call("acme.v1.Widgets", "GetWidget"));
        let seen = Mutex::new(Vec::new());
        let answer = call
            .unary(Idempotency::NoSideEffects, |attempt| {
                let mut seen = seen.lock().expect("seen");
                seen.push(attempt.headers().to_vec());
                std::future::ready(match seen.len() {
                    1 => Err(ConnectError::unavailable("busy")),
                    2 => Err(ConnectError::unauthenticated("expired")),
                    _ => Ok(7),
                })
            })
            .await;
        assert_eq!(answer.expect("replayed"), 7);
        let seen = seen.into_inner().expect("seen");
        assert_eq!(seen.len(), 3, "a send, a retry and a replay");
        assert_eq!(named(&seen[2], "x-session"), [b"renewed".as_slice()]);
        for headers in &seen {
            assert_eq!(named(headers, "baggage"), [b"user=alice".as_slice()]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_reads_its_locale_once_and_every_send_asks_for_it() {
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let env = env("x-session").with_locale(move || {
            let read = counted.fetch_add(1, Ordering::SeqCst);
            Some(["pt_BR", "fr"][read.min(1)].to_owned())
        });
        for (expected, calls) in [(b"pt-BR".as_slice(), 1), (b"fr".as_slice(), 2)] {
            let seen = Mutex::new(Vec::new());
            env.call("acme.v1.Widgets", "GetWidget")
                .unary(Idempotency::NoSideEffects, |attempt| {
                    let mut seen = seen.lock().expect("seen");
                    seen.push(attempt.headers().to_vec());
                    std::future::ready(match seen.len() {
                        1 => Err(ConnectError::unavailable("busy")),
                        _ => Ok(7),
                    })
                })
                .await
                .expect("retried");
            for headers in seen.into_inner().expect("seen") {
                assert_eq!(named(&headers, "accept-language"), [expected]);
            }
            assert_eq!(reads.load(Ordering::SeqCst), calls);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_locale_that_is_absent_or_no_language_tag_sends_no_header() {
        for named_locale in [None, Some(""), Some("not a tag")] {
            let env = env("x-session").with_locale(move || named_locale.map(ToOwned::to_owned));
            env.call("acme.v1.Widgets", "GetWidget")
                .unary(Idempotency::NoSideEffects, |attempt| {
                    assert_eq!(
                        named(attempt.headers(), "accept-language"),
                        [] as [&[u8]; 0]
                    );
                    std::future::ready(Ok::<u32, ConnectError>(7))
                })
                .await
                .expect("sent");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_credential_that_names_a_header_the_call_writes_makes_no_send() {
        for header in ["Baggage", "Accept-Language"] {
            let sends = AtomicBool::new(false);
            let refused = env(header)
                .call("acme.v1.Widgets", "GetWidget")
                .unary(Idempotency::NoSideEffects, |_| {
                    sends.store(true, Ordering::SeqCst);
                    std::future::ready(Ok::<u32, ConnectError>(7))
                })
                .await
                .expect_err("refused");
            assert_eq!(
                refused.code,
                Error::from(ConnectError::failed_precondition("x")).code
            );
            assert!(!sends.load(Ordering::SeqCst), "{header}");
        }
    }
}

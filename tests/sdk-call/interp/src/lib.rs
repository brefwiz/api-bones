// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The interpreter: runs a [`ScenarioProgram`] against a [`Backend`] and the
//! fixture, judging every expectation with [`api_bones_sdk_testkit::expect`].
//!
//! The interpreter owns what is common to every backend: the outcomes by op
//! id, what each list, watch and batch delivered, the gates, spawn and join,
//! and the expectations that need a channel (host, tracer, cache). A backend
//! only runs the SDK and host ops it is handed and projects what came back.

/// The pattern of every op on a stateful object.
macro_rules! object_ops {
    () => {
        Op::ObjectOpen { .. }
            | Op::ObjectCall { .. }
            | Op::ObjectStream { .. }
            | Op::ObjectSub { .. }
            | Op::ObjectPass { .. }
            | Op::ObjectRelease { .. }
            | Op::ObjectCollect
    };
}

/// Routes `ObjectCall` and `ObjectStream` to the backend's `object_call`,
/// `object_stream` and `pass_stream`; any other op is `$otherwise`.
macro_rules! route_object_method {
    ($backend:expr, $op:expr, $otherwise:expr) => {
        match $op {
            Op::ObjectCall {
                id,
                of,
                method,
                args,
            } => $backend.object_call(id, of, method, args).await,
            Op::ObjectStream {
                id,
                of,
                objects,
                method,
                args,
            } if objects.is_empty() => $backend.object_stream(id, of, method, args).await,
            Op::ObjectStream {
                id,
                of,
                objects,
                method,
                args,
            } => $backend.pass_stream(id, of, objects, method, args).await,
            _ => $otherwise,
        }
    };
}

pub mod direct;
pub mod ffi;
mod formatted;
pub mod served;
pub use api_bones_sdk_testkit::outcome;

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use api_bones_sdk_testkit::expect::{self, Delivered, State};
use api_bones_sdk_testkit::golden::{GOLDEN_SCHEMA, Golden, GoldenStep, mask_traceparents};
use api_bones_sdk_testkit::program::{
    Base, By, Identity, Op, OpId, ScenarioProgram, Scoped, SpanExpect,
};
use outcome::Outcome;

/// What the host was told and asked, since the last `host.forget`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostSeen {
    /// Times a server refused the caller as unauthenticated.
    pub told: u64,
    /// Times the credential source was asked to refresh.
    pub refreshed: u64,
}

/// A span the tracer started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanRecord {
    /// The span name.
    pub name: String,
    /// The status it ended with; none while it runs.
    pub status: Option<String>,
    /// The `traceparent` of its parent.
    pub parent: Option<String>,
    /// Its own `traceparent`.
    pub traceparent: String,
}

/// Where the SDK under test is run. The direct backend drives the idiomatic
/// Layer 2; the ffi backend drives the `api-bones-sdk-ffi` types.
#[async_trait]
pub trait Backend: Send + Sync + 'static {
    /// `direct` or `ffi`; only `direct` records goldens.
    fn name(&self) -> &'static str;

    /// Runs an `sdk` or `host` op and projects what came back. A refusal is an
    /// outcome ([`Outcome::Refused`]), never an error.
    async fn run(&self, op: &Op) -> Outcome;

    /// Told before each scenario runs which program it is about to run, so a
    /// backend may adapt to what the program does as a whole.
    fn begin(&self, _scenario: &ScenarioProgram) {}

    /// The host's counters.
    async fn host_seen(&self) -> HostSeen;

    /// What the credential source was asked and answered, in order, one text
    /// per ask; empty when the backend keeps no such record.
    async fn host_asks(&self) -> Vec<String> {
        Vec::new()
    }

    /// The spans the tracer recorded.
    async fn spans(&self) -> Vec<SpanRecord>;

    /// Everything the tracer was handed at the start and the end of each span,
    /// as text; empty when the backend keeps no such record.
    async fn span_texts(&self) -> Vec<String> {
        Vec::new()
    }

    /// Whether `member` is a method of `kind` of the surface under test.
    async fn surface(&self, member: &str, kind: &str) -> Result<(), String>;
}

/// The fixture's control plane: one `POST /op`.
#[async_trait]
pub trait Fixture: Send + Sync {
    /// Sends `op` verbatim; the value a query op answers, or the fixture's
    /// text when it says `ok: false`.
    async fn op(&self, op: &Value) -> Result<Option<Value>, String>;
}

/// A step that did not pass: the op, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The step text.
    pub step: String,
    /// What went wrong.
    pub text: String,
}

/// How long one operation runs before it is reported as still running.
const STALL_REPORT: std::time::Duration = std::time::Duration::from_secs(30);

/// Runs the scenarios of one program against one backend.
pub struct Interp<B: Backend, F: Fixture> {
    backend: Arc<B>,
    fixture: F,
    state: State,
    spawned: BTreeMap<OpId, (Op, JoinHandle<Outcome>)>,
    caller: Option<Identity>,
    /// The address and numbers page size of the SDK opened last.
    last_open: Option<(Base, Option<u32>)>,
}

impl<B: Backend, F: Fixture> Interp<B, F> {
    /// An interpreter over `backend` and `fixture`, with nothing run yet.
    #[must_use]
    pub fn new(backend: Arc<B>, fixture: F) -> Self {
        Self {
            backend,
            fixture,
            state: State::default(),
            spawned: BTreeMap::new(),
            caller: None,
            last_open: None,
        }
    }

    /// Runs `scenario` and returns its golden projection.
    ///
    /// # Errors
    /// The first step that fails.
    ///
    /// # Panics
    /// When an outcome does not serialise.
    pub async fn run(
        &mut self,
        scenario: &ScenarioProgram,
        feature: &str,
        program_sha256: &str,
        fixture_sha256: &str,
    ) -> Result<Golden, Failure> {
        self.state = State::default();
        self.spawned.clear();
        self.caller = None;
        self.last_open = None;
        self.backend.begin(scenario);
        let mut seen = Vec::new();
        let mut steps = Vec::new();
        for step in &scenario.steps {
            let mut outcome = BTreeMap::new();
            for op in &step.ops {
                // A scenario cut off by its time limit names only its last
                // step: say which operation is still running.
                let shown = format!("{op:?}");
                let mut running = std::pin::pin!(self.op(op));
                let mut waited = 0;
                let ran = loop {
                    if let Ok(ran) = tokio::time::timeout(STALL_REPORT, running.as_mut()).await {
                        break ran;
                    }
                    waited += STALL_REPORT.as_secs();
                    eprintln!(
                        "sdk-call-interp: `{}` step `{}` still running after {waited} s: {shown}",
                        scenario.slug, step.text
                    );
                };
                let produced = ran.map_err(|text| Failure {
                    step: step.text.clone(),
                    text,
                })?;
                if let Some((id, out)) = produced {
                    let mut json = serde_json::to_value(&out).expect("an outcome serialises");
                    mask_traceparents(&mut json, &mut seen);
                    outcome.insert(id, json);
                }
            }
            steps.push(GoldenStep {
                text: step.text.clone(),
                kind: step.kind,
                ops: step.ops.clone(),
                outcome,
            });
        }
        Ok(Golden {
            schema: GOLDEN_SCHEMA.to_owned(),
            recorded_by: self.backend.name().to_owned(),
            program_sha256: program_sha256.to_owned(),
            fixture_sha256: fixture_sha256.to_owned(),
            feature: feature.to_owned(),
            line: scenario.line,
            title: scenario.title.clone(),
            steps,
        })
    }

    async fn send(&self, op: Value) -> Result<Option<Value>, String> {
        self.fixture.op(&op).await
    }

    /// Cancels the task of the spawned op `of`.
    fn abort(&self, of: &str) -> Result<(), String> {
        let (_, task) = self
            .spawned
            .get(of)
            .ok_or_else(|| format!("`{of}` was never spawned"))?;
        eprintln!(
            "sdk-call-interp: aborting spawned op `{of}`, finished={}",
            task.is_finished()
        );
        task.abort();
        Ok(())
    }

    /// Waits for the spawned op `of` to end and records its outcome under `id`.
    async fn join(&mut self, id: &str, of: &str) -> Result<(OpId, Outcome), String> {
        let (inner, task) = self
            .spawned
            .remove(of)
            .ok_or_else(|| format!("`{of}` was never spawned"))?;
        // Cancelling the task drops the call's future, which is how a caller
        // abandons a call in flight.
        let out = match task.await {
            Ok(out) => out,
            Err(e) if e.is_cancelled() => Outcome::Abandoned,
            Err(e) => return Err(format!("the spawned op crashed: {e}")),
        };
        Ok(self.record(&inner, Some(&id.to_owned()), out))
    }

    async fn op(&mut self, op: &Op) -> Result<Option<(OpId, Outcome)>, String> {
        match op {
            Op::Fixture { json } => self.send(json.clone()).await.map(|_| None),
            Op::GateHold { nth } => self
                .send(json!({"op": "hold", "nth": nth}))
                .await
                .map(|_| None),
            Op::GateAwaitHeld => self.send(json!({"op": "await_held"})).await.map(|_| None),
            Op::GateRelease => self.send(json!({"op": "release"})).await.map(|_| None),
            Op::GateSettle { quiet_ms } => self
                .send(json!({"op": "settle", "quiet_ms": quiet_ms}))
                .await
                .map(|_| None),
            Op::Wait { ms } => {
                tokio::time::sleep(std::time::Duration::from_millis(*ms)).await;
                Ok(None)
            }
            Op::Spawn { id, run } => Ok(Some(self.spawn(id, run))),
            Op::CallUntilRefused {
                id,
                sdk,
                client,
                method,
                args,
                max,
            } => {
                let call = Op::Call {
                    id: id.clone(),
                    sdk: sdk.clone(),
                    client: *client,
                    method: method.clone(),
                    args: args.clone(),
                    trace: None,
                };
                let out = self.until_refused(&call, *max).await;
                Ok(Some(self.record(op, None, out)))
            }
            Op::CallAbort { of } => self.abort(of).map(|()| None),
            Op::Join { id, of } => self.join(id, of).await.map(Some),
            Op::HostCaller { .. } => {
                self.note_caller(op);
                self.unrefused(op).await.map(|()| None)
            }
            Op::ListWithPrefetch { .. }
            | Op::ListResumeAt { .. }
            | Op::ListCancel { .. }
            | Op::Release { .. }
            | Op::HostAnonymous
            | Op::FleetBare
            | Op::HostBare
            | Op::HostSource { .. }
            | Op::HostTrace { .. }
            | Op::HostBaggage { .. }
            | Op::HostTracer { .. }
            | Op::HostForget
            | Op::HostFault { .. } => self.unrefused(op).await.map(|()| None),
            Op::ExpectHost { told, refreshed } => self.host(*told, *refreshed).await.map(|()| None),
            Op::ExpectTracer {
                spans,
                all_ended,
                carried,
            } => self
                .tracer(spans, all_ended.as_deref(), *carried)
                .await
                .map(|()| None),
            Op::ExpectSpansOmit { baggage } => {
                spans_omit(&self.backend.span_texts().await, baggage).map(|()| None)
            }
            Op::ExpectCache {
                client,
                method,
                args,
                holds,
                who,
            } => self
                .cache(*client, method, args, *holds, who.as_ref())
                .await
                .map(|()| None),
            Op::ExpectSurface { member, kind } => {
                self.backend.surface(member, kind).await.map(|()| None)
            }
            other => {
                let resolved = formatted::with_catalog_title(other)?;
                let other = resolved.as_ref().unwrap_or(other);
                if let Some(verdict) = expect::judge(other, &self.state) {
                    verdict.map(|()| None)
                } else {
                    let out = self.backend.run(other).await;
                    self.note_open(other, &out);
                    Ok(Some(self.record(other, None, out)))
                }
            }
        }
    }

    /// Runs `run` on its own task, pending under `id`.
    fn spawn(&mut self, id: &OpId, run: &Op) -> (OpId, Outcome) {
        let (backend, inner) = (Arc::clone(&self.backend), run.clone());
        let task = tokio::spawn({
            let inner = inner.clone();
            async move { backend.run(&inner).await }
        });
        self.spawned.insert(id.clone(), (inner, task));
        (id.clone(), Outcome::Pending)
    }

    /// Keeps the caller `op` signed in on the host; a bearer caller is none.
    fn note_caller(&mut self, op: &Op) {
        if let Op::HostCaller {
            subject,
            org,
            bearer: None,
        } = op
        {
            self.caller = Some(Identity {
                subject: subject.clone(),
                org: org.clone(),
            });
        }
    }

    /// Asks `call` until it is refused, at most `max` times.
    async fn until_refused(&self, call: &Op, max: u32) -> Outcome {
        let mut of = Vec::new();
        for _ in 0..max {
            let out = self.backend.run(call).await;
            let refused = out.refusal().is_some();
            of.push(out);
            if refused {
                break;
            }
        }
        Outcome::Values { of }
    }

    /// Keeps what the SDK `op` opened was opened with.
    fn note_open(&mut self, op: &Op, out: &Outcome) {
        if let (
            Op::Open {
                base,
                default_page_size,
                ..
            },
            Outcome::Opened,
        ) = (op, out)
        {
            self.last_open = Some((*base, *default_page_size));
        }
    }

    /// Opens the SDK `id`; a refusal is an error.
    async fn unrefused_open(
        &self,
        id: &str,
        base: Base,
        default_page_size: Option<u32>,
    ) -> Result<(), String> {
        self.unrefused(&Op::Open {
            id: id.to_owned(),
            base,
            default_page_size,
        })
        .await
    }

    /// Runs an op that keeps no outcome; a refusal is an error.
    async fn unrefused(&self, op: &Op) -> Result<(), String> {
        match self.backend.run(op).await.refusal() {
            Some(refusal) => Err(format!("{op:?} was refused: {refusal:?}")),
            None => Ok(()),
        }
    }

    /// Keeps `out` under the id of `op` (or `id`) and in what the list, watch
    /// or batch it read from delivered.
    fn record(&mut self, op: &Op, id: Option<&OpId>, out: Outcome) -> (OpId, Outcome) {
        let key = id
            .cloned()
            .or_else(|| op.id().map(str::to_owned))
            .unwrap_or_default();
        match (op, &out) {
            (Op::ListNext { of, .. } | Op::ListFirstPage { of, .. }, Outcome::Page { page }) => {
                let d = self.state.delivered.entry(of.clone()).or_default();
                d.items.extend(page.items.clone());
                d.pages.push(page.clone());
            }
            (
                Op::ListNext { of, .. } | Op::ListFirstPage { of, .. } | Op::WatchNext { of, .. },
                Outcome::End,
            ) => {
                self.state.delivered.entry(of.clone()).or_default().over = true;
            }
            (
                Op::ListNext { of, .. } | Op::ListFirstPage { of, .. },
                Outcome::Refused { refusal },
            ) => {
                self.state.delivered.entry(of.clone()).or_default().refusal = Some(refusal.clone());
            }
            (
                Op::Walk { of, .. },
                Outcome::Walk {
                    pages,
                    items,
                    over,
                    refusal,
                    ..
                },
            ) => {
                self.state.delivered.insert(
                    of.clone(),
                    Delivered {
                        pages: pages.clone(),
                        items: items.clone(),
                        over: *over,
                        refusal: refusal.clone(),
                    },
                );
            }
            (Op::WatchCollect { of, .. }, Outcome::Ticks { ticks, refusal, .. }) => {
                self.state.delivered.insert(
                    of.clone(),
                    Delivered {
                        pages: vec![],
                        items: ticks.clone(),
                        // Only a later read that gives nothing proves a watch over.
                        over: false,
                        refusal: refusal.clone(),
                    },
                );
            }
            (Op::WatchNext { of, .. }, Outcome::Static { value }) => {
                self.state
                    .delivered
                    .entry(of.clone())
                    .or_default()
                    .items
                    .push(value.clone());
            }
            _ => {}
        }
        self.state.outcomes.insert(key.clone(), out.clone());
        (key, out)
    }

    async fn host(&self, told: Option<u64>, refreshed: Option<u64>) -> Result<(), String> {
        let seen = self.backend.host_seen().await;
        if let Some(told) = told.filter(|n| *n != seen.told) {
            return Err(format!(
                "the host was told {} time(s), not {told}",
                seen.told
            ));
        }
        match refreshed.filter(|n| *n != seen.refreshed) {
            Some(n) => Err(format!(
                "the credential source refreshed {} time(s), not {n}; {}",
                seen.refreshed,
                self.credential_trace().await
            )),
            None => Ok(()),
        }
    }

    /// The authorizations the server saw, in order, and each ask of the
    /// credential source with what it answered.
    async fn credential_trace(&self) -> String {
        let requests = self.send(json!({"op": "seen"})).await;
        let bearers: Vec<&str> = match &requests {
            Ok(Some(Value::Array(seen))) => seen
                .iter()
                .filter_map(|request| request["authorization"].as_str())
                .collect(),
            _ => Vec::new(),
        };
        let asks = self.backend.host_asks().await;
        format!("the server saw the bearers {bearers:?}; the credential source was asked {asks:?}")
    }

    fn traceparent_of(&self, id: &str) -> Result<Option<String>, String> {
        match self.state.outcomes.get(id) {
            Some(Outcome::Span { traceparent }) => Ok(traceparent.clone()),
            other => Err(format!("`{id}` is not a span: {other:?}")),
        }
    }

    async fn tracer(
        &self,
        wants: &[SpanExpect],
        all_ended: Option<&str>,
        carried: Option<bool>,
    ) -> Result<(), String> {
        let records = self.backend.spans().await;
        for want in wants {
            let found: Vec<&SpanRecord> = records
                .iter()
                .filter(|r| match (&want.span, &want.under) {
                    (Some(id), _) => {
                        self.traceparent_of(id).ok().flatten().as_deref()
                            == Some(r.traceparent.as_str())
                    }
                    (None, Some(id)) => {
                        r.name == want.name && self.traceparent_of(id).ok().flatten() == r.parent
                    }
                    (None, None) => r.name == want.name,
                })
                .collect();
            if found.len() != want.count {
                return Err(format!(
                    "the tracer recorded {} span(s) `{}`, not {}",
                    found.len(),
                    want.name,
                    want.count
                ));
            }
            if let Some(status) = &want.status {
                if let Some(bad) = found.iter().find(|r| r.status.as_ref() != Some(status)) {
                    return Err(format!(
                        "span `{}` ended with {:?}, not {status}",
                        bad.name, bad.status
                    ));
                }
            }
        }
        if let Some(status) = all_ended {
            let bad = records.iter().find(|r| match &r.status {
                None => true,
                Some(got) => status != "any" && got != status,
            });
            if let Some(bad) = bad {
                return Err(format!(
                    "span `{}` ended with {:?}, not {status}",
                    bad.name, bad.status
                ));
            }
        }
        if carried == Some(true) {
            let seen = self
                .send(json!({"op": "traceparents"}))
                .await?
                .unwrap_or(Value::Null);
            for request in seen.as_array().cloned().unwrap_or_default() {
                let tp = request.as_str().unwrap_or_default();
                if !records
                    .iter()
                    .any(|r| r.status.is_some() && r.traceparent == tp)
                {
                    return Err(format!(
                        "a request carried `{tp}`, which no ended span owns"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Opens a new list of the same call as `who` through a new SDK, walks it,
    /// and asserts the pages came from the cache exactly when `holds`; the
    /// fixture asserts whether a revision was carried. The SDK is new so that
    /// no session of an earlier caller decides what the probe finds, and `who`
    /// signs in even when already the caller, ending a scripted identity change.
    async fn cache(
        &mut self,
        client: api_bones_sdk_testkit::program::Client,
        method: &str,
        args: &Value,
        holds: bool,
        who: Option<&Identity>,
    ) -> Result<(), String> {
        let now = self.caller.clone();
        if let Some(who) = who {
            self.unrefused(&Op::HostCaller {
                subject: who.subject.clone(),
                org: who.org.clone(),
                bearer: None,
            })
            .await?;
        }
        let (base, default_page_size) = self.last_open.ok_or("no SDK is open")?;
        let sdk = "cache.sdk".to_owned();
        self.unrefused_open(&sdk, base, default_page_size).await?;
        self.send(json!({"op": "mark"})).await?;
        let (list, walk) = ("cache.list".to_owned(), "cache.walk".to_owned());
        let open = Op::ListOpen {
            id: list.clone(),
            sdk,
            client,
            method: method.to_owned(),
            args: args.clone(),
            page_size: None,
            prefetch: None,
            trace: None,
        };
        let opened = self.backend.run(&open).await;
        if let Some(refusal) = opened.refusal() {
            return Err(format!("the cache list was refused: {refusal:?}"));
        }
        let walked = Op::Walk {
            id: walk.clone(),
            of: list.clone(),
            by: By::Pages,
            leave_after: None,
            scoped: Scoped::None,
        };
        let out = self.backend.run(&walked).await;
        let refusal = out.refusal().cloned();
        self.record(&walked, None, out);
        if let (Some(who), Some(now)) = (who, now) {
            if *who != now {
                self.unrefused(&Op::HostCaller {
                    subject: now.subject,
                    org: now.org,
                    bearer: None,
                })
                .await?;
            }
        }
        if let Some(refusal) = refusal {
            return Err(format!("the cache walk was refused: {refusal:?}"));
        }
        let verdict = expect::judge(
            &Op::ExpectFromCache {
                of: list,
                is: if holds {
                    api_bones_sdk_testkit::program::Cached::All
                } else {
                    api_bones_sdk_testkit::program::Cached::None
                },
            },
            &self.state,
        );
        verdict.unwrap_or_else(|| Err("no verdict".to_owned()))?;
        self.send(json!({"op": "revision", "carried": holds}))
            .await
            .map(|_| ())
    }
}

/// No span names a key or a value of `baggage`, and there is a span to judge.
fn spans_omit(texts: &[String], baggage: &str) -> Result<(), String> {
    if texts.is_empty() {
        return Err("the tracer started no span".to_owned());
    }
    let recorded = texts.join("\n");
    match baggage
        .split([',', '=', ';'])
        .find(|part| recorded.contains(part))
    {
        Some(part) => Err(format!("{part:?} is in {recorded}")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use api_bones_sdk_testkit::outcome::PageOut;
    use api_bones_sdk_testkit::program::Client;

    /// A call that reached the backend or the fixture.
    #[derive(Debug, PartialEq)]
    enum Call {
        Backend(Box<Op>),
        Fixture(Value),
    }

    type Log = Arc<Mutex<Vec<Call>>>;

    struct Recording(Log);

    #[async_trait]
    impl Backend for Recording {
        fn name(&self) -> &'static str {
            "recording"
        }

        async fn run(&self, op: &Op) -> Outcome {
            self.0
                .lock()
                .unwrap()
                .push(Call::Backend(Box::new(op.clone())));
            match op {
                Op::Walk { .. } => Outcome::Walk {
                    pages: vec![PageOut {
                        items: vec![],
                        has_next: false,
                        from_cache: true,
                        revision: true,
                    }],
                    items: vec![],
                    over: true,
                    refusal: None,
                    elapsed_ms: 0,
                },
                Op::Open { .. } | Op::OpenClient { .. } | Op::ListOpen { .. } => Outcome::Opened,
                Op::WatchCollect { .. } => Outcome::Ticks {
                    ticks: vec![],
                    refusal: None,
                    elapsed_ms: 0,
                },
                Op::WatchNext { .. } => Outcome::End,
                _ => Outcome::Unit,
            }
        }

        async fn host_seen(&self) -> HostSeen {
            HostSeen::default()
        }

        async fn spans(&self) -> Vec<SpanRecord> {
            vec![]
        }

        async fn surface(&self, _member: &str, _kind: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[async_trait]
    impl Fixture for Recording {
        async fn op(&self, op: &Value) -> Result<Option<Value>, String> {
            self.0.lock().unwrap().push(Call::Fixture(op.clone()));
            Ok(None)
        }
    }

    #[tokio::test]
    async fn a_collected_watch_is_over_only_after_a_read_that_gives_nothing() {
        let log = Log::default();
        let mut interp = Interp::new(
            Arc::new(Recording(Arc::clone(&log))),
            Recording(log.clone()),
        );
        let over = Op::ExpectOver {
            of: "watch".to_owned(),
        };
        let collect = Op::WatchCollect {
            id: "ticks".to_owned(),
            of: "watch".to_owned(),
            leave_after: None,
        };
        interp.op(&collect).await.expect("collects");
        assert_eq!(interp.op(&over).await, Err("`watch` gave more".to_owned()));

        let next = Op::WatchNext {
            id: "end".to_owned(),
            of: "watch".to_owned(),
        };
        interp.op(&next).await.expect("reads");
        assert_eq!(interp.op(&over).await, Ok(None));
    }

    #[tokio::test]
    async fn a_cache_probe_signs_in_the_current_caller_again() {
        let log = Log::default();
        let mut interp = Interp::new(
            Arc::new(Recording(Arc::clone(&log))),
            Recording(log.clone()),
        );
        let bob = Identity {
            subject: "bob".to_owned(),
            org: "acme".to_owned(),
        };
        interp.caller = Some(bob.clone());
        interp.last_open = Some((Base::Alt, Some(7)));

        let probe = Op::ExpectCache {
            client: Client::Widgets,
            method: "ListWidgets".to_owned(),
            args: json!({}),
            holds: true,
            who: Some(bob),
        };
        assert_eq!(interp.op(&probe).await, Ok(None));

        let backend = |op| Call::Backend(Box::new(op));
        let expected = [
            backend(Op::HostCaller {
                subject: "bob".to_owned(),
                org: "acme".to_owned(),
                bearer: None,
            }),
            backend(Op::Open {
                id: "cache.sdk".to_owned(),
                base: Base::Alt,
                default_page_size: Some(7),
            }),
            Call::Fixture(json!({"op": "mark"})),
            backend(Op::ListOpen {
                id: "cache.list".to_owned(),
                sdk: "cache.sdk".to_owned(),
                client: Client::Widgets,
                method: "ListWidgets".to_owned(),
                args: json!({}),
                page_size: None,
                prefetch: None,
                trace: None,
            }),
            backend(Op::Walk {
                id: "cache.walk".to_owned(),
                of: "cache.list".to_owned(),
                by: By::Pages,
                leave_after: None,
                scoped: Scoped::None,
            }),
            Call::Fixture(json!({"op": "revision", "carried": true})),
        ];
        assert_eq!(*log.lock().unwrap(), expected);
    }

    #[tokio::test]
    async fn a_backend_that_saw_nothing_holds_a_zero_host_and_an_empty_tracer() {
        let log = Log::default();
        let mut interp = Interp::new(
            Arc::new(Recording(Arc::clone(&log))),
            Recording(log.clone()),
        );
        let host = |told, refreshed| Op::ExpectHost { told, refreshed };
        assert_eq!(interp.op(&host(Some(0), Some(0))).await, Ok(None));
        assert_eq!(
            interp.op(&host(Some(2), None)).await,
            Err("the host was told 0 time(s), not 2".to_owned())
        );
        assert_eq!(
            interp.op(&host(None, Some(1))).await,
            Err(
                "the credential source refreshed 0 time(s), not 1; the server saw the bearers []; \
                 the credential source was asked []"
                    .to_owned()
            )
        );

        let tracer = |name: &str, count| Op::ExpectTracer {
            spans: vec![SpanExpect {
                name: name.to_owned(),
                count,
                status: None,
                under: None,
                span: None,
            }],
            all_ended: Some("ok".to_owned()),
            carried: None,
        };
        assert_eq!(interp.op(&tracer("widgets.get", 0)).await, Ok(None));
        assert_eq!(
            interp.op(&tracer("widgets.get", 1)).await,
            Err("the tracer recorded 0 span(s) `widgets.get`, not 1".to_owned())
        );
        assert_eq!(*log.lock().unwrap(), [Call::Fixture(json!({"op": "seen"}))]);
    }

    #[tokio::test]
    async fn a_surface_expectation_reaches_the_backend_and_is_never_a_fixture_call() {
        let log = Log::default();
        let mut interp = Interp::new(
            Arc::new(Recording(Arc::clone(&log))),
            Recording(log.clone()),
        );
        let ask = Op::ExpectSurface {
            member: "watch".to_owned(),
            kind: "stream".to_owned(),
        };
        assert_eq!(interp.op(&ask).await, Ok(None));
        assert!(log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_run_is_recorded_by_the_name_of_its_backend() {
        let log = Log::default();
        let mut interp = Interp::new(
            Arc::new(Recording(Arc::clone(&log))),
            Recording(log.clone()),
        );
        let scenario = ScenarioProgram {
            slug: "s".to_owned(),
            title: "t".to_owned(),
            line: 3,
            steps: vec![],
        };
        let golden = interp
            .run(&scenario, "feat", "psha", "fsha")
            .await
            .expect("runs");
        assert_eq!(golden.recorded_by, "recording");
        assert_eq!(golden.line, 3);
        assert_eq!(golden.steps, []);
    }
}

#[cfg(test)]
mod scripted_tests {
    use std::sync::Mutex;

    use super::*;
    use api_bones_sdk_testkit::outcome::{PageOut, Refusal};
    use api_bones_sdk_testkit::program::{Client, Kind, StepProgram};

    type Log = Arc<Mutex<Vec<Value>>>;
    type Responder = Box<dyn Fn(&Op) -> Outcome + Send + Sync>;
    type Answerer = Box<dyn Fn(&Value) -> Result<Option<Value>, String> + Send + Sync>;

    /// A backend that answers each op by a function and keeps what it was asked.
    struct Scripted {
        respond: Responder,
        seen: HostSeen,
        asks: Vec<String>,
        spans: Vec<SpanRecord>,
        surface: Result<(), String>,
        ran: Log,
    }

    #[async_trait]
    impl Backend for Scripted {
        fn name(&self) -> &'static str {
            "scripted"
        }

        async fn run(&self, op: &Op) -> Outcome {
            self.ran
                .lock()
                .unwrap()
                .push(serde_json::to_value(op).unwrap());
            (self.respond)(op)
        }

        async fn host_seen(&self) -> HostSeen {
            self.seen
        }

        async fn host_asks(&self) -> Vec<String> {
            self.asks.clone()
        }

        async fn spans(&self) -> Vec<SpanRecord> {
            self.spans.clone()
        }

        async fn surface(&self, _member: &str, _kind: &str) -> Result<(), String> {
            self.surface.clone()
        }
    }

    struct Answers {
        answer: Answerer,
        sent: Log,
    }

    #[async_trait]
    impl Fixture for Answers {
        async fn op(&self, op: &Value) -> Result<Option<Value>, String> {
            self.sent.lock().unwrap().push(op.clone());
            (self.answer)(op)
        }
    }

    fn refusal(code: &str) -> Refusal {
        Refusal {
            class: "call".to_owned(),
            code: code.to_owned(),
            platform: "UNAUTHORIZED".to_owned(),
            connect: "unauthenticated".to_owned(),
            emitter: String::new(),
            page_kind: None,
            delivered_pages: None,
            delivered_items: None,
            violations: Vec::new(),
            retryable: false,
            wait_ms: None,
            message: "no".to_owned(),
            formatted: json!({}),
        }
    }

    fn page(items: &[u64], from_cache: bool) -> PageOut {
        PageOut {
            items: items.iter().map(|n| json!(n)).collect(),
            has_next: false,
            from_cache,
            revision: true,
        }
    }

    struct Rig {
        interp: Interp<Scripted, Answers>,
        ran: Log,
        sent: Log,
    }

    fn rig_with(
        respond: impl Fn(&Op) -> Outcome + Send + Sync + 'static,
        answer: impl Fn(&Value) -> Result<Option<Value>, String> + Send + Sync + 'static,
        tune: impl FnOnce(&mut Scripted),
    ) -> Rig {
        let (ran, sent) = (Log::default(), Log::default());
        let mut backend = Scripted {
            respond: Box::new(respond),
            seen: HostSeen::default(),
            asks: vec![],
            spans: vec![],
            surface: Ok(()),
            ran: Arc::clone(&ran),
        };
        tune(&mut backend);
        let fixture = Answers {
            answer: Box::new(answer),
            sent: Arc::clone(&sent),
        };
        Rig {
            interp: Interp::new(Arc::new(backend), fixture),
            ran,
            sent,
        }
    }

    fn rig(respond: impl Fn(&Op) -> Outcome + Send + Sync + 'static) -> Rig {
        rig_with(respond, QUIET, |_| {})
    }

    /// The answer of a backend asked for nothing.
    fn unit(_: &Op) -> Outcome {
        Outcome::Unit
    }

    /// The answer of a fixture that holds no value.
    const QUIET: fn(&Value) -> Result<Option<Value>, String> = |_| Ok(None);

    fn open(id: &str) -> Op {
        Op::Open {
            id: id.to_owned(),
            base: Base::Server,
            default_page_size: None,
        }
    }

    fn call(id: &str) -> Op {
        Op::Call {
            id: id.to_owned(),
            sdk: "s".to_owned(),
            client: Client::Widgets,
            method: "get_widget".to_owned(),
            args: json!({}),
            trace: None,
        }
    }

    fn span(name: &str, status: Option<&str>, parent: Option<&str>, tp: &str) -> SpanRecord {
        SpanRecord {
            name: name.to_owned(),
            status: status.map(str::to_owned),
            parent: parent.map(str::to_owned),
            traceparent: tp.to_owned(),
        }
    }

    fn want(name: &str, count: usize) -> SpanExpect {
        SpanExpect {
            name: name.to_owned(),
            count,
            status: None,
            under: None,
            span: None,
        }
    }

    const TP: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    #[tokio::test]
    async fn a_run_projects_every_step_into_a_golden_and_masks_traceparents() {
        let mut rig = rig(|op| match op {
            Op::Open { .. } => Outcome::Opened,
            _ => Outcome::Span {
                traceparent: Some(TP.to_owned()),
            },
        });
        let scenario = ScenarioProgram {
            slug: "s".to_owned(),
            title: "A title".to_owned(),
            line: 12,
            steps: vec![
                StepProgram {
                    when_block: None,
                    text: "a server".to_owned(),
                    kind: Kind::Fixture,
                    ops: vec![
                        Op::Fixture {
                            json: json!({"op": "script"}),
                        },
                        Op::GateHold { nth: 2 },
                        Op::GateAwaitHeld,
                        Op::GateRelease,
                        Op::GateSettle { quiet_ms: 5 },
                        Op::Wait { ms: 0 },
                    ],
                },
                StepProgram {
                    when_block: None,
                    text: "an sdk".to_owned(),
                    kind: Kind::Sdk,
                    ops: vec![open("o1"), call("o2")],
                },
            ],
        };
        let golden = rig
            .interp
            .run(&scenario, "feat", "psha", "fsha")
            .await
            .expect("runs");

        assert_eq!(golden.schema, GOLDEN_SCHEMA);
        assert_eq!(golden.recorded_by, "scripted");
        assert_eq!(golden.program_sha256, "psha");
        assert_eq!(golden.fixture_sha256, "fsha");
        assert_eq!(golden.feature, "feat");
        assert_eq!(golden.line, 12);
        assert_eq!(golden.title, "A title");
        assert_eq!(golden.steps[0].text, "a server");
        assert!(golden.steps[0].outcome.is_empty());
        assert_eq!(golden.steps[1].outcome["o1"], json!({"kind": "opened"}));
        assert_eq!(
            golden.steps[1].outcome["o2"],
            json!({"kind": "span", "traceparent": "@tp1"})
        );
        assert_eq!(
            *rig.sent.lock().unwrap(),
            vec![
                json!({"op": "script"}),
                json!({"op": "hold", "nth": 2}),
                json!({"op": "await_held"}),
                json!({"op": "release"}),
                json!({"op": "settle", "quiet_ms": 5}),
            ]
        );
    }

    #[tokio::test]
    async fn a_failing_step_names_its_text_and_stops_the_run() {
        let mut rig = rig(unit);
        let scenario = ScenarioProgram {
            slug: "s".to_owned(),
            title: "t".to_owned(),
            line: 1,
            steps: vec![StepProgram {
                when_block: None,
                text: "the value holds".to_owned(),
                kind: Kind::Sdk,
                ops: vec![Op::ExpectValue {
                    of: "nowhere".to_owned(),
                    fields: json!({}),
                }],
            }],
        };
        let failure = rig.interp.run(&scenario, "f", "p", "x").await.unwrap_err();
        assert_eq!(
            failure,
            Failure {
                step: "the value holds".to_owned(),
                text: "no op gave the outcome `nowhere`".to_owned(),
            }
        );
    }

    #[tokio::test]
    async fn a_spawned_op_is_pending_until_it_is_joined() {
        let mut rig = rig(|_| Outcome::Static { value: json!(7) });
        let spawned = rig
            .interp
            .op(&Op::Spawn {
                id: "p".to_owned(),
                run: Box::new(call("c")),
            })
            .await;
        assert_eq!(spawned, Ok(Some(("p".to_owned(), Outcome::Pending))));

        let joined = rig
            .interp
            .op(&Op::Join {
                id: "j".to_owned(),
                of: "p".to_owned(),
            })
            .await;
        assert_eq!(
            joined,
            Ok(Some(("j".to_owned(), Outcome::Static { value: json!(7) })))
        );
        assert_eq!(
            rig.interp.state.outcomes["j"],
            Outcome::Static { value: json!(7) }
        );

        let again = rig
            .interp
            .op(&Op::Join {
                id: "j2".to_owned(),
                of: "p".to_owned(),
            })
            .await;
        assert_eq!(again, Err("`p` was never spawned".to_owned()));
    }

    #[tokio::test]
    async fn an_aborted_spawned_op_is_joined_as_abandoned() {
        let mut rig = rig(unit);
        let abort = |of: &str| Op::CallAbort { of: of.to_owned() };
        assert_eq!(
            rig.interp.op(&abort("p")).await,
            Err("`p` was never spawned".to_owned())
        );
        rig.interp
            .op(&Op::Spawn {
                id: "p".to_owned(),
                run: Box::new(call("c")),
            })
            .await
            .expect("spawns");
        assert_eq!(rig.interp.op(&abort("p")).await, Ok(None));
        let joined = rig
            .interp
            .op(&Op::Join {
                id: "j".to_owned(),
                of: "p".to_owned(),
            })
            .await;
        assert_eq!(joined, Ok(Some(("j".to_owned(), Outcome::Abandoned))));
    }

    #[tokio::test]
    async fn a_spawned_op_that_panics_fails_its_join() {
        let mut rig = rig(|op| {
            assert!(!matches!(op, Op::Call { .. }), "boom");
            Outcome::Unit
        });
        rig.interp
            .op(&Op::Spawn {
                id: "p".to_owned(),
                run: Box::new(call("c")),
            })
            .await
            .expect("spawns");
        let joined = rig
            .interp
            .op(&Op::Join {
                id: "j".to_owned(),
                of: "p".to_owned(),
            })
            .await;
        assert!(joined.unwrap_err().starts_with("the spawned op crashed: "));
    }

    #[tokio::test]
    async fn a_caller_is_remembered_unless_it_comes_with_a_bearer() {
        let mut rig = rig(unit);
        let caller = |bearer: Option<&str>| Op::HostCaller {
            subject: "bob".to_owned(),
            org: "acme".to_owned(),
            bearer: bearer.map(str::to_owned),
        };
        assert_eq!(rig.interp.op(&caller(Some("tok"))).await, Ok(None));
        assert_eq!(rig.interp.caller, None);
        assert_eq!(rig.interp.op(&caller(None)).await, Ok(None));
        assert_eq!(
            rig.interp.caller,
            Some(Identity {
                subject: "bob".to_owned(),
                org: "acme".to_owned(),
            })
        );
    }

    #[tokio::test]
    async fn a_host_op_the_backend_refuses_fails_the_step() {
        let mut rig = rig(|_| Outcome::Refused {
            refusal: refusal("BAD"),
        });
        let err = rig.interp.op(&Op::HostAnonymous).await.unwrap_err();
        assert!(err.starts_with("HostAnonymous was refused: "), "{err}");
        assert!(err.contains("BAD"));
    }

    #[tokio::test]
    async fn host_and_list_control_ops_are_handed_to_the_backend_and_keep_no_outcome() {
        let mut rig = rig(unit);
        let ops = [
            Op::ListWithPrefetch {
                of: "l".to_owned(),
                pages: 2,
            },
            Op::ListCancel { of: "l".to_owned() },
            Op::Release { gc: true },
            Op::HostAnonymous,
            Op::FleetBare,
            Op::HostBare,
            Op::HostSource {
                mode: api_bones_sdk_testkit::program::SourceMode::Rejects,
            },
            Op::HostTrace {
                trace: "t".to_owned(),
                span: "s".to_owned(),
            },
            Op::HostTracer { records: false },
            Op::HostForget,
            Op::HostFault {
                hook: "h".to_owned(),
                form: api_bones_sdk_testkit::program::FaultForm::Channel,
            },
        ];
        for op in &ops {
            assert_eq!(rig.interp.op(op).await, Ok(None), "{op:?}");
        }
        let names: Vec<String> = rig
            .ran
            .lock()
            .unwrap()
            .iter()
            .map(|v| v["op"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "list.with_prefetch",
                "list.cancel",
                "release",
                "host.anonymous",
                "fleet.bare",
                "host.bare",
                "host.source",
                "host.trace",
                "host.tracer",
                "host.forget",
                "host.fault",
            ]
        );
    }

    #[tokio::test]
    async fn a_remembered_widget_is_run_by_the_backend_and_kept_under_its_id() {
        let mut rig = rig(|op| match op {
            Op::HostRemember { .. } => Outcome::Refused {
                refusal: refusal("HOST_CAPABILITY_UNAVAILABLE"),
            },
            _ => Outcome::Unit,
        });
        let remember = Op::HostRemember {
            id: "r".to_owned(),
            sdk: "s".to_owned(),
            widget: "w1".to_owned(),
        };
        let (id, out) = rig.interp.op(&remember).await.unwrap().expect("an outcome");
        assert_eq!(id, "r");
        assert_eq!(
            out.refusal().expect("a refusal").code,
            "HOST_CAPABILITY_UNAVAILABLE"
        );
        let ran = rig.ran.lock().unwrap();
        assert_eq!(ran.len(), 1);
        assert_eq!(ran[0]["op"], "host.remember");
    }

    #[tokio::test]
    async fn a_surface_expectation_is_the_backends_to_answer() {
        let ask = Op::ExpectSurface {
            member: "watch".to_owned(),
            kind: "stream".to_owned(),
        };
        let mut ok = rig(unit);
        assert_eq!(ok.interp.op(&ask).await, Ok(None));
        let mut red = rig_with(unit, QUIET, |b| {
            b.surface = Err("`watch` has no member".to_owned());
        });
        assert_eq!(
            red.interp.op(&ask).await,
            Err("`watch` has no member".to_owned())
        );
    }

    #[tokio::test]
    async fn the_host_counters_are_judged_one_by_one() {
        let seen = HostSeen {
            told: 2,
            refreshed: 1,
        };
        let mut rig = rig_with(unit, QUIET, move |b| b.seen = seen);
        let host = |told, refreshed| Op::ExpectHost { told, refreshed };
        assert_eq!(rig.interp.op(&host(Some(2), Some(1))).await, Ok(None));
        assert_eq!(rig.interp.op(&host(None, None)).await, Ok(None));
        assert_eq!(
            rig.interp.op(&host(Some(3), None)).await,
            Err("the host was told 2 time(s), not 3".to_owned())
        );
        assert_eq!(
            rig.interp.op(&host(Some(2), Some(4))).await,
            Err(
                "the credential source refreshed 1 time(s), not 4; the server saw the bearers []; \
                 the credential source was asked []"
                    .to_owned()
            )
        );
    }

    #[tokio::test]
    async fn a_refresh_count_that_differs_lists_the_bearers_the_server_saw_and_each_ask() {
        let answer = |op: &Value| match op["op"].as_str() {
            Some("seen") => Ok(Some(json!([
                {"authorization": "Bearer bones:ada:acme"},
                {"authorization": ""},
                {"authorization": "Bearer refreshed"},
            ]))),
            _ => Ok(None),
        };
        let mut rig = rig_with(unit, answer, |b| {
            b.seen = HostSeen {
                told: 0,
                refreshed: 2,
            };
            b.asks = vec![
                "refresh=false bearer=\"Bearer bones:ada:acme\" asked=0ms answered=0ms".to_owned(),
                "refresh=true bearer=\"Bearer refreshed\" asked=0ms answered=51ms".to_owned(),
            ];
        });
        let host = Op::ExpectHost {
            told: None,
            refreshed: Some(1),
        };
        let Err(text) = rig.interp.op(&host).await else {
            panic!("the count differs");
        };
        assert!(
            text.starts_with("the credential source refreshed 2 time(s), not 1; "),
            "{text}"
        );
        assert!(
            text.contains(
                r#"the server saw the bearers ["Bearer bones:ada:acme", "", "Bearer refreshed"]"#
            ),
            "{text}"
        );
        assert!(
            text.contains(r#"refresh=true bearer=\"Bearer refreshed\" asked=0ms answered=51ms"#),
            "{text}"
        );
        assert_eq!(
            rig.interp
                .op(&Op::ExpectHost {
                    told: None,
                    refreshed: Some(2)
                })
                .await,
            Ok(None)
        );
    }

    #[tokio::test]
    async fn an_open_that_succeeds_is_remembered_and_one_that_is_refused_is_not() {
        let mut rig = rig(|op| match op {
            Op::Open { id, .. } if id == "bad" => Outcome::Refused {
                refusal: refusal("VALIDATION_FAILED"),
            },
            _ => Outcome::Opened,
        });
        let opened = Op::Open {
            id: "good".to_owned(),
            base: Base::Alt,
            default_page_size: Some(3),
        };
        rig.interp.op(&opened).await.expect("opens");
        assert_eq!(rig.interp.last_open, Some((Base::Alt, Some(3))));

        let bad = Op::Open {
            id: "bad".to_owned(),
            base: Base::None,
            default_page_size: None,
        };
        let out = rig.interp.op(&bad).await.expect("a refusal is an outcome");
        assert!(matches!(out, Some((id, Outcome::Refused { .. })) if id == "bad"));
        assert_eq!(rig.interp.last_open, Some((Base::Alt, Some(3))));
    }

    fn list_next(of: &str) -> Op {
        Op::ListNext {
            id: "n".to_owned(),
            of: of.to_owned(),
        }
    }

    #[tokio::test]
    async fn what_a_list_delivers_is_kept_by_page_item_end_and_refusal() {
        let mut rig = rig(unit);
        let first = Outcome::Page {
            page: page(&[1, 2], true),
        };
        rig.interp.record(&list_next("l"), None, first);
        rig.interp.record(
            &Op::ListFirstPage {
                id: "f".to_owned(),
                of: "l".to_owned(),
            },
            None,
            Outcome::Page {
                page: page(&[3], false),
            },
        );
        let d = &rig.interp.state.delivered["l"];
        assert_eq!(d.items, vec![json!(1), json!(2), json!(3)]);
        assert_eq!(d.pages.len(), 2);
        assert!(!d.over);

        rig.interp.record(&list_next("l"), None, Outcome::End);
        assert!(rig.interp.state.delivered["l"].over);

        rig.interp.record(
            &list_next("m"),
            None,
            Outcome::Refused {
                refusal: refusal("CURSOR"),
            },
        );
        assert_eq!(
            rig.interp.state.delivered["m"].refusal,
            Some(refusal("CURSOR"))
        );
        let kept: Vec<&str> = rig
            .interp
            .state
            .outcomes
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(kept, ["f", "n"], "keyed by the op ids");
    }

    #[tokio::test]
    async fn a_walk_replaces_what_its_list_delivered() {
        let mut rig = rig(unit);
        let walk = Op::Walk {
            id: "w".to_owned(),
            of: "l".to_owned(),
            by: By::Items,
            leave_after: None,
            scoped: Scoped::None,
        };
        let (key, _) = rig.interp.record(
            &walk,
            None,
            Outcome::Walk {
                pages: vec![page(&[5], true)],
                items: vec![json!(5)],
                over: true,
                refusal: Some(refusal("STOP")),
                elapsed_ms: 1,
            },
        );
        assert_eq!(key, "w");
        let d = &rig.interp.state.delivered["l"];
        assert_eq!(d.items, vec![json!(5)]);
        assert!(d.over);
        assert_eq!(d.refusal, Some(refusal("STOP")));
    }

    #[tokio::test]
    async fn watch_ticks_are_kept_and_a_tick_read_adds_to_them() {
        let mut rig = rig(unit);
        let collect = Op::WatchCollect {
            id: "t".to_owned(),
            of: "w".to_owned(),
            leave_after: Some(2),
        };
        rig.interp.record(
            &collect,
            None,
            Outcome::Ticks {
                ticks: vec![json!("a")],
                refusal: None,
                elapsed_ms: 0,
            },
        );
        let next = Op::WatchNext {
            id: "x".to_owned(),
            of: "w".to_owned(),
        };
        rig.interp
            .record(&next, None, Outcome::Static { value: json!("b") });
        let d = &rig.interp.state.delivered["w"];
        assert_eq!(d.items, vec![json!("a"), json!("b")]);
        assert!(!d.over);
        rig.interp.record(&next, None, Outcome::End);
        assert!(rig.interp.state.delivered["w"].over);
    }

    #[tokio::test]
    async fn a_joined_outcome_is_kept_under_the_join_id() {
        let mut rig = rig(unit);
        let (key, out) = rig
            .interp
            .record(&call("c"), Some(&"j".to_owned()), Outcome::Unit);
        assert_eq!((key.as_str(), out), ("j", Outcome::Unit));
        let (key, _) = rig.interp.record(&Op::HostForget, None, Outcome::Unit);
        assert_eq!(key, "", "an op without an id is kept under no name");
    }

    async fn tracer(
        rig: &Rig,
        wants: &[SpanExpect],
        ended: Option<&str>,
        carried: Option<bool>,
    ) -> Result<(), String> {
        rig.interp.tracer(wants, ended, carried).await
    }

    #[tokio::test]
    async fn the_tracer_counts_spans_by_name() {
        let rig = rig_with(unit, QUIET, |b| {
            b.spans = vec![span("call", Some("ok"), None, "tp1")];
        });
        assert_eq!(tracer(&rig, &[want("call", 1)], None, None).await, Ok(()));
        assert_eq!(
            tracer(&rig, &[want("list", 1)], None, None).await,
            Err("the tracer recorded 0 span(s) `list`, not 1".to_owned())
        );
    }

    #[tokio::test]
    async fn the_tracer_judges_the_status_each_span_ended_with() {
        let rig = rig_with(unit, QUIET, |b| {
            b.spans = vec![span("call", Some("error"), None, "tp1")];
        });
        let mut line = want("call", 1);
        line.status = Some("error".to_owned());
        assert_eq!(tracer(&rig, &[line.clone()], None, None).await, Ok(()));
        line.status = Some("ok".to_owned());
        assert_eq!(
            tracer(&rig, &[line], None, None).await,
            Err("span `call` ended with Some(\"error\"), not ok".to_owned())
        );
    }

    #[tokio::test]
    async fn the_tracer_finds_a_span_by_the_outcome_that_exposes_it_or_by_its_parent() {
        let mut rig = rig_with(unit, QUIET, |b| {
            b.spans = vec![
                span("list", Some("ok"), None, "tp-parent"),
                span("page", Some("ok"), Some("tp-parent"), "tp-child"),
            ];
        });
        rig.interp.state.outcomes.insert(
            "p".to_owned(),
            Outcome::Span {
                traceparent: Some("tp-parent".to_owned()),
            },
        );
        let mut exact = want("ignored", 1);
        exact.span = Some("p".to_owned());
        assert_eq!(tracer(&rig, &[exact], None, None).await, Ok(()));

        let mut under = want("page", 1);
        under.under = Some("p".to_owned());
        assert_eq!(tracer(&rig, &[under], None, None).await, Ok(()));

        let mut orphan = want("page", 1);
        orphan.under = Some("not-a-span".to_owned());
        assert_eq!(
            tracer(&rig, &[orphan], None, None).await,
            Err("the tracer recorded 0 span(s) `page`, not 1".to_owned())
        );
        assert_eq!(
            rig.interp.traceparent_of("not-a-span"),
            Err("`not-a-span` is not a span: None".to_owned())
        );
        assert_eq!(
            rig.interp.traceparent_of("p"),
            Ok(Some("tp-parent".to_owned()))
        );
    }

    #[tokio::test]
    async fn every_span_must_have_ended_with_the_status_asked() {
        let ended = rig_with(unit, QUIET, |b| {
            b.spans = vec![span("call", Some("ok"), None, "tp1")];
        });
        assert_eq!(tracer(&ended, &[], Some("ok"), None).await, Ok(()));
        assert_eq!(tracer(&ended, &[], Some("any"), None).await, Ok(()));
        assert_eq!(
            tracer(&ended, &[], Some("error"), None).await,
            Err("span `call` ended with Some(\"ok\"), not error".to_owned())
        );

        let running = rig_with(unit, QUIET, |b| {
            b.spans = vec![span("call", None, None, "tp1")];
        });
        for status in ["ok", "any"] {
            assert_eq!(
                tracer(&running, &[], Some(status), None).await,
                Err(format!("span `call` ended with None, not {status}"))
            );
        }
    }

    #[tokio::test]
    async fn every_request_must_carry_the_traceparent_of_an_ended_span() {
        let answer = |sent: &'static str| {
            move |op: &Value| {
                assert_eq!(*op, json!({"op": "traceparents"}));
                Ok(Some(json!([sent])))
            }
        };
        let owned = rig_with(unit, answer("tp1"), |b| {
            b.spans = vec![span("call", Some("ok"), None, "tp1")];
        });
        assert_eq!(tracer(&owned, &[], None, Some(true)).await, Ok(()));

        let stranger = rig_with(unit, answer("tpX"), |b| {
            b.spans = vec![span("call", Some("ok"), None, "tp1")];
        });
        assert_eq!(
            tracer(&stranger, &[], None, Some(true)).await,
            Err("a request carried `tpX`, which no ended span owns".to_owned())
        );

        let running = rig_with(unit, answer("tp1"), |b| {
            b.spans = vec![span("call", None, None, "tp1")];
        });
        assert_eq!(
            tracer(&running, &[], None, Some(true)).await,
            Err("a request carried `tp1`, which no ended span owns".to_owned())
        );

        let silent = rig(unit);
        assert_eq!(tracer(&silent, &[], None, Some(true)).await, Ok(()));
        assert_eq!(silent.sent.lock().unwrap().len(), 1);
        assert_eq!(tracer(&silent, &[], None, Some(false)).await, Ok(()));
        assert_eq!(silent.sent.lock().unwrap().len(), 1, "false asks nothing");
    }

    #[tokio::test]
    async fn the_tracer_expectation_op_reads_its_three_parts() {
        let mut rig = rig_with(
            unit,
            |_| Ok(Some(json!([]))),
            |b| b.spans = vec![span("call", Some("ok"), None, "tp1")],
        );
        let ok = Op::ExpectTracer {
            spans: vec![want("call", 1)],
            all_ended: Some("ok".to_owned()),
            carried: Some(true),
        };
        assert_eq!(rig.interp.op(&ok).await, Ok(None));
        let red = Op::ExpectTracer {
            spans: vec![want("call", 2)],
            all_ended: None,
            carried: None,
        };
        assert!(rig.interp.op(&red).await.is_err());
    }

    fn cache_probe(holds: bool, who: Option<Identity>) -> Op {
        Op::ExpectCache {
            client: Client::Widgets,
            method: "list_widgets".to_owned(),
            args: json!({}),
            holds,
            who,
        }
    }

    fn walked(from_cache: bool) -> Outcome {
        Outcome::Walk {
            pages: vec![page(&[1], from_cache)],
            items: vec![json!(1)],
            over: true,
            refusal: None,
            elapsed_ms: 0,
        }
    }

    #[tokio::test]
    async fn a_cache_probe_needs_an_open_sdk() {
        let mut rig = rig(|_| Outcome::Opened);
        assert_eq!(
            rig.interp.op(&cache_probe(true, None)).await,
            Err("no SDK is open".to_owned())
        );
    }

    #[tokio::test]
    async fn a_cache_probe_whose_page_origin_matches_holds_and_one_that_does_not_is_red() {
        let mut rig = rig(|op| match op {
            Op::Walk { .. } => walked(true),
            _ => Outcome::Opened,
        });
        rig.interp.last_open = Some((Base::Server, None));
        assert_eq!(rig.interp.op(&cache_probe(true, None)).await, Ok(None));
        assert_eq!(
            rig.sent.lock().unwrap().last(),
            Some(&json!({"op": "revision", "carried": true}))
        );
        assert_eq!(
            rig.interp.op(&cache_probe(false, None)).await,
            Err("fromCache per page: [true]".to_owned())
        );
    }

    #[tokio::test]
    async fn a_cache_probe_refused_at_any_stage_names_the_stage() {
        for (refused, starts) in [
            ("Open", "Open {"),
            ("ListOpen", "the cache list was refused: "),
            ("Walk", "the cache walk was refused: "),
        ] {
            let mut rig = rig(move |op| {
                let name = format!("{op:?}");
                if name.starts_with(refused) {
                    Outcome::Refused {
                        refusal: refusal("NO"),
                    }
                } else if matches!(op, Op::Walk { .. }) {
                    walked(true)
                } else {
                    Outcome::Opened
                }
            });
            rig.interp.last_open = Some((Base::Server, None));
            let err = rig.interp.op(&cache_probe(true, None)).await.unwrap_err();
            assert!(err.starts_with(starts), "{refused}: {err}");
        }
    }

    #[tokio::test]
    async fn a_refused_cache_walk_still_gives_the_caller_back_its_identity() {
        let mut rig = rig(|op| match op {
            Op::Walk { .. } => Outcome::Refused {
                refusal: refusal("NO"),
            },
            _ => Outcome::Opened,
        });
        rig.interp.last_open = Some((Base::Server, None));
        let bob = Identity {
            subject: "bob".to_owned(),
            org: "acme".to_owned(),
        };
        let alice = Identity {
            subject: "alice".to_owned(),
            org: "acme".to_owned(),
        };
        rig.interp.caller = Some(bob);
        let err = rig
            .interp
            .op(&cache_probe(true, Some(alice)))
            .await
            .unwrap_err();
        assert!(err.starts_with("the cache walk was refused: "));
        let ran = rig.ran.lock().unwrap();
        let callers: Vec<&str> = ran
            .iter()
            .filter(|op| op["op"] == "host.caller")
            .map(|op| op["subject"].as_str().unwrap())
            .collect();
        assert_eq!(callers, ["alice", "bob"]);
    }

    #[tokio::test]
    async fn a_failed_fixture_op_ends_the_step_with_the_fixtures_text() {
        let mut rig = rig_with(unit, |_| Err("no such op".to_owned()), |_| {});
        assert_eq!(
            rig.interp.op(&Op::GateRelease).await,
            Err("no such op".to_owned())
        );
        assert_eq!(
            rig.interp.op(&Op::Fixture { json: json!({}) }).await,
            Err("no such op".to_owned())
        );
    }

    #[tokio::test]
    async fn an_expectation_over_outcomes_is_judged_without_reaching_the_backend() {
        let mut rig = rig(unit);
        rig.interp
            .state
            .outcomes
            .insert("o".to_owned(), Outcome::Static { value: json!(1) });
        let ok = Op::ExpectStatic {
            of: "o".to_owned(),
            eq: json!(1),
        };
        assert_eq!(rig.interp.op(&ok).await, Ok(None));
        assert!(rig.ran.lock().unwrap().is_empty());
    }
}

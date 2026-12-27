// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_read_coalescing.feature`.
//!
//! The server is a real connectrpc server on loopback. It counts the requests
//! that reach it, holds each one until the scenario opens the gate, and notes
//! every request whose handler was dropped before it answered: the request the
//! client cancelled on the wire. The client is the Rust Layer 2 of the test
//! service, so each read goes through the call helper that shares it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones_batch::{Credential, CredentialAsk, CredentialFuture, CredentialSource, Identity};
use api_bones_contract_rust::{
    GetWidgetRequest, GetWidgetResponse, UpdateWidgetPartsRequest, UpdateWidgetPartsResponse,
    Widget, WidgetsService, WidgetsServiceExt,
};
use api_bones_sdk::call::CallEnv;
use api_bones_test_service_l2::WidgetsClient;
use brefwiz_cucumber_steps::{Probe, eventually};
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use cucumber::{given, then, when};

use super::support::{serve_loopback, unserved_widget_methods};
use crate::world::{ReadCall, ReadCoalescingWorld, ReadServer};

/// The caller a step names no one for.
const DEFAULT_CALLER: &str = "ada";

/// The longest a step waits for a request to arrive or an answer to come.
const PATIENCE: Duration = Duration::from_secs(10);

/// The time a read started while an identical read is on the wire is given to
/// join it, before the answer is let out. The call helper's table of reads in
/// flight cannot be observed from outside, and a joiner that has not arrived
/// when the answer settles starts a flight of its own. The request the server
/// is sent is never waited for by time: `arrived` and `finished` do that.
const JOIN: Duration = Duration::from_millis(250);

tokio::task_local! {
    /// The person a call started on a task of its own speaks for, whoever the
    /// world names after it started.
    static SPEAKER: String;
}

/// A credential source that speaks for the person its task speaks for, else
/// the one the world names, read when a call asks, so one env, and so one
/// table of reads in flight, serves every person.
struct Person(Arc<Mutex<String>>);

impl CredentialSource for Person {
    fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
        let named = SPEAKER.try_with(Clone::clone).unwrap_or_else(|_| {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        });
        let subject = if named.is_empty() {
            DEFAULT_CALLER.to_owned()
        } else {
            named
        };
        let token = format!("{subject}-{}", std::process::id());
        let bearer = ["Bearer", token.as_str()].join(" ");
        Box::pin(std::future::ready(Ok(Credential {
            identity: Identity {
                subject,
                org: "acme".to_owned(),
            },
            headers: vec![("authorization".to_owned(), bearer.into_bytes())],
        })))
    }
}

/// Counts a request as abandoned when its handler ends before it answered.
struct Waiting<'a> {
    abandoned: &'a AtomicUsize,
    answered: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.abandoned.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl ReadServer {
    /// Counts the request, then holds it until the gate is open.
    async fn hold(&self) -> Waiting<'_> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let mut waiting = Waiting {
            abandoned: &self.abandoned,
            answered: false,
        };
        let mut gate = self.gate.subscribe();
        let _open = gate.wait_for(|open| *open).await;
        waiting.answered = true;
        waiting
    }

    fn refuses(&self, id: &str) -> bool {
        self.missing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(id)
    }
}

/// The server of the scenarios: it holds every request it is sent.
#[derive(Clone)]
struct HoldingServer(ReadServer);

impl WidgetsService for HoldingServer {
    async fn get_widget<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, GetWidgetRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<GetWidgetResponse> + Send + use<'a>> {
        let asked = request.to_owned_message();
        let _answered = self.0.hold().await;
        if self.0.refuses(&asked.id) {
            return Err(ConnectError::not_found(format!("no widget {}", asked.id)));
        }
        let throttled = self
            .0
            .throttled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&asked.id)
            .copied();
        if let Some(seconds) = throttled {
            let mut headers = http::HeaderMap::new();
            headers.insert("retry-after", http::HeaderValue::from(seconds));
            return Err(ConnectError::resource_exhausted("slow down").with_headers(headers));
        }
        Response::ok(GetWidgetResponse {
            widget: buffa::MessageField::some(Widget {
                id: asked.id.clone(),
                name: format!("widget {}", asked.id),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    async fn update_widget_parts<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, UpdateWidgetPartsRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<UpdateWidgetPartsResponse> + Send + use<'a>> {
        if self.0.writes_refused.load(Ordering::SeqCst) {
            self.0.requests.fetch_add(1, Ordering::SeqCst);
            return Err(ConnectError::failed_precondition("the write is refused"));
        }
        let _answered = if self.0.writes_answer_at_once.load(Ordering::SeqCst) {
            self.0.requests.fetch_add(1, Ordering::SeqCst);
            None
        } else {
            Some(self.0.hold().await)
        };
        Response::ok(UpdateWidgetPartsResponse::default())
    }

    unserved_widget_methods!(@method batch_get_widgets, BatchGetWidgetsRequest, BatchGetWidgetsResponse, "the holding server serves only the methods under test");
    unserved_widget_methods!(@method describe_widget, DescribeWidgetRequest, DescribeWidgetResponse, "the holding server serves only the methods under test");
    unserved_widget_methods!(@method batch_describe_widgets, BatchDescribeWidgetsRequest, BatchDescribeWidgetsResponse, "the holding server serves only the methods under test");
    unserved_widget_methods!(@method list_widget_parts, ListWidgetPartsRequest, ListWidgetPartsResponse, "the holding server serves only the methods under test");
    unserved_widget_methods!(@method list_widget_parts_idempotent, ListWidgetPartsIdempotentRequest, ListWidgetPartsIdempotentResponse, "the holding server serves only the methods under test");
    unserved_widget_methods!(@method list_widget_parts_unspecified, ListWidgetPartsUnspecifiedRequest, ListWidgetPartsUnspecifiedResponse, "the holding server serves only the methods under test");
    unserved_widget_methods!(@method batch_list_widget_parts, BatchListWidgetPartsRequest, BatchListWidgetPartsResponse, "the holding server serves only the methods under test");
}

/// Serves the holding server on loopback and opens a client of it under `env`.
async fn open_client(world: &mut ReadCoalescingWorld, env: CallEnv) {
    let router =
        WidgetsServiceExt::register(Arc::new(HoldingServer(world.server.clone())), Router::new());
    let (serving, address) = serve_loopback(router).await;
    world.serving = Some(serving);
    world.client = Some(
        WidgetsClient::new(&format!("http://{address}"), env).expect("a loopback server opens"),
    );
}

fn client_of(world: &ReadCoalescingWorld) -> WidgetsClient {
    world.client.clone().expect("no client given")
}

/// Waits until the server has been sent `count` requests.
async fn arrived(world: &ReadCoalescingWorld, count: usize) {
    let server = &world.server;
    let requests = Arc::clone(&server.requests);
    eventually(PATIENCE, move || {
        let seen = requests.load(Ordering::SeqCst);
        async move {
            if seen >= count {
                Probe::Done(())
            } else {
                Probe::Pending(format!("{seen} of {count} requests arrived"))
            }
        }
    })
    .await
    .unwrap_or_else(|unsettled| panic!("{unsettled}"));
}

/// Waits until every read and write started has ended: answered, failed or
/// cancelled.
async fn finished(world: &ReadCoalescingWorld) {
    let writes = &world.writes;
    let ended: Vec<_> = world
        .reads
        .iter()
        .map(|read| read.task.abort_handle())
        .chain(writes.iter().map(tokio::task::JoinHandle::abort_handle))
        .collect();
    eventually(PATIENCE, move || {
        let running = ended.iter().filter(|call| !call.is_finished()).count();
        async move {
            if running == 0 {
                Probe::Done(())
            } else {
                Probe::Pending(format!("{running} calls still running"))
            }
        }
    })
    .await
    .unwrap_or_else(|unsettled| panic!("{unsettled}"));
}

/// Names the person the next call is made as.
fn speak_as(world: &ReadCoalescingWorld, caller: &str) {
    caller.clone_into(
        &mut world
            .caller
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
}

/// Starts a read of widget `id` as `caller` on a task of its own: the read
/// that is already on the wire when a scenario's own call starts.
async fn start_read(world: &mut ReadCoalescingWorld, caller: &str, id: String) {
    speak_as(world, caller);
    let client = client_of(world);
    let asked = id.clone();
    let speaker = caller.to_owned();
    let task = tokio::spawn(SPEAKER.scope(speaker, async move { client.get_widget(asked).await }));
    world.reads.push(ReadCall { id, task });
}

/// Starts a write of widget `id` as the default caller on a task of its own.
fn start_write(world: &mut ReadCoalescingWorld, id: String) {
    speak_as(world, DEFAULT_CALLER);
    let client = client_of(world);
    let task = tokio::spawn(SPEAKER.scope(DEFAULT_CALLER.to_owned(), async move {
        client.write_widget(id).await
    }));
    world.writes.push(task);
}

fn open_gate(world: &ReadCoalescingWorld) {
    world.server.gate.send_replace(true);
}

/// Opens the gate once a call started beside this future has had time to join
/// the call on the wire.
fn release_after_join(world: &ReadCoalescingWorld) -> impl Future<Output = ()> + use<> {
    let server = &world.server;
    let gate = Arc::clone(&server.gate);
    async move {
        tokio::time::sleep(JOIN).await;
        gate.send_replace(true);
    }
}

/// Makes `caller` the one the next call speaks as, and returns the release
/// that opens the server's gate once the call has joined the reads on the wire.
fn join_as(world: &ReadCoalescingWorld, caller: &str) -> impl Future<Output = ()> + use<> {
    speak_as(world, caller);
    release_after_join(world)
}

/// The outcome of a call started on a task of its own, once it has ended.
async fn settled<T>(what: &str, task: &mut tokio::task::JoinHandle<T>) -> T {
    tokio::time::timeout(PATIENCE, task)
        .await
        .unwrap_or_else(|_| panic!("{what} was never answered"))
        .expect("the call task ended")
}

/// Moves the outcomes of the reads and writes started on tasks of their own
/// into the world, ahead of the outcome of the call the step made.
async fn settle_started(world: &mut ReadCoalescingWorld) {
    for read in &mut world.reads {
        let outcome = settled(&format!("the read of {}", read.id), &mut read.task).await;
        world.answers.push((read.id.clone(), outcome));
    }
    for write in &mut world.writes {
        let outcome = settled("the write", write).await;
        world.written.push(outcome);
    }
}

/// The widget a read was answered with, whose id and name are `id`'s own.
fn answered_widget<'a>(
    id: &str,
    outcome: &'a Result<api_bones_test_service_l2::Widget, api_bones_sdk::Error>,
) -> &'a api_bones_test_service_l2::Widget {
    let Ok(widget) = outcome else {
        panic!("the read of {id} failed: {outcome:?}");
    };
    assert_eq!(widget.id, id);
    assert_eq!(widget.name, format!("widget {id}"));
    widget
}

#[given("a client whose server holds its answers")]
async fn given_client(world: &mut ReadCoalescingWorld) {
    open_client(world, CallEnv::new(Person(Arc::clone(&world.caller)))).await;
}

#[given("a client that knows no caller, whose server holds its answers")]
async fn given_anonymous_client(world: &mut ReadCoalescingWorld) {
    open_client(world, CallEnv::anonymous()).await;
}

#[given(expr = "the server will refuse the widget {string} as not found")]
fn given_missing(world: &mut ReadCoalescingWorld, id: String) {
    world
        .server
        .missing
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(id);
}

#[given(expr = "the server will refuse the widget {string} as rate limited for {int} seconds")]
fn given_throttled(world: &mut ReadCoalescingWorld, id: String, seconds: u64) {
    world
        .server
        .throttled
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(id, seconds);
}

#[given(expr = "the caller has a read of the widget {string} on the wire")]
async fn given_read_on_wire(world: &mut ReadCoalescingWorld, id: String) {
    let before = world.server.requests.load(Ordering::SeqCst);
    start_read(world, DEFAULT_CALLER, id).await;
    arrived(world, before + 1).await;
}

#[given(expr = "{string} has a read of the widget {string} on the wire")]
async fn given_person_read_on_wire(world: &mut ReadCoalescingWorld, caller: String, id: String) {
    let before = world.server.requests.load(Ordering::SeqCst);
    start_read(world, &caller, id).await;
    arrived(world, before + 1).await;
}

#[given(expr = "the caller has read the widget {string} and got the answer")]
async fn given_read_answered(world: &mut ReadCoalescingWorld, id: String) {
    speak_as(world, DEFAULT_CALLER);
    let client = client_of(world);
    open_gate(world);
    let answered = client.get_widget(id.clone()).await;
    assert!(answered.is_ok(), "the read of {id} failed: {answered:?}");
    answered_widget(&id, &answered);
    world.server.gate.send_replace(false);
}

#[given(expr = "the caller has a write of the widget {string} on the wire")]
async fn given_write_on_wire(world: &mut ReadCoalescingWorld, id: String) {
    let before = world.server.requests.load(Ordering::SeqCst);
    start_write(world, id);
    arrived(world, before + 1).await;
}

#[given("the reads on the wire were retired")]
fn given_reads_retired(_world: &mut ReadCoalescingWorld) {
    api_bones_sdk::call::retire_reads();
}

#[given(expr = "the caller has written the widget {string} and got the answer")]
async fn given_write_answered(world: &mut ReadCoalescingWorld, id: String) {
    speak_as(world, DEFAULT_CALLER);
    let client = client_of(world);
    world
        .server
        .writes_answer_at_once
        .store(true, Ordering::SeqCst);
    let written = client.write_widget(id.clone()).await;
    assert!(written.is_ok(), "the write of {id} failed: {written:?}");
}

#[given(expr = "the caller has written the widget {string} and been refused")]
async fn given_write_refused(world: &mut ReadCoalescingWorld, id: String) {
    speak_as(world, DEFAULT_CALLER);
    let client = client_of(world);
    world.server.writes_refused.store(true, Ordering::SeqCst);
    let written = client.write_widget(id.clone()).await;
    assert!(written.is_err(), "the write of {id} was not refused");
}

#[given(expr = "the caller has given up on a write of the widget {string}")]
async fn given_write_abandoned(world: &mut ReadCoalescingWorld, id: String) {
    let before = world.server.requests.load(Ordering::SeqCst);
    start_write(world, id);
    arrived(world, before + 1).await;
    let write = world.writes.pop().expect("the write was started");
    write.abort();
    assert!(
        write.await.is_err_and(|ended| ended.is_cancelled()),
        "the write was not abandoned"
    );
    let abandoned = Arc::clone(&world.server.abandoned);
    eventually(PATIENCE, move || {
        let seen = abandoned.load(Ordering::SeqCst);
        async move {
            if seen == 1 {
                Probe::Done(())
            } else {
                Probe::Pending("the server still holds the write".to_owned())
            }
        }
    })
    .await
    .unwrap_or_else(|unsettled| panic!("{unsettled}"));
    // What the server counts from here on is the reads'.
    world.server.abandoned.store(0, Ordering::SeqCst);
}

#[when(expr = "the caller writes the widget {string} again")]
async fn when_write_again(world: &mut ReadCoalescingWorld, id: String) {
    let release = join_as(world, DEFAULT_CALLER);
    let client = client_of(world);
    let (answer, ()) =
        futures_util::future::join(async { client.write_widget(id).await }, release).await;
    settle_started(world).await;
    world.written.push(answer);
}

#[when(regex = r#"^(?:the caller|"([^"]*)") reads the widget "([^"]*)"(?: again)?$"#)]
async fn when_reads(world: &mut ReadCoalescingWorld, person: String, id: String) {
    let caller = if person.is_empty() {
        DEFAULT_CALLER
    } else {
        person.as_str()
    };
    let release = join_as(world, caller);
    let client = client_of(world);
    let (answer, ()) =
        futures_util::future::join(async { client.get_widget(id.clone()).await }, release).await;
    settle_started(world).await;
    world.answers.push((id, answer));
}

#[when(expr = "the caller reads the widget {string} again and gives up before the answer")]
async fn when_read_and_give_up(world: &mut ReadCoalescingWorld, id: String) {
    speak_as(world, DEFAULT_CALLER);
    let client = client_of(world);
    let outcome = tokio::time::timeout(JOIN, async { client.get_widget(id).await }).await;
    world.given_up.push(outcome);
}

#[when(
    expr = "the caller reads the widget {string} again and every reader gives up before the answer"
)]
async fn when_read_and_all_give_up(world: &mut ReadCoalescingWorld, id: String) {
    speak_as(world, DEFAULT_CALLER);
    let client = client_of(world);
    let outcome = tokio::time::timeout(JOIN, async { client.get_widget(id).await }).await;
    world.given_up.push(outcome);
    for read in &world.reads {
        read.task.abort();
    }
}

#[then(expr = "the server was sent {int} request(s)")]
async fn then_requests(world: &mut ReadCoalescingWorld, count: usize) {
    arrived(world, count).await;
    open_gate(world);
    finished(world).await;
    assert_eq!(world.server.requests.load(Ordering::SeqCst), count);
}

#[then("both reads got the answer, each its own copy")]
async fn then_both_answered(world: &mut ReadCoalescingWorld) {
    assert_eq!(world.answers.len(), 2, "the scenario started two reads");
    let (led_id, led) = world.answers.first().expect("a first");
    let (joined_id, joined) = world.answers.last().expect("a second");
    let first = answered_widget(led_id, led);
    let second = answered_widget(joined_id, joined);
    assert_eq!(first, second);
    assert_ne!(
        first.name.as_ptr(),
        second.name.as_ptr(),
        "the two readers share one copy of the answer"
    );
}

#[then("the read got the answer")]
async fn then_read_answered(world: &mut ReadCoalescingWorld) {
    let (first_id, first_answer) = world.answers.first().expect("no read was started");
    let (last_id, last_answer) = world.answers.last().expect("no read was started");
    let first = answered_widget(first_id, first_answer);
    assert_eq!(
        first.id, *first_id,
        "the first read got another widget's answer"
    );
    let widget = answered_widget(last_id, last_answer);
    assert_eq!(widget.id, *last_id, "the read got another widget's answer");
}

#[then("the write got the answer")]
async fn then_write_answered(world: &mut ReadCoalescingWorld) {
    let first = world.written.first().expect("no write was started");
    let last = world.written.last().expect("no write was started");
    assert!(first.is_ok(), "the write failed: {first:?}");
    assert!(last.is_ok(), "the write failed: {last:?}");
}

#[then("both reads failed as not found, each with its own copy of the error")]
async fn then_both_not_found(world: &mut ReadCoalescingWorld) {
    assert_eq!(world.answers.len(), 2, "the scenario started two reads");
    let (_, led) = world.answers.first().expect("a first");
    let (_, joined) = world.answers.last().expect("a second");
    let (Err(first), Err(second)) = (led, joined) else {
        panic!("a read was answered: {led:?} {joined:?}");
    };
    assert_eq!(first.connect_code.as_wire(), "not_found", "{first:?}");
    assert_eq!(second.connect_code.as_wire(), "not_found", "{second:?}");
    assert!(!first.message.is_empty(), "{first:?}");
    assert_eq!(first, second);
    assert_ne!(
        first.message.as_ptr(),
        second.message.as_ptr(),
        "the two readers share one copy of the error"
    );
}

#[then(
    expr = "both reads failed as rate limited for {int} ms, each with its own copy of the error"
)]
async fn then_both_rate_limited(world: &mut ReadCoalescingWorld, wait_ms: u64) {
    assert_eq!(world.answers.len(), 2, "the scenario started two reads");
    let (Some((_, Err(first))), Some((_, Err(second)))) =
        (world.answers.first(), world.answers.last())
    else {
        panic!("a read was answered: {:?}", world.answers);
    };
    let wait = Some(Duration::from_millis(wait_ms));
    assert_eq!(
        first.connect_code.as_wire(),
        "resource_exhausted",
        "{first:?}"
    );
    assert_eq!(
        second.connect_code.as_wire(),
        "resource_exhausted",
        "{second:?}"
    );
    assert_eq!(first.retry_after(), wait, "{first:?}");
    assert_eq!(second.retry_after(), wait, "{second:?}");
    assert_eq!(first, second);
    assert_ne!(
        first.message.as_ptr(),
        second.message.as_ptr(),
        "the two readers share one copy of the error"
    );
}

#[then("that read was cancelled")]
async fn then_that_cancelled(world: &mut ReadCoalescingWorld) {
    let gave_up = world.given_up.last().expect("no read gave up");
    assert!(gave_up.is_err(), "the read was not cancelled: {gave_up:?}");
}

#[then("the first read was cancelled")]
async fn then_first_cancelled(world: &mut ReadCoalescingWorld) {
    let read = world.reads.first_mut().expect("no first read was kept");
    let joined = tokio::time::timeout(PATIENCE, &mut read.task)
        .await
        .unwrap_or_else(|_| panic!("the read of {} neither finished nor was cancelled", read.id));
    let Err(ended) = joined else {
        panic!("the read of {} was not cancelled: {joined:?}", read.id);
    };
    assert!(
        ended.is_cancelled(),
        "the read of {} ended: {ended}",
        read.id
    );
}

#[then("the request the server was sent was cancelled")]
async fn then_request_cancelled(world: &mut ReadCoalescingWorld) {
    let server = &world.server;
    let abandoned = Arc::clone(&server.abandoned);
    eventually(PATIENCE, move || {
        let seen = abandoned.load(Ordering::SeqCst);
        async move {
            if seen >= 1 {
                Probe::Done(())
            } else {
                Probe::Pending("the server still holds the request".to_owned())
            }
        }
    })
    .await
    .unwrap_or_else(|unsettled| panic!("{unsettled}"));
    assert_eq!(world.server.requests.load(Ordering::SeqCst), 1);
    assert_eq!(world.server.abandoned.load(Ordering::SeqCst), 1);
}

#[then("once the server answers, the first read gets the answer")]
async fn then_first_answered(world: &mut ReadCoalescingWorld) {
    assert_eq!(
        world.server.abandoned.load(Ordering::SeqCst),
        0,
        "the request was cancelled while a reader still waited"
    );
    open_gate(world);
    let read = world.reads.first_mut().expect("no first read was kept");
    let id = read.id.clone();
    // A step that made a read of its own has already settled this one, ahead
    // of its own outcome.
    let outcome = match world.answers.first() {
        Some((_, outcome)) => outcome.clone(),
        None => settled(&format!("the read of {id}"), &mut read.task).await,
    };
    assert!(outcome.is_ok(), "the read of {id} failed: {outcome:?}");
    let widget = answered_widget(&id, &outcome);
    assert_eq!(widget.id, id, "the first read got another widget's answer");
}

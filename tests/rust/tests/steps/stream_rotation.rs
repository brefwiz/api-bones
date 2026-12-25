// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_stream_rotation.feature`.
//!
//! Every scenario opens through the SDK call entry, which runs the shipped
//! rotation driver over a response type generated from proto and declared with
//! `stream_controlled!`. The consumer's open function is scripted: it counts
//! its calls, records the header each send carries and returns the first
//! stream, then a replacement. The outcome steps read only what a consumer and
//! its open function can see: the events received, whether the stream ended,
//! how many streams were opened and which of them the client has dropped.
//!
//! Times are milliseconds since the open, on a paused clock the steps move. A
//! consumer whose response type carries no control field holds the generated
//! `PlainEvent`, and the compiler, not the step, decides whether the client
//! takes it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::world::{Consumer, LegItem, StreamRotationWorld};
use api_bones::connect::Idempotency;
use api_bones_contract_rust::{
    PlainEvent, Refused, RotatingStreamProbe, WatchEvent, control_only, watch_event::Body,
};
use api_bones_sdk::call::{Attempt, CallEnv};
use api_bones_stream::{STREAM_CONTROL_HEADER, STREAM_CONTROL_HEADER_VALUE, StreamControl};
use connectrpc::ConnectError;
use cucumber::{given, then, when};
use futures_util::{FutureExt, StreamExt};
use tokio::sync::mpsc;

type Leg = futures_util::stream::BoxStream<'static, LegItem>;

/// Sets its flag when the stream that holds it is dropped.
struct Dropped(Arc<AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn leg(mut rx: mpsc::UnboundedReceiver<LegItem>, closed: &Arc<AtomicBool>) -> Leg {
    let held = Dropped(Arc::clone(closed));
    Box::pin(futures_util::stream::poll_fn(move |cx| {
        let _ = &held;
        rx.poll_recv(cx)
    }))
}

fn id_of(event: &WatchEvent) -> Option<String> {
    event.body.as_ref().map(|Body::Id(id)| id.clone())
}

fn data_event(id: &str) -> WatchEvent {
    WatchEvent {
        body: Some(Body::Id(id.to_owned())),
        ..WatchEvent::default()
    }
}

/// A frame whose control names neither a drain nor a checkpoint.
fn unreadable_control() -> WatchEvent {
    WatchEvent {
        bones_control: buffa::MessageField::some(Default::default()),
        ..WatchEvent::default()
    }
}

type Opens = Arc<std::sync::Mutex<Vec<Option<(String, String)>>>>;

/// Note the stream control header `attempt` sends, if it sends one.
fn record(opens: &Opens, attempt: &Attempt) {
    let header = attempt
        .headers()
        .iter()
        .find(|(name, _)| name == STREAM_CONTROL_HEADER)
        .map(|(name, value)| (name.clone(), String::from_utf8_lossy(value).into_owned()));
    opens.lock().expect("opens").push(header);
}

/// Open the consumer's stream through the call entry.
fn open_stream(consumer: &mut Consumer) {
    let (first_tx, first_rx) = mpsc::unbounded_channel();
    let (replacement_tx, replacement_rx) = mpsc::unbounded_channel();
    consumer.first = Some(first_tx);
    consumer.replacement = Some(replacement_tx);
    let mut legs: VecDeque<Leg> = VecDeque::from([
        leg(first_rx, &consumer.first_closed),
        leg(replacement_rx, &consumer.replacement_closed),
    ]);
    let opens = Arc::clone(&consumer.opens);
    let open = move |attempt: Attempt| {
        record(&opens, &attempt);
        std::future::ready(
            legs.pop_front()
                .ok_or_else(|| ConnectError::unavailable("no more streams")),
        )
    };
    let (opened_at, handle) = consumer.clock.run(move || async move {
        let opened_at = tokio::time::Instant::now();
        let handle = CallEnv::anonymous()
            .call("contract.v1.RotationService", "Rotate")
            .rotating_stream(Idempotency::NoSideEffects, open, id_of)
            .await
            .expect("the stream opens");
        (opened_at, handle)
    });
    consumer.opened_at = Some(opened_at);
    consumer.stream = Some(
        futures_util::stream::unfold(handle, |handle| async move {
            let item = handle.next().await.transpose();
            item.map(|item| (item, handle))
        })
        .boxed(),
    );
}

/// Read the consumer's stream until nothing more is ready and, when the stream
/// has ended, note it.
async fn read(consumer: &mut Consumer) {
    while !consumer.ended {
        let stream = consumer
            .stream
            .as_mut()
            .expect("the consumer has not opened its stream");
        match stream.next().await {
            Some(Ok(event)) => {
                assert!(
                    !event.bones_control.is_set(),
                    "a control frame reached the consumer"
                );
                let id = id_of(&event).expect("the consumer received an event with no id");
                let first_closed = consumer.first_closed.load(Ordering::SeqCst);
                consumer.received.push((id, first_closed));
            }
            Some(Err(error)) => panic!("the consumer's stream failed: {error:?}"),
            None => consumer.ended = true,
        }
    }
}

/// Move the clock to `at` ms after the open, reading the stream as it goes, so
/// every frame already sent and every deadline due by then takes effect.
fn run_until(consumer: &mut Consumer, at: u64) {
    let target = consumer
        .opened_at
        .expect("the consumer has not opened its stream")
        + Duration::from_millis(at);
    let clock = Arc::clone(&consumer.clock);
    clock.run(move || async move {
        // The elapsed case is the usual one: an open stream reads forever.
        let _ = tokio::time::timeout_at(target, read(consumer)).await;
        tokio::time::sleep_until(target).await;
        let _ = read(consumer).now_or_never();
    });
}

/// Read what the consumer's stream has ready, without moving the clock on.
fn read_available(consumer: &mut Consumer) {
    let clock = Arc::clone(&consumer.clock);
    clock.run(move || async move {
        let _ = read(consumer).now_or_never();
    });
}

/// Send `item` on `stream`. A stream the client has dropped receives nothing.
fn send(stream: Option<&mpsc::UnboundedSender<LegItem>>, item: LegItem) {
    let _ = stream.expect("the stream has not ended").send(item);
}

/// The frame or failure one phrase of the contract's event grammar names;
/// `None` for a clean end.
fn item_of(what: &str) -> Option<LegItem> {
    if let Some(id) = what
        .strip_prefix("delivers event \"")
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(Ok(data_event(id)))
    } else if let Some(control) = checkpoint_of(what) {
        Some(Ok(control_only(&control)))
    } else if let Some(cut_in_ms) = what
        .strip_prefix("drains cutting in ")
        .and_then(|rest| rest.strip_suffix(" ms"))
        .and_then(|ms| ms.parse().ok())
    {
        Some(Ok(control_only(&StreamControl::Drain { cut_in_ms })))
    } else if what == "sends a control that cannot be read" {
        Some(Ok(unreadable_control()))
    } else if what == "ends" {
        None
    } else if what == "fails" {
        Some(Err(ConnectError::unavailable("the stream was reset")))
    } else {
        panic!("the contract names an event this step cannot build: {what}")
    }
}

fn checkpoint_of(what: &str) -> Option<StreamControl> {
    let rest = what.strip_prefix("checkpoints domain \"")?;
    let (domain, rest) = rest.split_once("\" in epoch ")?;
    let (epoch, rest) = rest.split_once(" live from ")?;
    let (live_from, delivered_through) = rest.split_once(" delivered through ")?;
    Some(StreamControl::Checkpoint {
        domain: domain.to_owned(),
        epoch: epoch.parse().ok()?,
        live_from: live_from.parse().ok()?,
        delivered_through: delivered_through.parse().ok()?,
    })
}

#[given(regex = r"^the (old stream|replacement) (.+) at (\d+) ms$")]
#[when(regex = r"^the (old stream|replacement) (.+) at (\d+) ms$")]
fn when_stream_event(world: &mut StreamRotationWorld, who: String, what: String, at: u64) {
    let consumer = &mut world.consumer;
    if consumer.stream.is_none() {
        open_stream(consumer);
    }
    run_until(consumer, at);
    let stream = match who.as_str() {
        "old stream" => &mut consumer.first,
        _ => &mut consumer.replacement,
    };
    match item_of(&what) {
        Some(item) => send(stream.as_ref(), item),
        None => *stream = None,
    }
    read_available(consumer);
}

// Sent and not yet read, so it is ahead of whatever the old stream says next.
#[given(expr = "the old stream has already received event {string}")]
#[when(expr = "the old stream has already received event {string}")]
fn given_received(world: &mut StreamRotationWorld, id: String) {
    send(world.consumer.first.as_ref(), Ok(data_event(&id)));
}

#[when(expr = "the clock reaches {int} ms")]
fn when_clock(world: &mut StreamRotationWorld, at: u64) {
    run_until(&mut world.consumer, at);
}

fn opened(consumer: &Consumer) -> usize {
    consumer.opens.lock().expect("opens").len()
}

fn first_closed(consumer: &Consumer) -> bool {
    consumer.first_closed.load(Ordering::SeqCst)
}

fn replacement_closed(consumer: &Consumer) -> bool {
    consumer.replacement_closed.load(Ordering::SeqCst)
}

/// The client reads on from the replacement: it dropped the first stream and
/// holds the second.
fn switched(consumer: &Consumer) -> bool {
    opened(consumer) == 2 && first_closed(consumer) && !replacement_closed(consumer)
}

#[then("the client opens a replacement")]
fn then_opens(world: &mut StreamRotationWorld) {
    assert_eq!(opened(&world.consumer), 2, "no replacement was opened");
}

#[then("the client opens no replacement")]
fn then_opens_none(world: &mut StreamRotationWorld) {
    assert_eq!(opened(&world.consumer), 1, "a replacement was opened");
}

#[then("the client switches to the replacement")]
fn then_switches(world: &mut StreamRotationWorld) {
    assert!(switched(&world.consumer), "the client never switched");
}

#[then("the client does not switch")]
fn then_does_not_switch(world: &mut StreamRotationWorld) {
    assert!(!switched(&world.consumer), "the client switched");
}

#[then("the client keeps the old stream")]
fn then_keeps_old(world: &mut StreamRotationWorld) {
    let consumer = &world.consumer;
    assert!(!first_closed(consumer), "the client dropped the old stream");
    assert!(!consumer.ended, "the consumer's stream ended");
    assert!(
        opened(consumer) == 1 || replacement_closed(consumer),
        "the client never gave up on the replacement"
    );
}

#[then("the client has not given up on the replacement")]
fn then_not_given_up(world: &mut StreamRotationWorld) {
    let consumer = &world.consumer;
    assert_eq!(opened(consumer), 2, "no replacement was opened");
    assert!(
        !replacement_closed(consumer),
        "the client already fell back"
    );
    assert!(!first_closed(consumer), "the client dropped the old stream");
    assert!(!consumer.ended, "the consumer's stream ended");
}

#[then("the replacement is closed")]
fn then_replacement_closed(world: &mut StreamRotationWorld) {
    let consumer = &world.consumer;
    assert_eq!(opened(consumer), 2, "no replacement was opened");
    assert!(
        replacement_closed(consumer),
        "the replacement was not closed"
    );
}

#[then("the consumer's stream ends")]
fn then_stream_ends(world: &mut StreamRotationWorld) {
    assert!(world.consumer.ended, "the consumer's stream did not end");
}

fn received_ids(consumer: &Consumer) -> Vec<&str> {
    consumer
        .received
        .iter()
        .map(|(id, _)| id.as_str())
        .collect()
}

#[then("the consumer has received no events")]
fn then_no_events(world: &mut StreamRotationWorld) {
    assert_eq!(received_ids(&world.consumer), Vec::<&str>::new());
}

#[then(expr = "the consumer receives events {string} in order")]
fn then_receives(world: &mut StreamRotationWorld, ids: String) {
    let got = received_ids(&world.consumer);
    let wanted: Vec<&str> = ids.split(", ").collect();
    assert_eq!(got, wanted);
    let mut distinct = got.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        got.len(),
        "an event reached the consumer twice"
    );
}

/// Whether the old stream was closed when the consumer received `id`.
fn closed_at_receipt(consumer: &Consumer, id: &str) -> bool {
    consumer
        .received
        .iter()
        .find(|(received, _)| received == id)
        .unwrap_or_else(|| panic!("the consumer never received {id}"))
        .1
}

#[then(expr = "the old stream is closed after the consumer received {string}")]
fn then_closed_after(world: &mut StreamRotationWorld, id: String) {
    assert!(
        first_closed(&world.consumer),
        "the old stream was never closed"
    );
    assert!(!closed_at_receipt(&world.consumer, &id));
}

#[then(expr = "the old stream is closed before the consumer received {string}")]
fn then_closed_before(world: &mut StreamRotationWorld, id: String) {
    assert!(closed_at_receipt(&world.consumer, &id));
}

#[given(
    regex = r"^a consumer whose response type (declares|does not declare) the stream control field$"
)]
fn given_consumer(world: &mut StreamRotationWorld, declaration: String) {
    world.consumer.declared = declaration == "declares";
}

#[when("the consumer opens its stream through the client")]
fn when_consumer_opens(world: &mut StreamRotationWorld) {
    let consumer = &mut world.consumer;
    // The client takes only a response type that implements
    // `StreamControlled`, and the compiler decides which types do. A consumer
    // whose type does not is refused before any request exists; the
    // compile_fail example on `rotating_stream` proves the refusal.
    consumer.client_accepts = if consumer.declared {
        RotatingStreamProbe::<WatchEvent>::ACCEPTS
    } else {
        RotatingStreamProbe::<PlainEvent>::ACCEPTS
    };
    if consumer.declared {
        open_stream(consumer);
        read_available(consumer);
        return;
    }
    // A response type with no control field opens as any stream does.
    let opens = Arc::clone(&consumer.opens);
    consumer.clock.run(move || async move {
        CallEnv::anonymous()
            .call("contract.v1.RotationService", "Rotate")
            .stream(Idempotency::NoSideEffects, move |attempt: Attempt| {
                record(&opens, &attempt);
                std::future::ready(Ok::<_, ConnectError>(futures_util::stream::empty::<
                    Result<PlainEvent, ConnectError>,
                >()))
            })
            .await
            .expect("the stream opens");
    });
}

fn send_on_first(world: &StreamRotationWorld, event: WatchEvent) {
    send(world.consumer.first.as_ref(), Ok(event));
}

#[when(expr = "the first stream drains cutting in {int} ms")]
fn when_first_drains(world: &mut StreamRotationWorld, cut_in_ms: u32) {
    send_on_first(world, control_only(&StreamControl::Drain { cut_in_ms }));
    read_available(&mut world.consumer);
}

#[when(expr = "the first stream delivers event {string}, a checkpoint and a drain notice")]
fn when_first_delivers(world: &mut StreamRotationWorld, id: String) {
    send_on_first(world, data_event(&id));
    let checkpoint = StreamControl::Checkpoint {
        domain: "orders".to_owned(),
        live_from: 90,
        delivered_through: 99,
        epoch: 7,
    };
    send_on_first(world, control_only(&checkpoint));
    let drain = StreamControl::Drain { cut_in_ms: 30_000 };
    send_on_first(world, control_only(&drain));
    read_available(&mut world.consumer);
}

#[then(regex = r#"^the open request (carries|does not carry) the "([^"]+)" header$"#)]
fn then_open_request_header(world: &mut StreamRotationWorld, verb: String, name: String) {
    assert_eq!(name, STREAM_CONTROL_HEADER, "the contract names the header");
    let carries = verb == "carries";
    let declaration = (name, STREAM_CONTROL_HEADER_VALUE.to_owned());
    let opens = world.consumer.opens.lock().expect("opens");
    // A declared type opens through the rotating call with the header. A type
    // the client refuses there opens as any stream, without it.
    assert_eq!(
        world.consumer.client_accepts, carries,
        "the client's acceptance of the response type does not match the declaration"
    );
    assert_eq!(
        opens.first(),
        Some(&carries.then_some(declaration)),
        "the open request does not match the declaration"
    );
}

#[then("the consumer's open function has been called once for each stream")]
fn then_open_called_per_stream(world: &mut StreamRotationWorld) {
    let declaration = (
        STREAM_CONTROL_HEADER.to_owned(),
        STREAM_CONTROL_HEADER_VALUE.to_owned(),
    );
    let opens = world.consumer.opens.lock().expect("opens");
    assert_eq!(
        *opens,
        vec![Some(declaration.clone()), Some(declaration)],
        "one call for the first stream and one for its replacement, each declaring stream control"
    );
}

#[then(expr = "the consumer receives only event {string}")]
fn then_receives_only(world: &mut StreamRotationWorld, id: String) {
    assert_eq!(received_ids(&world.consumer), vec![id.as_str()]);
    // Consuming the control frames did not end the stream.
    assert!(!world.consumer.ended, "the consumer's stream ended");
}

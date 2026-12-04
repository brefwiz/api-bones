// SPDX-License-Identifier: MIT
//! The relay of the core's `tracing` events to the lane, on `wasm32`, run in
//! Node by `wasm-bindgen-test-runner` through the promises a binding returns
//! and a span host that records what it is started with.
//!
//! Native targets, and builds without both the `wasm` and `testkit` features,
//! compile this module to nothing.

use std::future::poll_fn;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Poll;

use api_bones_page::Page;
use api_bones_sdk::__private::{open_list, promise, promise_started};
use api_bones_sdk::{Attributes, CallCtx, Handle, JsSink, SpanKind, SpanSink, SpanStart, Tracer};
use js_sys::{Array, Function, Object, Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::wasm_bindgen_test;

/// The name of the span that carries events.
const EVENTS: &str = "bones.testkit.events";

/// A span host that keeps the bytes of every span it is asked to start.
struct Recorder {
    host: JsValue,
    started: Array,
}

impl Recorder {
    fn new() -> Self {
        let host = Function::new_no_args(
            "const started = []; return { started, start(bytes) { started.push(bytes); }, end() {} };",
        )
        .call0(&JsValue::NULL)
        .expect("a host");
        let started = Reflect::get(&host, &"started".into())
            .expect("the record")
            .unchecked_into();
        Self { host, started }
    }

    fn sink(&self) -> JsSink {
        JsSink::new(self.host.clone())
    }

    /// Every span start so far, as text: the strings of a message are in it
    /// as they are.
    fn starts(&self) -> Vec<String> {
        self.started
            .iter()
            .map(|bytes| {
                String::from_utf8_lossy(&bytes.unchecked_into::<Uint8Array>().to_vec()).into_owned()
            })
            .collect()
    }
}

/// Starts a span at `sink`.
fn span(sink: &JsSink, name: &str) {
    let _started = sink.start(&SpanStart {
        name: name.to_owned(),
        start_time_ms: 0.0,
        kind: SpanKind::Internal,
        parent: None,
        tracestate: None,
        attributes: Attributes::new(),
    });
}

/// A list opened under `tracer`, which starts its walk's span; a read of it
/// emits `marker` and finds the walk over.
fn list(tracer: &Tracer, marker: &'static str) -> Rc<Handle<Page<u32>>> {
    open_list(&None, || {
        let walk = tracer
            .start(
                "walk",
                SpanKind::Internal,
                &CallCtx::default(),
                Attributes::new(),
            )
            .expect("a span");
        let pages = futures_util::stream::poll_fn(move |_| {
            tracing::debug!(target: "core", "{marker}");
            Poll::Ready(None)
        });
        Ok(Handle::new(Box::pin(pages), walk))
    })
}

fn tracer(host: &Recorder) -> Tracer {
    Tracer::new(Arc::new(host.sink()))
}

/// Asserts `start` carries events, holding each of `with` and none of
/// `without`.
#[track_caller]
fn assert_events(start: &str, with: &[&str], without: &[&str]) {
    assert!(start.contains(EVENTS), "{start}");
    for marker in with {
        assert!(start.contains(marker), "{marker} is missing: {start}");
    }
    for marker in without {
        assert!(!start.contains(marker), "{marker} is there: {start}");
    }
}

fn done() -> JsValue {
    Object::new().into()
}

#[wasm_bindgen_test]
async fn each_poll_hands_its_events_to_the_host_of_the_span_the_promise_started() {
    let (own, other) = (Recorder::new(), Recorder::new());
    let sink = own.sink();
    let mut polls = 0_u8;
    let read = promise_started(poll_fn(move |_| {
        polls += 1;
        if polls == 1 {
            span(&sink, "work");
            tracing::debug!(target: "core", "first-poll");
            Poll::Pending
        } else {
            tracing::debug!(target: "core", "second-poll");
            Poll::Ready(Ok(done()))
        }
    }));
    let first = own.starts();
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first[0].contains("work"), "{first:?}");
    assert_events(&first[1], &["first-poll"], &["second-poll"]);
    // A sink built between the polls does not take over the promise's events.
    let _later = other.sink();
    JsFuture::from(read).await.expect("resolves");
    let all = own.starts();
    assert_eq!(all.len(), 3, "{all:?}");
    assert_events(&all[2], &["second-poll"], &["first-poll"]);
    assert!(other.starts().is_empty(), "the other host started a call");
}

#[wasm_bindgen_test]
async fn a_poll_inside_another_gives_the_outer_promise_its_host_and_events_back() {
    let (outer, inner) = (Recorder::new(), Recorder::new());
    let (outer_sink, mut inner_sink) = (outer.sink(), Some(inner.sink()));
    let read = promise_started(poll_fn(move |_| {
        span(&outer_sink, "outer-work");
        tracing::debug!(target: "core", "before-nested");
        let sink = inner_sink.take().expect("polled once");
        let _inner = promise_started(poll_fn(move |_| {
            span(&sink, "inner-work");
            tracing::debug!(target: "core", "while-nested");
            Poll::Ready(Ok(done()))
        }));
        tracing::debug!(target: "core", "after-nested");
        Poll::Ready(Ok(done()))
    }));
    JsFuture::from(read).await.expect("resolves");
    let inner = inner.starts();
    assert_eq!(inner.len(), 2, "{inner:?}");
    assert_events(
        &inner[1],
        &["while-nested"],
        &["before-nested", "after-nested"],
    );
    let outer = outer.starts();
    assert_eq!(outer.len(), 2, "{outer:?}");
    assert_events(
        &outer[1],
        &["before-nested", "after-nested"],
        &["while-nested"],
    );
}

#[wasm_bindgen_test]
async fn a_list_read_hands_its_events_to_the_host_the_list_was_opened_at_only() {
    let (a, b) = (Recorder::new(), Recorder::new());
    let walked = list(&tracer(&a), "next-on-a");
    let paged = list(&tracer(&a), "first-page-on-a");
    // The second host is built, and starts a span, after both lists opened.
    let _other = list(&tracer(&b), "never-read");
    JsFuture::from(promise_started(async move {
        assert!(walked.next().await?.is_none());
        Ok(done())
    }))
    .await
    .expect("resolves");
    JsFuture::from(promise_started(async move {
        paged.first_page().await.expect_err("no first page");
        Ok(done())
    }))
    .await
    .expect("resolves");
    let starts = a.starts();
    assert_eq!(starts.len(), 4, "{starts:?}");
    assert_events(&starts[2], &["next-on-a"], &["first-page-on-a"]);
    assert_events(&starts[3], &["first-page-on-a"], &["next-on-a"]);
    let others = b.starts();
    assert_eq!(others.len(), 1, "{others:?}");
    assert!(!others[0].contains(EVENTS), "{others:?}");
}

#[wasm_bindgen_test]
async fn a_promise_bound_to_no_host_calls_none() {
    let host = Recorder::new();
    // A span started outside every promise binds nothing, not even a list
    // opened next that starts none.
    span(&host.sink(), "earlier");
    let silent = list(&Tracer::default(), "unbound-list");
    let mut polls = 0_u8;
    let spanless = promise_started(poll_fn(move |_| {
        polls += 1;
        if polls == 1 {
            tracing::debug!(target: "core", "spanless-first");
            Poll::Pending
        } else {
            tracing::debug!(target: "core", "spanless-second");
            Poll::Ready(Ok(done()))
        }
    }));
    JsFuture::from(spanless).await.expect("resolves");
    JsFuture::from(promise_started(async move {
        assert!(silent.next().await?.is_none());
        Ok(done())
    }))
    .await
    .expect("resolves");
    let starts = host.starts();
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert!(starts[0].contains("earlier"), "{starts:?}");
}

#[wasm_bindgen_test]
async fn an_abandoned_promise_bound_to_no_host_calls_none() {
    let host = Recorder::new();
    let controller = web_sys::AbortController::new().expect("a controller");
    let signal = controller.signal();
    let read = promise(
        Some(signal),
        poll_fn(move |_| {
            tracing::debug!(target: "core", "held-at-abort");
            controller.abort();
            Poll::<Result<JsValue, api_bones_sdk::Error>>::Pending
        }),
    );
    JsFuture::from(read).await.expect_err("canceled");
    assert!(host.starts().is_empty(), "the host started a call");
}

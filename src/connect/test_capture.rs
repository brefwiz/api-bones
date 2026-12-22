// SPDX-License-Identifier: MIT
//! Captures the events a test emits, with the span each was emitted in.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Once, PoisonError};

use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use tracing_subscriber::registry::LookupSpan;

/// One captured event.
#[derive(Debug, Clone)]
pub struct Captured {
    pub target: String,
    pub level: tracing::Level,
    pub span: Option<&'static str>,
    pub fields: BTreeMap<String, String>,
}

/// The events a test's subscriber saw.
#[derive(Clone, Default)]
pub struct Events(Arc<Mutex<Vec<Captured>>>);

impl Events {
    /// Capture on this thread until the guard drops.
    pub fn record() -> (Self, tracing::subscriber::DefaultGuard) {
        // A callsite first reached on a thread with no subscriber, while one
        // scoped subscriber exists, is cached as never enabled and its events
        // are lost to every test. A global subscriber that takes every callsite
        // keeps that answer from being given.
        static GLOBAL: Once = Once::new();
        GLOBAL.call_once(|| {
            tracing::subscriber::set_global_default(tracing_subscriber::registry())
                .expect("the only global subscriber of these tests");
        });
        let events = Self::default();
        let guard =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(events.clone()));
        (events, guard)
    }

    /// The events captured so far.
    pub fn seen(&self) -> Vec<Captured> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The `connect.throttle_retry` events captured so far.
    pub fn throttle_retries(&self) -> Vec<Captured> {
        self.seen()
            .into_iter()
            .filter(|event| event.target == "api_bones::connect::throttle_retry")
            .collect()
    }

    /// The `attempt` each captured throttle retry states, in order.
    pub fn throttle_attempts(&self) -> Vec<String> {
        self.throttle_retries()
            .iter()
            .map(|event| event.fields["attempt"].clone())
            .collect()
    }
}

/// Asserts two throttle retry events were emitted in the caller's span:
/// WARN, named, for `procedure` (absent when `None`), the first stating
/// request id `req-7` and a wait within 1000..=1100 ms, the second no id.
pub fn assert_repeats_in_caller_span(
    seen: &[Captured],
    procedure: Option<&str>,
    retry_after_ms: [&str; 2],
) {
    assert_eq!(seen.len(), 2);
    assert!(seen.iter().all(|event| event.level == tracing::Level::WARN));
    assert!(seen.iter().all(|event| event.span == Some("caller")));
    assert!(seen.iter().all(|event| {
        event.fields["event"] == "connect.throttle_retry"
            && event.fields.get("procedure").map(String::as_str) == procedure
    }));
    assert_eq!(seen[0].fields["attempt"], "1");
    assert_eq!(seen[0].fields["retry_after_ms"], retry_after_ms[0]);
    assert_eq!(seen[0].fields["request_id"], "req-7");
    let wait: u64 = seen[0].fields["wait_ms"].parse().expect("millis");
    assert!((1000..=1100).contains(&wait), "{wait} ms");
    assert_eq!(seen[1].fields["attempt"], "2");
    assert_eq!(seen[1].fields["retry_after_ms"], retry_after_ms[1]);
    assert!(!seen[1].fields.contains_key("request_id"));
}

struct Fields<'a>(&'a mut BTreeMap<String, String>);

impl Visit for Fields<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_owned(), value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn core::fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }
}

impl<S> tracing_subscriber::Layer<S> for Events
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &tracing::Event<'_>, context: Context<'_, S>) {
        let mut fields = BTreeMap::new();
        event.record(&mut Fields(&mut fields));
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Captured {
                target: event.metadata().target().to_owned(),
                level: *event.metadata().level(),
                span: context.event_span(event).map(|span| span.name()),
                fields,
            });
    }
}

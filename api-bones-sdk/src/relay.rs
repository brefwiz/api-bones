// SPDX-License-Identifier: MIT
//! Carries the `tracing` events of a WebAssembly core under test to the Rust
//! steps: the core records them while a call is polled and hands them to its
//! span sink as the one attribute of a span named [`SPAN`]; the lane holds
//! them and emits them again on the caller's task.

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
use std::fmt::Debug;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::Value as Json;
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
use serde_json::json;
use tracing::callsite::{Callsite, Identifier};
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
use tracing::field::{Field, Visit};
use tracing::field::{FieldSet, Value, display};
use tracing::metadata::Kind;
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata};
#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
use tracing::{Subscriber, span};

/// The reserved name of the span that carries events.
pub const SPAN: &str = "bones.testkit.events";
/// The attribute of [`SPAN`]: the events as a JSON array.
pub const ATTRIBUTE: &str = "bones.testkit.events.json";

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
thread_local! {
    static CAPTURED: RefCell<Vec<Json>> = const { RefCell::new(Vec::new()) };
}

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
struct Fields(Vec<Json>);

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
impl Fields {
    fn push(&mut self, field: &Field, kind: &str, value: impl Into<Json>) {
        self.0.push(json!([field.name(), kind, value.into()]));
    }
}

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
impl Visit for Fields {
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.push(field, "b", value);
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.push(field, "i", value);
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.push(field, "u", value);
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.push(field, "f", value.to_bits());
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.push(field, "s", value);
    }
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.push(field, "d", format!("{value:?}"));
    }
}

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
/// Keeps every event of the thread; records no spans.
pub(crate) struct Capture;

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
impl Subscriber for Capture {
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event()
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields(Vec::new());
        event.record(&mut fields);
        let metadata = event.metadata();
        let captured = json!([metadata.level().as_str(), metadata.target(), fields.0]);
        CAPTURED.with_borrow_mut(|events| events.push(captured));
    }
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
/// The events captured on this thread since the last take, encoded; `None`
/// when there are none.
pub(crate) fn take() -> Option<String> {
    encode(CAPTURED.take())
}

#[cfg(any(test, all(feature = "wasm", target_arch = "wasm32")))]
/// `events` as the value of [`ATTRIBUTE`]; `None` when there are none.
pub(crate) fn encode(events: Vec<Json>) -> Option<String> {
    (!events.is_empty()).then(|| Json::Array(events).to_string())
}

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
/// Exchanges the events captured on this thread with `held`.
pub(crate) fn swap(held: &mut Vec<Json>) {
    CAPTURED.with_borrow_mut(|captured| std::mem::swap(captured, held));
}

/// The events a lane's host received and its caller has not emitted yet.
#[derive(Clone, Default)]
pub struct Relayed(Arc<Mutex<Vec<String>>>);

impl Relayed {
    /// Holds the encoded events of one [`ATTRIBUTE`].
    pub fn push(&self, events: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(events);
    }

    /// Emits every held event, oldest first, to the subscriber and in the span
    /// of the calling thread.
    pub fn emit(&self) {
        let held = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        for events in held {
            let events: Vec<Json> = serde_json::from_str(&events).unwrap_or_default();
            events.iter().for_each(emit_one);
        }
    }
}

struct Site(OnceLock<Metadata<'static>>);

impl Callsite for Site {
    fn set_interest(&self, _: Interest) {}
    fn metadata(&self) -> &Metadata<'_> {
        self.0.get().expect("set before the site is shared")
    }
}

/// The metadata of events with this level, target and field names. One is
/// leaked per distinct shape, as a callsite lives as long as the process.
fn site(level: Level, target: &str, names: &[&str]) -> &'static Metadata<'static> {
    type Shape = (Level, String, Vec<String>);
    static SITES: OnceLock<Mutex<HashMap<Shape, &'static Site>>> = OnceLock::new();
    let shape = (
        level,
        target.to_owned(),
        names.iter().map(|name| (*name).to_owned()).collect(),
    );
    let mut sites = SITES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let site: &'static Site = sites.entry(shape).or_insert_with(|| {
        let site: &'static Site = Box::leak(Box::new(Site(OnceLock::new())));
        let leak = |text: &str| -> &'static str { Box::leak(text.into()) };
        let names: Vec<&'static str> = names.iter().map(|name| leak(name)).collect();
        site.0.get_or_init(|| {
            Metadata::new(
                "relayed event",
                leak(target),
                level,
                None,
                None,
                None,
                FieldSet::new(Box::leak(names.into_boxed_slice()), Identifier(site)),
                Kind::EVENT,
            )
        });
        site
    });
    drop(sites);
    site.metadata_static()
}

impl Site {
    fn metadata_static(&'static self) -> &'static Metadata<'static> {
        self.0.get().expect("set before the site is shared")
    }
}

fn emit_one(event: &Json) {
    let Some(level) = event[0].as_str().and_then(|level| level.parse().ok()) else {
        return;
    };
    let (Some(target), Some(fields)) = (event[1].as_str(), event[2].as_array()) else {
        return;
    };
    let names: Vec<&str> = fields
        .iter()
        .filter_map(|field| field[0].as_str())
        .collect();
    if names.len() != fields.len() {
        return;
    }
    let metadata = site(level, target, &names);
    if !tracing::dispatcher::get_default(|dispatch| dispatch.enabled(metadata)) {
        return;
    }
    let values: Vec<Box<dyn Value + '_>> = fields.iter().map(value_of).collect();
    let values: Vec<Option<&dyn Value>> = values.iter().map(|value| Some(&**value)).collect();
    Event::dispatch(metadata, &metadata.fields().value_set_all(&values));
}

/// The value a captured `[name, kind, value]` was recorded from.
fn value_of(field: &Json) -> Box<dyn Value + '_> {
    let value = &field[2];
    let text = value.as_str().unwrap_or_default();
    match field[1].as_str() {
        Some("b") => Box::new(value.as_bool().unwrap_or_default()),
        Some("i") => Box::new(value.as_i64().unwrap_or_default()),
        Some("u") => Box::new(value.as_u64().unwrap_or_default()),
        Some("f") => Box::new(f64::from_bits(value.as_u64().unwrap_or_default())),
        Some("s") => Box::new(text),
        _ => Box::new(display(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `run` makes a capturing subscriber keep.
    fn captured(run: impl FnOnce()) -> Option<String> {
        tracing::subscriber::with_default(Capture, run);
        take()
    }

    #[test]
    fn relayed_events_keep_their_order_and_every_field() {
        let sent = captured(|| {
            tracing::debug!(
                target: "core",
                selected = %"a",
                name = "b",
                flag = true,
                signed = -1_i64,
                count = 2_u64,
                ratio = 0.5_f64,
                "first"
            );
            tracing::warn!(target: "core", "second");
        })
        .expect("two events");
        let relayed = Relayed::default();
        relayed.push(sent.clone());
        let again = captured(|| relayed.emit());
        assert_eq!(again, Some(sent));
        assert_eq!(captured(|| relayed.emit()), None);
    }

    #[test]
    fn what_is_not_an_event_list_emits_nothing() {
        let relayed = Relayed::default();
        for broken in ["", "[[]]", r#"[["DEBUG"]]"#, r#"[["DEBUG","t",[[1]]]]"#] {
            relayed.push(broken.to_owned());
        }
        assert_eq!(captured(|| relayed.emit()), None);
    }
}

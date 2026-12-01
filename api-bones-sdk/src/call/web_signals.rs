// SPDX-License-Identifier: MIT
//! The browser's side of the end-of-session signals: the channel and the
//! resume subscription of a host object, and the CSRF token the page forgets.
//!
//! The clients of one SDK share one host object, so they are one instance: they
//! join one [`SessionSignals`] per service origin, which tells the host of each
//! end once.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use js_sys::{Function, Reflect, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};

use super::Notify;
use super::signals::{SessionSignals, SignalHost, SignalLink, channel_name};
use super::store::HostStore;

/// The signals of one instance that is still held by an env.
struct Live {
    host: JsValue,
    origin: String,
    signals: Weak<SessionSignals>,
}

thread_local! {
    static LIVE: RefCell<Vec<Live>> = const { RefCell::new(Vec::new()) };
}

/// The method `name` of `target` when it is a function.
fn method(target: &JsValue, name: &str) -> Option<Function> {
    Reflect::get(target, &JsValue::from_str(name))
        .ok()?
        .dyn_into::<Function>()
        .ok()
}

/// What a browser host object gives an env to join the signals with.
pub(in crate::call) struct WebSignals {
    host: JsValue,
    durable: Option<Arc<dyn HostStore>>,
    tell: Notify,
}

impl WebSignals {
    /// The signals of `host`, keeping the epoch in its `durable` store and
    /// telling it of an end through `tell`.
    pub(in crate::call) fn new(
        host: JsValue,
        durable: Option<Arc<dyn HostStore>>,
        tell: Notify,
    ) -> Self {
        Self {
            host,
            durable,
            tell,
        }
    }

    /// The instance over this host for `origin`, made and linked on first use.
    fn instance(&self, origin: &str) -> Arc<SessionSignals> {
        let live = LIVE.with_borrow_mut(|live| {
            live.retain(|entry| entry.signals.strong_count() > 0);
            live.iter()
                .find(|entry| entry.host == self.host && entry.origin == origin)
                .and_then(|entry| entry.signals.upgrade())
        });
        if let Some(signals) = live {
            return signals;
        }
        let signals = Arc::new(SessionSignals::new(
            origin,
            self.durable.clone(),
            Arc::clone(&self.tell),
        ));
        LIVE.with_borrow_mut(|live| {
            live.push(Live {
                host: self.host.clone(),
                origin: origin.to_owned(),
                signals: Arc::downgrade(&signals),
            });
        });
        signals.link(Box::new(WebLink::open(
            &self.host,
            origin,
            &Arc::downgrade(&signals),
        )));
        signals
    }
}

impl SignalHost for WebSignals {
    fn join(&self, base: &http::Uri, origin: &str, release: Notify) -> Arc<SessionSignals> {
        let signals = self.instance(origin);
        let base = base.clone();
        signals.holds(Arc::new(move || {
            api_bones_transport::forget_session_csrf(&base);
            release();
        }));
        signals
    }
}

/// The open channel of the host and the closure it delivers to.
struct Channel {
    object: JsValue,
    _message: Closure<dyn FnMut(JsValue)>,
}

impl Channel {
    /// `host.channel(name)`; `None` when the host has no channel or opening it
    /// fails.
    fn open(host: &JsValue, name: &str, signals: &Weak<SessionSignals>) -> Option<Self> {
        let object = method(host, "channel")?
            .call1(host, &JsValue::from_str(name))
            .ok()
            .filter(JsValue::is_object)?;
        let signals = Weak::clone(signals);
        let message = Closure::<dyn FnMut(JsValue)>::new(move |message: JsValue| {
            if let (Some(signals), Ok(bytes)) =
                (signals.upgrade(), message.dyn_into::<Uint8Array>())
            {
                signals.received(&bytes.to_vec());
            }
        });
        Reflect::set(&object, &JsValue::from_str("onmessage"), message.as_ref()).ok()?;
        Some(Self {
            object,
            _message: message,
        })
    }
}

/// The resume subscription of the host and the closure it calls.
struct Resume {
    unsubscribe: Option<Function>,
    _listener: Closure<dyn FnMut()>,
}

impl Resume {
    /// `host.onResume(listener)`; `None` when the host has no resume events or
    /// subscribing fails.
    fn subscribe(host: &JsValue, signals: &Weak<SessionSignals>) -> Option<Self> {
        let subscribe = method(host, "onResume")?;
        let signals = Weak::clone(signals);
        let listener = Closure::<dyn FnMut()>::new(move || {
            if let Some(signals) = signals.upgrade() {
                signals.resumed();
            }
        });
        let unsubscribe = subscribe
            .call1(host, listener.as_ref())
            .ok()?
            .dyn_into::<Function>()
            .ok();
        Some(Self {
            unsubscribe,
            _listener: listener,
        })
    }
}

/// What one instance holds open on its host.
struct WebLink {
    channel: Option<Channel>,
    resume: Option<Resume>,
}

impl WebLink {
    fn open(host: &JsValue, origin: &str, signals: &Weak<SessionSignals>) -> Self {
        Self {
            channel: Channel::open(host, &channel_name(origin), signals),
            resume: Resume::subscribe(host, signals),
        }
    }
}

impl SignalLink for WebLink {
    fn post(&self, message: &[u8]) {
        let Some(channel) = &self.channel else {
            return;
        };
        if let Some(post) = method(&channel.object, "postMessage") {
            // A channel that refuses the post leaves the stored epoch to the
            // catch-up of the other instances.
            drop(post.call1(&channel.object, &Uint8Array::from(message)));
        }
    }
}

impl Drop for WebLink {
    fn drop(&mut self) {
        if let Some(channel) = &self.channel {
            drop(Reflect::set(
                &channel.object,
                &JsValue::from_str("onmessage"),
                &JsValue::NULL,
            ));
            if let Some(close) = method(&channel.object, "close") {
                drop(close.call0(&channel.object));
            }
        }
        if let Some(unsubscribe) = self.resume.as_ref().and_then(|r| r.unsubscribe.as_ref()) {
            drop(unsubscribe.call0(&JsValue::UNDEFINED));
        }
    }
}

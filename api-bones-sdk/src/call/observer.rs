// SPDX-License-Identifier: MIT
//! A JavaScript function as the retry observer. The observer owns the function,
//! so it is released with the last env that holds the observer.

use std::sync::Arc;

use api_bones::connect::RetryEvent;
use js_sys::{Function, Object, Reflect};
use send_wrapper::SendWrapper;
use wasm_bindgen::JsValue;

/// The observer calling `callback` with each retried attempt.
pub(super) fn observer(callback: Function) -> impl Fn(&RetryEvent) + Send + Sync + 'static {
    let callback = Arc::new(SendWrapper::new(callback));
    move |event| tell(&callback, event)
}

fn tell(callback: &Function, event: &RetryEvent) {
    let told = Object::new();
    let delay = u32::try_from(event.delay.as_millis()).unwrap_or(u32::MAX);
    for (name, value) in [
        ("method", JsValue::from_str(&event.method)),
        ("attempt", JsValue::from(event.attempt)),
        ("code", JsValue::from_str(event.code().as_str())),
        (
            "message",
            JsValue::from_str(event.error.message.as_deref().unwrap_or_default()),
        ),
        ("delayMs", JsValue::from(delay)),
    ] {
        // Setting a property of a plain object cannot fail.
        let _ = Reflect::set(&told, &JsValue::from_str(name), &value);
    }
    // What the observer throws never reaches the call it observes.
    let _ = callback.call1(&JsValue::NULL, &told);
}

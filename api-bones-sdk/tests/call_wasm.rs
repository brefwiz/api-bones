// SPDX-License-Identifier: MIT
//! The wasm builds: over the Node exchange, and in the browser without it.
#![cfg(all(feature = "wasm", target_arch = "wasm32"))]

#[cfg(feature = "node-exchange")]
#[path = "call_wasm/exchange.rs"]
mod exchange;
#[cfg(not(feature = "node-exchange"))]
#[path = "call_wasm/raw.rs"]
mod raw;

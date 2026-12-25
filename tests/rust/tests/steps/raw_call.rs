// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_raw_call.feature`.

use std::time::Duration;

use api_bones_connect_l2::raw::{RawClient, RawOptions, RawStream};
use api_bones_sdk::call::{AbortFlag, CallEnv};
use api_bones_sdk::{CALL_BUDGET_ELAPSED, CANCELED};
use bytes::Bytes;
use cucumber::{given, then, when};
use tokio::sync::oneshot;

use super::raw_entries::read_envelope;
use crate::world::RawCallWorld;

const SERVICE: &str = "bones.test.v1.Fetch";

/// A length-delimited protobuf field.
fn field(tag: u8, bytes: &[u8], out: &mut Vec<u8>) {
    out.push(tag);
    out.push(u8::try_from(bytes.len()).expect("a short field"));
    out.extend_from_slice(bytes);
}

/// An encoded `StringValue`.
fn string_value(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    field(0x0a, value.as_bytes(), &mut out);
    out
}

/// An encoded `Int64Value`.
fn int64_value(mut value: u64) -> Bytes {
    let mut out = vec![0x08];
    while value >= 0x80 {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
    out.into()
}

fn client(world: &RawCallWorld) -> &RawClient {
    world.client.as_ref().expect("no server given")
}

fn within(millis: u64) -> RawOptions {
    RawOptions {
        timeout: Some(Duration::from_millis(millis)),
        ..RawOptions::default()
    }
}

#[given("a fetch server a raw client is bound to")]
async fn given_server(world: &mut RawCallWorld) {
    let (bound, url) = oneshot::channel();
    // The server ends with the scenario's runtime.
    tokio::spawn(async move {
        api_bones_wasm_test_server::serve_announcing(|url| {
            // The receiver waits below.
            let _ = bound.send(url);
            Ok(())
        })
        .await
        .expect("serve")
    });
    let url = url.await.expect("the server binds");
    world.client = Some(RawClient::new(&CallEnv::anonymous(), &url).expect("a loopback client"));
}

#[when(expr = "the caller reads {string} through the raw unary entry")]
async fn when_read(world: &mut RawCallWorld, value: String) {
    let outcome = client(world)
        .unary(
            &read_envelope(SERVICE, "Read"),
            string_value(&value).into(),
            RawOptions::default(),
        )
        .await;
    world.outcome = Some(outcome.map(|answer| vec![answer.body]));
}

#[when(expr = "the caller makes a {int} ms raw unary call with a timeout of {int} ms")]
async fn when_late(world: &mut RawCallWorld, delay: u64, timeout: u64) {
    let outcome = client(world)
        .unary(
            &read_envelope(SERVICE, "Delay"),
            int64_value(delay),
            within(timeout),
        )
        .await;
    world.outcome = Some(outcome.map(|answer| vec![answer.body]));
}

#[when(expr = "the caller aborts a {int} ms raw unary call after {int} ms")]
async fn when_aborted(world: &mut RawCallWorld, delay: u64, after: u64) {
    let abort = AbortFlag::new();
    let options = RawOptions {
        abort: Some(abort.clone()),
        ..RawOptions::default()
    };
    let envelope = read_envelope(SERVICE, "Delay");
    let aborter = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(after)).await;
        abort.abort();
    });
    let outcome = client(world)
        .unary(&envelope, int64_value(delay), options)
        .await;
    aborter.await.expect("the aborter ran");
    world.outcome = Some(outcome.map(|answer| vec![answer.body]));
}

#[when(expr = "the caller makes a raw unary call stating the header {string}")]
async fn when_header(world: &mut RawCallWorld, name: String) {
    let mut header = Vec::new();
    field(0x0a, name.as_bytes(), &mut header);
    field(0x12, b"1", &mut header);
    let mut envelope = read_envelope(SERVICE, "Read");
    field(0x22, &header, &mut envelope);
    let outcome = client(world)
        .unary(
            &envelope,
            string_value("refused").into(),
            RawOptions::default(),
        )
        .await;
    world.outcome = Some(outcome.map(|answer| vec![answer.body]));
}

/// Every message of an opened stream, or what ended it.
async fn drain(
    opened: Result<RawStream, api_bones_sdk::Error>,
) -> Result<Vec<Bytes>, api_bones_sdk::Error> {
    let stream = opened?;
    let mut seen = Vec::new();
    while let Some(item) = stream.next().await? {
        seen.push(item);
    }
    Ok(seen)
}

#[when(expr = "the caller reads a raw stream of {int} ticks to its end")]
async fn when_stream(world: &mut RawCallWorld, ticks: u64) {
    let opened = client(world)
        .stream(
            &read_envelope(SERVICE, "Watch"),
            int64_value(ticks),
            RawOptions::default(),
        )
        .await;
    world.outcome = Some(drain(opened).await);
}

#[when(expr = "the caller reads a raw stream of {int} ticks with a timeout of {int} ms")]
async fn when_stream_late(world: &mut RawCallWorld, ticks: u64, timeout: u64) {
    let opened = client(world)
        .stream(
            &read_envelope(SERVICE, "Watch"),
            int64_value(ticks),
            within(timeout),
        )
        .await;
    world.outcome = Some(drain(opened).await);
}

#[then(expr = "the raw call answers the message {string}")]
fn then_message(world: &mut RawCallWorld, value: String) {
    let answered = world
        .outcome
        .as_ref()
        .expect("no call made")
        .as_ref()
        .expect("the call failed");
    assert_eq!(answered, &[Bytes::from(string_value(&value))]);
}

#[then(expr = "the raw stream delivered {int} ticks in order")]
fn then_ticks(world: &mut RawCallWorld, ticks: usize) {
    let expected: Vec<Bytes> = (0..ticks)
        .map(|index| string_value(&format!("tick-{index}")).into())
        .collect();
    let answered = world
        .outcome
        .as_ref()
        .expect("no call made")
        .as_ref()
        .expect("the call failed");
    assert_eq!(answered, &expected);
}

#[then("the raw stream ended cleanly")]
fn then_clean_end(world: &mut RawCallWorld) {
    assert!(matches!(world.outcome, Some(Ok(_))), "no clean end");
}

#[then("the raw call fails with its budget elapsed")]
fn then_elapsed(world: &mut RawCallWorld) {
    let error = world
        .outcome
        .as_ref()
        .expect("no call made")
        .as_ref()
        .expect_err("the call did not fail");
    assert_eq!(error.code, CALL_BUDGET_ELAPSED, "{error:?}");
}

#[then("the raw call fails as canceled")]
fn then_canceled(world: &mut RawCallWorld) {
    let error = world
        .outcome
        .as_ref()
        .expect("no call made")
        .as_ref()
        .expect_err("the call did not fail");
    assert_eq!(error.code, CANCELED, "{error:?}");
}

#[then("the raw call is refused as an invalid argument")]
fn then_invalid(world: &mut RawCallWorld) {
    let error = world
        .outcome
        .as_ref()
        .expect("no call made")
        .as_ref()
        .expect_err("the call did not fail");
    assert_eq!(
        error.connect_code.as_wire(),
        "invalid_argument",
        "{error:?}"
    );
}

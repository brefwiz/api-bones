// SPDX-License-Identifier: MIT
//! Raw calls against the real test server.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_page::{PageOptions, RevisionCache};
use api_bones_sdk::call::raw::{
    BatchShape, GroupShape, ListShape, MergeShape, RawClient, RawCodec, RawGroup, RawOptions,
    RawProtocol,
};
use api_bones_sdk::call::{AbortFlag, CallEnv};
use api_bones_sdk::{CALL_BUDGET_ELAPSED, CANCELED, ListCall};
use api_bones_transport::HttpTransport;
use bytes::Bytes;
use futures_util::future::join_all;
use tokio::sync::oneshot;

/// Past the 30 s budget a Layer 2 call has.
const PAST_THE_BUDGET_MS: u64 = 31_000;

async fn client() -> RawClient {
    client_of(&CallEnv::anonymous()).await
}

async fn client_of(env: &CallEnv) -> RawClient {
    let (bound, url) = oneshot::channel();
    tokio::spawn(async move {
        api_bones_wasm_test_server::serve_announcing(|url| {
            // The receiver waits below.
            let _ = bound.send(url);
            Ok(())
        })
        .await
        .expect("serve");
    });
    let url = url.await.expect("the server binds");
    RawClient::new(env, &url).expect("a loopback client")
}

fn varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(value.to_le_bytes()[0] | 0x80);
        value >>= 7;
    }
    out.push(value.to_le_bytes()[0]);
}

fn field(number: u64, bytes: &[u8], out: &mut Vec<u8>) {
    varint(number << 3 | 2, out);
    varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

/// An encoded `CallEnvelope` of `bones.test.v1.Fetch/<method>`.
fn envelope(method: &str, headers: &[(&str, &str)]) -> Vec<u8> {
    envelope_of("bones.test.v1.Fetch", method, headers)
}

/// An encoded `CallEnvelope` of `<service>/<method>`.
fn envelope_of(service: &str, method: &str, headers: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    field(1, service.as_bytes(), &mut out);
    field(2, method.as_bytes(), &mut out);
    for (name, value) in headers {
        let mut header = Vec::new();
        field(1, name.as_bytes(), &mut header);
        field(2, value.as_bytes(), &mut header);
        field(4, &header, &mut out);
    }
    out
}

/// An encoded `Int64Value`.
fn int64(value: u64) -> Bytes {
    let mut out = vec![0x08];
    varint(value, &mut out);
    out.into()
}

/// An encoded `StringValue` of under 128 bytes; empty text is no field.
fn text(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    if !value.is_empty() {
        field(1, value.as_bytes(), &mut out);
    }
    out
}

fn within(timeout: Duration) -> RawOptions {
    RawOptions {
        timeout: Some(timeout),
        ..RawOptions::default()
    }
}

#[tokio::test]
async fn a_body_passes_through_on_every_codec_and_protocol() {
    let client = client().await;
    for protocol in [RawProtocol::Connect, RawProtocol::GrpcWeb] {
        for (codec, sent, answered) in [
            (RawCodec::Proto, int64(1), text("")),
            (
                RawCodec::Json,
                Bytes::from_static(b"\"1\""),
                b"\"\"".to_vec(),
            ),
        ] {
            let options = RawOptions {
                codec,
                protocol,
                ..RawOptions::default()
            };
            let answer = client
                .unary(&envelope("Delay", &[]), sent, options)
                .await
                .expect("the server answers");
            assert_eq!(answer.body.as_ref(), answered, "{codec:?} {protocol:?}");
        }
    }
}

#[tokio::test]
async fn a_stream_delivers_each_message_as_it_arrived() {
    let client = client().await;
    for protocol in [RawProtocol::Connect, RawProtocol::GrpcWeb] {
        let options = RawOptions {
            protocol,
            ..RawOptions::default()
        };
        let stream = client
            .stream(&envelope("Watch", &[]), int64(3), options)
            .await
            .expect("the stream opens");
        for index in 0..3 {
            let item = stream.next().await.expect("an item").expect("not the end");
            assert_eq!(item.as_ref(), text(&format!("tick-{index}")));
        }
        assert!(stream.next().await.expect("a clean end").is_none());
    }
}

#[tokio::test]
async fn a_timeout_bounds_a_unary_call_and_a_whole_stream() {
    let client = client().await;
    let error = client
        .unary(
            &envelope("Delay", &[]),
            int64(5_000),
            within(Duration::from_millis(100)),
        )
        .await
        .expect_err("late");
    assert_eq!(error.code, CALL_BUDGET_ELAPSED, "{error:?}");

    let stream = client
        .stream(
            &envelope("Watch", &[]),
            int64(1_000),
            within(Duration::from_millis(200)),
        )
        .await
        .expect("the stream opens");
    let error = loop {
        match stream.next().await {
            Ok(Some(_)) => {}
            Ok(None) => panic!("the stream outlived its timeout"),
            Err(error) => break error,
        }
    };
    assert_eq!(error.code, CALL_BUDGET_ELAPSED, "{error:?}");
}

#[tokio::test]
async fn an_abort_cancels_a_call() {
    let client = client().await;
    let abort = AbortFlag::new();
    let options = RawOptions {
        abort: Some(abort.clone()),
        ..RawOptions::default()
    };
    let envelope = envelope("Delay", &[]);
    let (answer, ()) = tokio::join!(client.unary(&envelope, int64(5_000), options), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        abort.abort();
    });
    assert_eq!(answer.expect_err("aborted").code, CANCELED);
}

#[tokio::test]
async fn a_call_with_no_timeout_outlives_the_budget_and_states_none() {
    let client = client().await;
    let answer = client
        .unary(
            &envelope("Delay", &[]),
            int64(PAST_THE_BUDGET_MS),
            RawOptions::default(),
        )
        .await
        .expect("unlimited");
    assert_eq!(answer.body.as_ref(), text(""));
}

#[tokio::test]
async fn a_stream_with_no_timeout_outlives_the_budget() {
    let client = client().await;
    let ticks = PAST_THE_BUDGET_MS / 20;
    let stream = client
        .stream(&envelope("Watch", &[]), int64(ticks), RawOptions::default())
        .await
        .expect("the stream opens");
    let mut seen = 0;
    while stream.next().await.expect("unlimited").is_some() {
        seen += 1;
    }
    assert_eq!(seen, ticks);
}

#[tokio::test]
async fn a_header_the_caller_may_not_state_is_refused() {
    let client = client().await;
    for name in [
        "authorization",
        "cookie",
        "x-csrf-token",
        "brefwiz-relayed-credential",
        "content-type",
        "connect-timeout-ms",
        "grpc-timeout",
        "traceparent",
    ] {
        let error = client
            .unary(
                &envelope("Delay", &[(name, "1")]),
                int64(1),
                RawOptions::default(),
            )
            .await
            .expect_err(name);
        assert!(
            error.span_error().starts_with("invalid_argument"),
            "{name}: {error:?}"
        );
    }
}

/// Fields no shape names, one of them an overlong varint: a re-encoded message
/// would not keep its bytes.
const UNSPLIT: &[u8] = &[0x38, 0x81, 0x00, 0x4d, 1, 2, 3, 4];

/// An encoded `CallEnvelope` of `bones.test.v1.Raw/<method>`.
fn raw(method: &str) -> Vec<u8> {
    raw_stating(method, &[])
}

/// [`raw`] with the headers the caller states.
fn raw_stating(method: &str, headers: &[(&str, &str)]) -> Vec<u8> {
    envelope_of("bones.test.v1.Raw", method, headers)
}

/// The bodies of the length-delimited fields of `message`, which holds no
/// field of another kind.
fn members(message: &[u8]) -> Vec<(u64, Vec<u8>)> {
    fn read(bytes: &[u8], at: &mut usize) -> u64 {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let byte = bytes[*at];
            *at += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                break;
            }
        }
        value
    }
    let mut at = 0;
    let mut held = Vec::new();
    while at < message.len() {
        let tag = read(message, &mut at);
        assert_eq!(tag & 7, 2, "a length-delimited field");
        let end = usize::try_from(read(message, &mut at)).expect("a length") + at;
        held.push((tag >> 3, message[at..end].to_vec()));
        at = end;
    }
    held
}

/// The request of `ids` under field 1, followed by the unsplit fields.
fn batch_of<S: AsRef<str>>(ids: &[S]) -> Bytes {
    let mut out = Vec::new();
    for id in ids {
        field(1, id.as_ref().as_bytes(), &mut out);
    }
    out.extend_from_slice(UNSPLIT);
    out.into()
}

/// The request the server receives for `ids`.
fn sent(ids: &[&str]) -> Vec<u8> {
    let mut out = UNSPLIT.to_vec();
    for id in ids {
        field(1, id.as_bytes(), &mut out);
    }
    out
}

/// The fields of `Raw/Batch`.
fn batch_shape() -> BatchShape {
    BatchShape {
        request_elements: 1,
        response_results: 1,
        result_key: Some(1),
        result_item: 2,
        result_error: 3,
    }
}

/// One outcome per element: the item, or the encoded `CallError`.
async fn batch(client: &RawClient, body: Bytes) -> Vec<Result<Vec<u8>, Vec<u8>>> {
    let chunk = client
        .batch(&raw("Batch"), body, batch_shape(), RawOptions::default())
        .await
        .expect("the batch is accepted");
    members(&chunk)
        .into_iter()
        .map(|(_, result)| match members(&result).pop() {
            Some((1, item)) => Ok(item),
            Some((2, error)) => Err(error),
            other => panic!("no outcome: {other:?}"),
        })
        .collect()
}

fn list(client: &RawClient, body: Bytes) -> ListCall<Bytes> {
    let shape = ListShape {
        request_page: 1,
        response_items: 1,
        response_page: 2,
    };
    client
        .list(
            &raw("List"),
            body,
            shape,
            RawOptions::default(),
            PageOptions::default(),
        )
        .expect("the list is accepted")
}

/// `message` holds `needle` somewhere in its bytes.
fn holds(message: &[u8], needle: &str) -> bool {
    message
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

/// The list request at `cursor`, followed by nothing: the page field.
fn page_field(cursor: &str) -> Vec<u8> {
    let mut page = Vec::new();
    field(1, cursor.as_bytes(), &mut page);
    let mut out = Vec::new();
    field(1, &page, &mut out);
    out
}

#[tokio::test]
async fn a_list_walks_every_page_and_keeps_the_unsplit_fields() {
    let client = client().await;
    let items = list(&client, Bytes::from_static(UNSPLIT))
        .collect_all()
        .await
        .expect("three pages");
    let resumed = |cursor| [UNSPLIT, &page_field(cursor)].concat();
    assert_eq!(items, [UNSPLIT.to_vec(), resumed("p2"), resumed("p3")]);
}

#[tokio::test]
async fn a_list_starts_at_the_cursor_its_request_states() {
    let client = client().await;
    let body = [page_field("p3").as_slice(), UNSPLIT].concat();
    let items = list(&client, body.clone().into())
        .collect_all()
        .await
        .expect("the last page");
    assert_eq!(items, [body]);
}

#[tokio::test]
async fn a_refused_cursor_fails_the_list() {
    let client = client().await;
    let error = list(&client, page_field("refused").into())
        .next()
        .await
        .expect_err("refused");
    assert!(
        error.span_error().starts_with("invalid_argument"),
        "{error:?}"
    );
}

/// Whether each page of the list was replayed from the revision cache, read by
/// a caller stating `language`, its items in field `response_items`.
async fn replayed(client: &RawClient, language: &str, response_items: u32) -> Vec<bool> {
    let shape = ListShape {
        request_page: 1,
        response_items,
        response_page: 2,
    };
    let list = client
        .list(
            &raw_stating("List", &[("accept-language", language)]),
            Bytes::from_static(UNSPLIT),
            shape,
            RawOptions::default(),
            PageOptions::default(),
        )
        .expect("the list is accepted");
    let mut pages = Vec::new();
    while let Some(page) = list.next().await.expect("a page") {
        pages.push(page.from_cache);
    }
    pages
}

#[tokio::test]
async fn a_list_is_replayed_only_under_the_headers_and_shape_that_cached_it() {
    let source = |_: CredentialAsk| async {
        Ok(Credential {
            identity: Identity {
                subject: "a".to_owned(),
                org: "org".to_owned(),
            },
            headers: Vec::new(),
        })
    };
    let env = CallEnv::new(source).with_revision_cache(RevisionCache::default());
    let client = client_of(&env).await;
    assert_eq!(replayed(&client, "fr", 1).await, [false; 3]);
    assert_eq!(replayed(&client, "fr", 1).await, [true; 3]);
    // The cache holds one list a caller, so each miss follows a hit.
    assert_eq!(replayed(&client, "de", 1).await, [false; 3]);
    assert_eq!(replayed(&client, "de", 1).await, [true; 3]);
    assert_eq!(replayed(&client, "de", 9).await, [false; 3]);
}

#[tokio::test]
async fn a_batch_sends_each_id_once_and_answers_in_request_order() {
    let client = client().await;
    let results = batch(&client, batch_of(&["w3", "w1", "w3"])).await;
    let first = Ok(sent(&["w3", "w1"]));
    assert_eq!(results, [first.clone(), Ok(b"w1".to_vec()), first]);
}

#[tokio::test]
async fn an_empty_batch_sends_no_request() {
    let client = client().await;
    assert_eq!(
        batch(&client, batch_of::<&str>(&[])).await,
        [] as [std::result::Result<Vec<u8>, Vec<u8>>; 0]
    );
}

#[tokio::test]
async fn a_batch_is_split_at_200_ids() {
    let client = client().await;
    let ids: Vec<String> = (0..450).map(|n| format!("w-{n}")).collect();
    let results = batch(&client, batch_of(&ids)).await;
    assert_eq!(results.len(), 450);
    for (first, count) in [(0, 200), (200, 200), (400, 50)] {
        let request = results[first].as_ref().expect("the echoed request");
        let held = members(&request[UNSPLIT.len()..]);
        assert_eq!(held.len(), count);
        assert_eq!(held[0].1, ids[first].as_bytes());
    }
    assert_eq!(results[449], Ok(b"w-449".to_vec()));
}

#[tokio::test]
async fn a_refused_id_fails_only_its_own_position() {
    let client = client().await;
    let long = "x".repeat(786_500);
    let results = batch(&client, batch_of(&["w1", "ghost", &long, "w2"])).await;
    assert!(results[0].is_ok());
    let unknown = results[1].as_ref().expect_err("ghost");
    assert!(holds(unknown, "no such widget"));
    let too_large = results[2].as_ref().expect_err("too large");
    assert!(holds(too_large, "BATCH_ITEM_TOO_LARGE"));
    assert_eq!(results[3], Ok(b"w2".to_vec()));
}

#[tokio::test]
async fn a_failed_request_fails_only_its_own_positions() {
    let client = client().await;
    let mut ids: Vec<String> = (0..450).map(|n| format!("w-{n}")).collect();
    ids[250] = "boom".to_owned();
    let results = batch(&client, batch_of(&ids)).await;
    for (position, result) in results.iter().enumerate() {
        assert_eq!(
            result.is_err(),
            (200..400).contains(&position),
            "{position}"
        );
    }
}

#[tokio::test]
async fn a_result_count_that_does_not_match_fails_the_request() {
    let client = client().await;
    let results = batch(&client, batch_of(&["w1", "short"])).await;
    assert_eq!(results.len(), 2);
    for result in results {
        assert!(holds(
            &result.expect_err("mismatch"),
            "BATCH_RESPONSE_MISMATCH"
        ));
    }
}

#[tokio::test]
async fn at_most_4_batch_requests_of_a_client_are_in_flight() {
    let client = client().await;
    let calls = (0..8).map(|n| batch(&client, batch_of(&[format!("slow-{n}")])));
    for results in join_all(calls).await {
        assert!(results[0].is_ok());
    }
    let peak = batch(&client, batch_of(&["w1", "peak"])).await;
    assert_eq!(peak[1], Ok(b"4".to_vec()));
}

#[tokio::test]
async fn a_batch_past_64_waiting_requests_is_refused() {
    let client = client().await;
    // 4 in flight, 64 waiting, one too many.
    let calls = (0..69).map(|n| batch(&client, batch_of(&[format!("slow-{n}")])));
    let answered = join_all(calls).await;
    let refused = answered
        .iter()
        .filter(|results| results[0].is_err())
        .count();
    assert_eq!(refused, 1);
}

/// `raw(method)`, stated free of side effects.
fn reading(method: &str) -> Vec<u8> {
    let mut out = raw(method);
    out.extend_from_slice(&[0x18, 1]);
    out
}

/// A Get of `id` (field 3) under `filter` (field 5).
fn wanted(id: &str, filter: &str) -> Bytes {
    let mut out = Vec::new();
    // The id last, as a Get that went through a window writes it.
    field(5, filter.as_bytes(), &mut out);
    field(3, id.as_bytes(), &mut out);
    out.into()
}

async fn get(client: &RawClient, id: &str, filter: &str) -> Result<Bytes, api_bones_sdk::Error> {
    get_with(client, id, filter, RawOptions::default()).await
}

async fn get_with(
    client: &RawClient,
    id: &str,
    filter: &str,
    options: RawOptions,
) -> Result<Bytes, api_bones_sdk::Error> {
    let shape = MergeShape {
        request_id: 3,
        batch: batch_shape(),
        carried: vec![(5, 6)],
    };
    client
        .merged(
            &reading("Get"),
            &reading("Batch"),
            wanted(id, filter),
            shape,
            options,
        )
        .await
}

#[tokio::test]
async fn an_aborted_get_leaves_the_others_running() {
    let client = client().await;
    let abort = AbortFlag::new();
    let options = RawOptions {
        abort: Some(abort.clone()),
        ..RawOptions::default()
    };
    // The server holds a slow id past the abort.
    let (kept, aborted, ()) = tokio::join!(
        get(&client, "slow-a", "blue"),
        get_with(&client, "b", "blue", options),
        async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            abort.abort();
        }
    );
    assert_eq!(aborted.expect_err("aborted").code, CANCELED);
    let request = members(&kept.expect("answered"));
    assert_eq!(request.len(), 3, "the filter and both ids");
    assert_eq!(request[2].1, b"b");
}

#[tokio::test]
async fn a_lone_get_is_sent_as_the_single_call() {
    let client = client().await;
    let answer = get(&client, "a", "blue").await.expect("answered");
    assert_eq!(answer, wanted("a", "blue"));
}

#[tokio::test]
async fn clones_over_two_transports_send_their_gets_apart() {
    let client = client().await;
    let first = client.clone().over(HttpTransport::h2c());
    let second = client.over(HttpTransport::h2c());
    let (one, other) = tokio::join!(get(&first, "a", "blue"), get(&second, "b", "blue"));
    // A lone Get is echoed as sent; a merged one answers with the batch request.
    assert_eq!(one.expect("answered"), wanted("a", "blue"));
    assert_eq!(other.expect("answered"), wanted("b", "blue"));
}

#[tokio::test]
async fn gets_of_one_tick_travel_in_one_batch() {
    let client = client().await;
    let answers = join_all(["a", "b", "ghost", "a"].map(|id| get(&client, id, "blue"))).await;
    // The first result of a batch answers with the batch request.
    let sent = answers[0].as_ref().expect("answered");
    let held = |number, value: &str| (number, value.as_bytes().to_vec());
    assert_eq!(
        members(sent),
        [
            held(6, "blue"),
            held(1, "a"),
            held(1, "b"),
            held(1, "ghost")
        ]
    );
    assert_eq!(answers[1].as_ref().expect("answered"), "b".as_bytes());
    assert_eq!(
        answers[2].as_ref().expect_err("missing").message,
        "no such widget"
    );
    assert_eq!(answers[3].as_ref().expect("answered"), sent);
}

#[tokio::test]
async fn gets_past_200_ids_travel_in_a_second_batch_while_the_first_is_held() {
    let client = client().await;
    // One slow id in each batch: the server holds both.
    let ids: Vec<String> = (0..250)
        .map(|n| match n {
            1 | 201 => format!("slow-{n}"),
            _ => format!("w-{n}"),
        })
        .collect();
    let answers = join_all(ids.iter().map(|id| get(&client, id, "blue"))).await;
    for (first, count) in [(0, 200), (200, 50)] {
        let request = members(answers[first].as_ref().expect("the echoed request"));
        assert_eq!(request.len(), count + 1, "the filter and the ids");
        assert_eq!(request[1].1, ids[first].as_bytes());
    }
    assert_eq!(
        answers[249].as_ref().expect("answered"),
        ids[249].as_bytes()
    );
    let peak = batch(&client, batch_of(&["w1", "peak"])).await;
    assert_eq!(peak[1], Ok(b"2".to_vec()));
}

#[tokio::test]
async fn gets_past_the_byte_limit_travel_in_a_second_request() {
    let client = client().await;
    // Two of these fit one request, three do not.
    let ids = ["a", "b", "c"].map(|id| id.repeat(270_000));
    let answers = join_all(ids.iter().map(|id| get(&client, id, "blue"))).await;
    let request = members(answers[0].as_ref().expect("the echoed request"));
    assert_eq!(request.len(), 3, "the filter and two ids");
    assert_eq!(answers[1].as_ref().expect("answered"), ids[1].as_bytes());
    assert_eq!(
        answers[2].as_ref().expect("asked alone"),
        &wanted(&ids[2], "blue")
    );
}

#[tokio::test]
async fn a_duplicate_id_does_not_count_towards_the_200_of_a_batch() {
    let client = client().await;
    let mut ids: Vec<String> = (0..199).map(|n| format!("w-{n}")).collect();
    ids.push("w-1".to_owned());
    ids.push("w-199".to_owned());
    let answers = join_all(ids.iter().map(|id| get(&client, id, "blue"))).await;
    let request = members(answers[0].as_ref().expect("the echoed request"));
    assert_eq!(request.len(), 201, "the filter and 200 ids");
    assert_eq!(answers[199].as_ref().expect("answered"), "w-1".as_bytes());
    assert_eq!(answers[200].as_ref().expect("answered"), "w-199".as_bytes());
}

#[tokio::test]
async fn gets_under_different_credentials_are_never_merged() {
    // One identity, a new token at every read.
    let reads = Arc::new(AtomicUsize::new(0));
    let source = move |_: CredentialAsk| {
        let token = reads.fetch_add(1, Ordering::SeqCst);
        async move {
            Ok(Credential {
                identity: Identity {
                    subject: "a".to_owned(),
                    org: "org".to_owned(),
                },
                headers: vec![(
                    "authorization".to_owned(),
                    format!("Bearer {token}").into_bytes(),
                )],
            })
        }
    };
    let client = client_of(&CallEnv::new(source)).await;
    let (a, b) = tokio::join!(get(&client, "a", "blue"), get(&client, "b", "blue"));
    assert_eq!(a.expect("answered"), wanted("a", "blue"));
    assert_eq!(b.expect("answered"), wanted("b", "blue"));
}

#[tokio::test]
async fn gets_that_differ_beyond_their_id_are_not_merged() {
    let client = client().await;
    let (blue, red) = tokio::join!(get(&client, "a", "blue"), get(&client, "b", "red"));
    assert_eq!(blue.expect("answered"), wanted("a", "blue"));
    assert_eq!(red.expect("answered"), wanted("b", "red"));
}

/// The first page of each of `ids`, under the carried field `open`.
async fn grouped(client: &RawClient, ids: &[&str]) -> Vec<RawGroup> {
    let shape = GroupShape {
        request_elements: 1,
        response_groups: 1,
        group_key: 1,
        group_items: 2,
        group_page: 3,
        group_error: 4,
        list_parent: 2,
        list: ListShape {
            request_page: 1,
            response_items: 1,
            response_page: 2,
        },
        carried: vec![(5, 5)],
    };
    let mut body = Vec::new();
    for id in ids {
        field(1, id.as_bytes(), &mut body);
    }
    field(5, b"open", &mut body);
    Box::pin(client.grouped(
        &raw("BatchList"),
        &raw("List"),
        body.into(),
        shape,
        RawOptions::default(),
        PageOptions::default(),
    ))
    .await
    .expect("the batch is answered")
}

#[tokio::test]
async fn a_grouped_list_continues_each_parent_through_the_single_list() {
    let client = client().await;
    let groups = grouped(&client, &["a", "ghost", "a"]).await;
    let parents: Vec<&str> = groups.iter().map(|group| group.parent.as_str()).collect();
    assert_eq!(parents, ["a", "ghost", "a"]);
    for (at, group) in groups.into_iter().enumerate() {
        if at == 1 {
            assert!(group.outcome.is_err(), "a refused parent has no list");
            continue;
        }
        let items = group
            .outcome
            .expect("a list")
            .collect_all()
            .await
            .expect("every page is read");
        assert_eq!(items.len(), 3, "the batch's page and two more");
        assert_eq!(items[0].as_ref(), b"a");
        for continued in &items[1..] {
            assert!(holds(continued, "a"));
            assert!(holds(continued, "open"), "a carried field is kept");
        }
    }
}

thread_local! {
    static LOGGED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

struct Logged;

impl std::io::Write for Logged {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOGGED.with_borrow_mut(|held| held.extend_from_slice(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Keeps the events of each test's thread, where its runtime and calls run.
fn keep_events() {
    static SUBSCRIBED: Once = Once::new();
    SUBSCRIBED.call_once(|| {
        tracing_subscriber::fmt()
            .with_writer(|| Logged)
            .with_ansi(false)
            .without_time()
            .init();
    });
}

/// The fields of each completion event of this thread so far.
fn completions() -> Vec<Vec<String>> {
    String::from_utf8(LOGGED.take())
        .expect("utf-8")
        .lines()
        .filter(|line| line.contains("batch request ended"))
        .map(|line| line.split_whitespace().map(str::to_owned).collect())
        .collect()
}

/// The one completion event of this thread states every one of `fields`.
fn completed_once(fields: &[&str]) {
    let records = completions();
    assert_eq!(records.len(), 1, "{records:?}");
    for field in fields {
        assert!(
            records[0].iter().any(|held| held == field),
            "{field} is not in {records:?}"
        );
    }
}

#[tokio::test]
async fn an_explicit_batch_request_is_recorded() {
    keep_events();
    let client = client().await;
    batch(&client, batch_of(&["w1", "ghost", "w1"])).await;
    let bytes = format!("bones.batch.bytes={}", sent(&["w1", "ghost"]).len());
    completed_once(&[
        "rpc.method=\"bones.test.v1.Raw/Batch\"",
        "bones.batch.single_method=\"\"",
        "bones.batch.requested=3",
        "bones.batch.items=2",
        "bones.batch.calls=1",
        "bones.batch.chunk_index=0",
        "bones.batch.chunks=1",
        &bytes,
        "bones.batch.item_errors=1",
        "bones.batch.outcome=\"ok\"",
    ]);
}

#[tokio::test]
async fn a_grouped_list_request_is_recorded() {
    keep_events();
    let client = client().await;
    grouped(&client, &["a", "ghost", "a"]).await;
    completed_once(&[
        "rpc.method=\"bones.test.v1.Raw/BatchList\"",
        "bones.batch.single_method=\"bones.test.v1.Raw/List\"",
        "bones.batch.requested=3",
        "bones.batch.items=2",
        "bones.batch.calls=1",
        "bones.batch.item_errors=1",
        "bones.batch.outcome=\"ok\"",
    ]);
}

#[tokio::test]
async fn merged_gets_are_recorded_as_one_request_and_a_lone_get_as_none() {
    keep_events();
    let client = client().await;
    get(&client, "a", "blue").await.expect("answered");
    assert_eq!(completions(), [] as [Vec<String>; 0]);
    let answers = join_all(["a", "b", "a"].map(|id| get(&client, id, "blue"))).await;
    let request = answers[0].as_ref().expect("the echoed request");
    let bytes = format!("bones.batch.bytes={}", request.len());
    completed_once(&[
        "rpc.method=\"bones.test.v1.Raw/Batch\"",
        "bones.batch.single_method=\"bones.test.v1.Raw/Get\"",
        "bones.batch.requested=3",
        "bones.batch.items=2",
        "bones.batch.calls=3",
        &bytes,
        "bones.batch.outcome=\"ok\"",
    ]);
}

#[tokio::test]
async fn a_mismatched_answer_is_recorded_as_a_mismatch() {
    keep_events();
    let client = client().await;
    batch(&client, batch_of(&["w1", "short"])).await;
    completed_once(&[
        "bones.batch.item_errors=0",
        "bones.batch.outcome=\"mismatch\"",
    ]);
}

#[tokio::test]
async fn an_aborted_batch_request_is_recorded_as_cancelled() {
    keep_events();
    let client = client().await;
    let abort = AbortFlag::new();
    let options = RawOptions {
        abort: Some(abort.clone()),
        ..RawOptions::default()
    };
    let envelope = raw("Batch");
    // The server holds a slow id past the abort.
    let call = client.batch(&envelope, batch_of(&["slow-0"]), batch_shape(), options);
    let (_, ()) = tokio::join!(call, async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        abort.abort();
    });
    completed_once(&["bones.batch.outcome=\"cancelled\""]);
}

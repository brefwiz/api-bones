// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Hand-built scenario programs run through both backends against the real
//! fixture: the paths the committed goldens do not reach (unknown handles,
//! refused ops, the failure texts of the interpreter and of its
//! expectations). Every green program is held to the other backend's outcomes
//! and to explicit expected values.

use std::sync::{Arc, Mutex};

use crate::common::{Kind, Ran, on_big_stack, program, run};
use api_bones_sdk_interp::Failure;
use api_bones_sdk_testkit::golden::Golden;
use serde_json::{Value, json};

const GET_WIDGET_SPAN: &str = "contract.v1.WidgetsService/GetWidget";
const LIST_SPAN: &str = "contract.v1.NumbersService/ListNoSideEffects";
const FAILING: &str = "the failing step";

type Pair = (Ran, Ran);

fn runs(steps: Vec<Value>) -> Pair {
    let scenario = Arc::new(program(json!({
        "slug": "interp_programs",
        "title": "a hand-built program",
        "line": 1,
        "steps": Value::Array(steps),
    })));
    let slot: Arc<Mutex<Option<Pair>>> = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&slot);
    on_big_stack(move || async move {
        let direct = run(Kind::Direct, &scenario).await;
        let ffi = run(Kind::Ffi, &scenario).await;
        *sink.lock().expect("the slot locks") = Some((direct, ffi));
    });
    let ran = slot.lock().expect("the slot locks").take();
    ran.expect("both runs finished")
}

fn green(ran: Ran, lane: &str) -> Golden {
    let golden = ran
        .run
        .unwrap_or_else(|failure| panic!("{lane} failed: {failure:?}"));
    ran.closed
        .unwrap_or_else(|error| panic!("{lane} did not close: {error}"));
    golden
}

fn pair(steps: Vec<Value>) -> (Golden, Golden) {
    let (direct, ffi) = runs(steps);
    (green(direct, "direct"), green(ffi, "ffi"))
}

/// Runs the program through both backends, holds their outcomes equal step by
/// step and returns the direct golden.
fn parity(steps: Vec<Value>) -> Golden {
    let (direct, ffi) = pair(steps);
    assert_eq!(direct.steps.len(), ffi.steps.len());
    for (d, f) in direct.steps.iter().zip(&ffi.steps) {
        assert_eq!(
            d.outcome, f.outcome,
            "step `{}` differs between the backends",
            d.text
        );
    }
    direct
}

fn fails(steps: Vec<Value>) -> (Failure, Failure) {
    let (direct, ffi) = runs(steps);
    (
        direct.run.expect_err("the direct run is red"),
        ffi.run.expect_err("the ffi run is red"),
    )
}

fn outcome<'a>(golden: &'a Golden, id: &str) -> &'a Value {
    golden
        .steps
        .iter()
        .find_map(|step| step.outcome.get(id))
        .unwrap_or_else(|| panic!("no step gave the outcome `{id}`"))
}

fn step(kind: &str, text: &str, ops: &Value) -> Value {
    json!({"text": text, "kind": kind, "ops": ops})
}

fn fx(text: &str, op: &Value) -> Value {
    step("fixture", text, &json!([{"op": "fixture", "json": op}]))
}

fn sdk(text: &str, ops: &Value) -> Value {
    step("sdk", text, ops)
}

fn ada() -> Value {
    step(
        "host",
        "the SDK caller is `ada` of `acme`",
        &json!([{"op": "host.caller", "subject": "ada", "org": "acme"}]),
    )
}

fn numbers() -> Value {
    fx(
        "the numbers server has the pages `1,2|3,4|5`",
        &json!({"op": "pages", "pages": [[1, 2], [3, 4], [5]]}),
    )
}

fn widget(id: &str, name: &str) -> Value {
    fx(
        &format!("the widgets server has the widget `{id}`"),
        &json!({"op": "widget", "id": id, "name": name}),
    )
}

fn open() -> Value {
    sdk(
        "the caller opens the SDK",
        &json!([{"op": "open", "id": "o1", "base": "server"}]),
    )
}

fn list() -> Value {
    sdk(
        "the caller opens the numbers list",
        &json!([
            {"op": "list.open", "id": "o2", "sdk": "o1", "client": "numbers",
             "method": "list", "args": {}},
            {"op": "list.span", "id": "o3", "of": "o2"},
        ]),
    )
}

fn numbers_list() -> Vec<Value> {
    vec![numbers(), ada(), open(), list()]
}

fn next(id: &str, of: &str) -> Value {
    sdk(
        "the caller reads the next page",
        &json!([{"op": "list.next", "id": id, "of": of}]),
    )
}

fn get_widget(id: &str, widget_id: &str) -> Value {
    sdk(
        "the caller gets the widget",
        &json!([{"op": "call", "id": id, "sdk": "o1", "client": "widgets",
                 "method": "get_widget", "args": {"id": widget_id}}]),
    )
}

fn assert_direct_refusal(golden: &Golden, id: &str, message: &str) {
    let refusal = &outcome(golden, id)["refusal"];
    assert_eq!(refusal["class"], "call", "{id}");
    assert_eq!(refusal["connect"], "invalid_argument", "{id}");
    assert_eq!(refusal["message"], message, "{id}");
}

fn assert_ffi_refusal(golden: &Golden, id: &str, code: &str, message: &str) {
    let refusal = &outcome(golden, id)["refusal"];
    assert_eq!(refusal["class"], "call", "{id}");
    assert_eq!(refusal["code"], code, "{id}");
    assert_eq!(refusal["connect"], "failed_precondition", "{id}");
    assert_eq!(refusal["message"], message, "{id}");
}

fn assert_fails(prelude: &[Value], ops: &Value, text: &str) {
    let mut steps = prelude.to_vec();
    steps.push(sdk(FAILING, ops));
    let (direct, ffi) = fails(steps);
    for (lane, failure) in [("direct", direct), ("ffi", ffi)] {
        assert_eq!(failure.step, FAILING, "{lane}");
        assert!(
            failure.text.contains(text),
            "{lane}: `{}` lacks `{text}`",
            failure.text
        );
    }
}

#[test]
fn a_list_is_read_page_by_page_to_its_end() {
    let reads: Vec<Value> = ["o4", "o5", "o6", "o7"]
        .iter()
        .map(|id| next(id, "o2"))
        .collect();
    let judged = sdk(
        "the reads are judged",
        &json!([
            {"op": "expect.pages", "of": "o2", "eq": [[1, 2], [3, 4], [5]]},
            {"op": "expect.items", "of": "o2", "eq": [1, 2, 3, 4, 5]},
            {"op": "expect.over", "of": "o2"},
            {"op": "expect.page", "of": "o4", "numbers": [1, 2], "has_next": true},
            {"op": "expect.page", "of": "o6", "numbers": [5], "has_next": false},
            {"op": "expect.from_cache", "of": "o2", "is": "none"},
            {"op": "expect.span", "of": "o3", "is": "present"},
            {"op": "expect.no_error", "of": "o4"},
            {"op": "expect.tracer",
             "spans": [{"name": LIST_SPAN, "count": 3, "under": "o3"}],
             "all_ended": "any"},
        ]),
    );
    let golden = parity([numbers_list(), reads, vec![judged]].concat());
    assert_eq!(outcome(&golden, "o4")["page"]["items"], json!([1, 2]));
    assert_eq!(outcome(&golden, "o4")["page"]["has_next"], json!(true));
    assert_eq!(outcome(&golden, "o7")["kind"], "end");
}

#[test]
fn a_first_page_read_twice_is_refused_as_read_started() {
    let reads = sdk(
        "the caller reads the first page twice",
        &json!([
            {"op": "list.first_page", "id": "o4", "of": "o2"},
            {"op": "list.first_page", "id": "o5", "of": "o2"},
            {"op": "expect.page", "of": "o4", "numbers": [1, 2], "has_next": true},
            {"op": "expect.error", "of": "o5", "code": "READ_STARTED"},
        ]),
    );
    let count = fx(
        "the server saw one request",
        &json!({"op": "count", "eq": 1}),
    );
    let leave = sdk(
        "the caller cancels the list and drops it",
        &json!([
            {"op": "list.cancel", "of": "o2"},
            {"op": "release", "gc": false},
        ]),
    );
    let golden = parity([numbers_list(), vec![reads, count, leave]].concat());
    let refusal = &outcome(&golden, "o5")["refusal"];
    assert_eq!(refusal["code"], "READ_STARTED");
    assert_eq!(refusal["connect"], "failed_precondition");
}

#[test]
fn a_walk_by_items_leaves_after_the_items_it_took() {
    let walk = sdk(
        "the caller walks three items and leaves",
        &json!([
            {"op": "walk", "id": "o4", "of": "o2", "by": "items",
             "leave_after": 3, "scoped": "none"},
            {"op": "expect.items", "of": "o2", "eq": [1, 2, 3]},
            {"op": "expect.pages", "of": "o2", "eq": [[1, 2]]},
        ]),
    );
    let golden = parity([numbers_list(), vec![walk]].concat());
    let walked = outcome(&golden, "o4");
    assert_eq!(walked["items"], json!([1, 2, 3]));
    assert_eq!(walked["over"], json!(false));
    assert_eq!(walked["pages"].as_array().map(Vec::len), Some(1));
}

#[test]
fn a_walk_by_pages_reads_to_the_end() {
    let walk = sdk(
        "the caller walks the pages",
        &json!([
            {"op": "walk", "id": "o4", "of": "o2", "by": "pages", "scoped": "none"},
            {"op": "expect.no_error", "of": "o4"},
            {"op": "expect.over", "of": "o2"},
            {"op": "expect.items", "of": "o2", "eq": [1, 2, 3, 4, 5]},
        ]),
    );
    let golden = parity([numbers_list(), vec![walk]].concat());
    let walked = outcome(&golden, "o4");
    assert_eq!(walked["items"], json!([1, 2, 3, 4, 5]));
    assert_eq!(walked["over"], json!(true));
    assert_eq!(walked["pages"].as_array().map(Vec::len), Some(3));
}

#[test]
fn a_list_asked_to_fetch_ahead_reads_one_page_ahead() {
    let list = sdk(
        "the caller opens a list without fetching ahead, then asks to fetch ahead",
        &json!([
            {"op": "list.open", "id": "o2", "sdk": "o1", "client": "numbers",
             "method": "list", "args": {}, "prefetch": 0},
            {"op": "list.span", "id": "o3", "of": "o2"},
            {"op": "list.with_prefetch", "of": "o2", "pages": 1},
        ]),
    );
    let settle = step(
        "fixture",
        "the server is quiet",
        &json!([{"op": "gate.settle", "quiet_ms": 200}]),
    );
    let judged = sdk(
        "the pages are judged",
        &json!([{"op": "expect.pages", "of": "o2", "eq": [[1, 2]]}]),
    );
    let count = fx(
        "the server saw two requests",
        &json!({"op": "count", "eq": 2}),
    );
    let steps = vec![
        numbers(),
        ada(),
        open(),
        list,
        next("o4", "o2"),
        settle,
        judged,
        count,
    ];
    let golden = parity(steps);
    assert_eq!(outcome(&golden, "o4")["page"]["items"], json!([1, 2]));
}

#[test]
fn a_list_cancelled_while_a_page_is_pending_is_refused_as_canceled() {
    let delay = fx(
        "each page takes 500 ms",
        &json!({"op": "page_delay", "ms": 500}),
    );
    let pending = step(
        "fixture",
        "a read of the next page is pending",
        &json!([
            {"op": "gate.hold", "nth": 1},
            {"op": "spawn", "id": "o4",
             "run": {"op": "list.next", "id": "o5", "of": "o2"}},
            {"op": "gate.await_held"},
        ]),
    );
    let cancel = sdk(
        "the caller cancels the list",
        &json!([{"op": "list.cancel", "of": "o2"}]),
    );
    let joined = sdk(
        "the pending read is refused",
        &json!([
            {"op": "gate.release"},
            {"op": "join", "id": "o6", "of": "o4"},
            {"op": "expect.error", "of": "o6", "code": "CANCELED"},
            {"op": "expect.tracer",
             "spans": [{"name": "", "count": 1, "status": "unset", "span": "o3"}]},
        ]),
    );
    let steps = [
        vec![numbers(), delay, ada(), open(), list()],
        vec![pending, cancel, joined],
    ]
    .concat();
    let golden = parity(steps);
    assert_eq!(outcome(&golden, "o4")["kind"], "pending");
    assert_eq!(outcome(&golden, "o6")["refusal"]["code"], "CANCELED");
}

fn parts(expire: bool) -> Vec<Value> {
    let mut steps = vec![
        widget("w1", "Anvil"),
        fx(
            "the widget has parts",
            &json!({"op": "parts", "widget": "w1",
                    "pages": [["bolt"], ["nut"], ["washer"]]}),
        ),
    ];
    if expire {
        steps.push(fx(
            "the cursor of part page 3 is expired",
            &json!({"op": "expire_cursor", "service": "widgets", "page": 3}),
        ));
    }
    steps.extend([
        ada(),
        open(),
        sdk(
            "the caller walks the parts of the widget",
            &json!([
                {"op": "list.open", "id": "o2", "sdk": "o1", "client": "widgets",
                 "method": "list_widget_parts", "args": {"widget_id": "w1"}},
                {"op": "list.span", "id": "o3", "of": "o2"},
                {"op": "walk", "id": "o4", "of": "o2", "by": "pages", "scoped": "none"},
            ]),
        ),
    ]);
    steps
}

#[test]
fn the_parts_of_a_widget_are_walked_to_the_end() {
    let judged = sdk(
        "the parts are judged",
        &json!([
            {"op": "expect.items", "of": "o2", "eq": ["bolt", "nut", "washer"]},
            {"op": "expect.over", "of": "o2"},
        ]),
    );
    let golden = parity([parts(false), vec![judged]].concat());
    assert_eq!(
        outcome(&golden, "o4")["items"],
        json!(["bolt", "nut", "washer"])
    );
    assert_eq!(outcome(&golden, "o4")["refusal"], Value::Null);
}

#[test]
fn an_expired_part_cursor_ends_the_walk_with_a_page_error() {
    let judged = sdk(
        "the walk is judged",
        &json!([
            {"op": "expect.pages", "of": "o2", "eq": [["bolt"], ["nut"]]},
            {"op": "expect.error", "of": "o4", "class": "page",
             "kind": "cursor_expired", "pages": 2, "items": 2},
        ]),
    );
    let golden = parity([parts(true), vec![judged]].concat());
    let refusal = &outcome(&golden, "o4")["refusal"];
    assert_eq!(refusal["class"], "page");
    assert_eq!(refusal["code"], "CURSOR_EXPIRED");
    assert_eq!(refusal["delivered_pages"], json!(2));
}

#[test]
fn a_call_inside_a_caller_trace_continues_it() {
    let trace = step(
        "host",
        "the caller is inside a trace",
        &json!([{"op": "host.trace",
                 "trace": "0af7651916cd43dd8448eb211c80319c",
                 "span": "b7ad6b7169203331"}]),
    );
    let call = sdk(
        "the caller gets the widget inside the trace",
        &json!([{"op": "call", "id": "o2", "sdk": "o1", "client": "widgets",
                 "method": "get_widget", "args": {"id": "w1"},
                 "trace": "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"}]),
    );
    let judged = sdk(
        "the call and its spans are judged",
        &json!([
            {"op": "expect.value", "of": "o2", "fields": {"id": "w1", "name": "Anvil"}},
            {"op": "expect.no_error", "of": "o2"},
            {"op": "expect.tracer",
             "spans": [{"name": GET_WIDGET_SPAN, "count": 2, "status": "ok"}],
             "all_ended": "ok", "carried": true},
        ]),
    );
    let in_trace = fx(
        "the request carried the trace",
        &json!({"op": "traceparent_in", "trace": "0af7651916cd43dd8448eb211c80319c",
                "not_span": "b7ad6b7169203331"}),
    );
    let valid = fx(
        "every traceparent is valid",
        &json!({"op": "traceparent_valid"}),
    );
    let steps = vec![
        widget("w1", "Anvil"),
        ada(),
        trace,
        open(),
        call,
        judged,
        in_trace,
        valid,
    ];
    let golden = parity(steps);
    assert_eq!(outcome(&golden, "o2")["fields"]["name"], "Anvil");
}

#[test]
fn calls_run_concurrently_and_spawned() {
    let concurrent = sdk(
        "the caller gets the widget four times at once",
        &json!([
            {"op": "call.concurrent", "id": "o2", "sdk": "o1", "client": "widgets",
             "method": "get_widget", "args": {"id": "w1"}, "n": 4},
            {"op": "expect.values", "of": "o2", "each": {"id": "w1", "name": "Anvil"}},
        ]),
    );
    let spawned = sdk(
        "the caller spawns a call and joins it",
        &json!([
            {"op": "spawn", "id": "o3",
             "run": {"op": "call", "id": "o4", "sdk": "o1", "client": "widgets",
                     "method": "get_widget", "args": {"id": "w1"}}},
            {"op": "join", "id": "o5", "of": "o3"},
            {"op": "expect.value", "of": "o5", "fields": {"name": "Anvil"}},
        ]),
    );
    let forgotten = step(
        "host",
        "the host forgets what it saw",
        &json!([
            {"op": "host.forget"},
            {"op": "expect.host", "told": 0, "refreshed": 0},
            {"op": "expect.tracer", "spans": [{"name": GET_WIDGET_SPAN, "count": 0}]},
        ]),
    );
    let steps = vec![
        widget("w1", "Anvil"),
        ada(),
        open(),
        concurrent,
        spawned,
        forgotten,
    ];
    let golden = parity(steps);
    assert_eq!(
        outcome(&golden, "o2")["of"].as_array().map(Vec::len),
        Some(4)
    );
    assert_eq!(outcome(&golden, "o3")["kind"], "pending");
    assert_eq!(outcome(&golden, "o5")["fields"]["id"], "w1");
}

#[test]
fn a_concurrent_call_per_entry_answers_its_own_widget_in_the_order_of_the_entries() {
    let each = sdk(
        "the caller gets two widgets at once",
        &json!([
            {"op": "call.each", "id": "o2", "sdk": "o1", "client": "widgets",
             "method": "get_widget", "each": [{"id": "w2"}, {"id": "w1"}]},
            {"op": "expect.values", "of": "o2", "each": {},
             "in_order": [{"id": "w2", "name": "Bolt"}, {"id": "w1", "name": "Anvil"}]},
        ]),
    );
    let steps = vec![
        widget("w1", "Anvil"),
        widget("w2", "Bolt"),
        ada(),
        open(),
        each,
    ];
    let golden = parity(steps);
    assert_eq!(outcome(&golden, "o2")["of"][0]["fields"]["id"], "w2");
    assert_eq!(outcome(&golden, "o2")["of"][1]["fields"]["id"], "w1");
}

#[test]
fn a_batch_delivers_its_widgets_in_request_order() {
    let batch = sdk(
        "the caller gets two widgets in one batch",
        &json!([
            {"op": "batch.open", "id": "o2", "sdk": "o1", "ids": ["w1", "w2"]},
            {"op": "batch.read", "id": "o3", "of": "o2"},
            {"op": "expect.batch", "of": "o3", "in_order": true,
             "eq": [{"id": "w1", "name": "Anvil"}, {"id": "w2", "name": "Bolt"}]},
            {"op": "expect.batch", "of": "o3", "in_order": false,
             "eq": [{"id": "w2", "name": "Bolt"}, {"id": "w1", "name": "Anvil"}]},
        ]),
    );
    let steps = vec![
        widget("w1", "Anvil"),
        widget("w2", "Bolt"),
        ada(),
        open(),
        batch,
    ];
    let golden = parity(steps);
    let answers = outcome(&golden, "o3")["of"].as_array().expect("answers");
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[1]["fields"]["name"], "Bolt");
}

fn watch(ticks: u32) -> Vec<Value> {
    vec![
        fx(
            "the events server streams ticks",
            &json!({"op": "ticks", "count": ticks}),
        ),
        ada(),
        open(),
        sdk(
            "the caller watches the events",
            &json!([{"op": "watch.open", "id": "o2", "sdk": "o1", "ticks": ticks}]),
        ),
    ]
}

#[test]
fn a_watch_is_read_tick_by_tick_to_its_end() {
    let reads = sdk(
        "the caller reads every tick",
        &json!([
            {"op": "watch.next", "id": "o3", "of": "o2"},
            {"op": "watch.next", "id": "o4", "of": "o2"},
            {"op": "watch.next", "id": "o5", "of": "o2"},
            {"op": "watch.next", "id": "o6", "of": "o2"},
            {"op": "expect.ticks", "of": "o2", "eq": [0, 1, 2]},
            {"op": "expect.over", "of": "o2"},
        ]),
    );
    let golden = parity([watch(3), vec![reads]].concat());
    assert_eq!(outcome(&golden, "o3")["value"], json!(0));
    assert_eq!(outcome(&golden, "o5")["value"], json!(2));
    assert_eq!(outcome(&golden, "o6")["kind"], "end");
}

#[test]
fn leaving_a_watch_early_releases_it() {
    let leave = sdk(
        "the caller leaves after two ticks",
        &json!([
            {"op": "watch.collect", "id": "o3", "of": "o2", "leave_after": 2},
            {"op": "expect.ticks", "of": "o2", "eq": [0, 1]},
            {"op": "watch.next", "id": "o4", "of": "o2"},
            {"op": "expect.over", "of": "o2"},
        ]),
    );
    let golden = parity([watch(5), vec![leave]].concat());
    assert_eq!(outcome(&golden, "o3")["ticks"], json!([0, 1]));
    assert_eq!(outcome(&golden, "o4")["kind"], "end");
}

#[test]
fn the_static_functions_answer_what_they_are_given() {
    let statics = sdk(
        "the caller calls the static functions",
        &json!([
            {"op": "sync", "id": "o1", "function": "clamp",
             "args": {"value": 50, "low": 1, "high": 10}},
            {"op": "sync", "id": "o2", "function": "clamp",
             "args": {"value": 5, "low": 1, "high": 10}},
            {"op": "sync", "id": "o3", "function": "max_page_size", "args": {}},
            {"op": "sync", "id": "o4", "function": "echo_fields",
             "args": {"name": "ada", "quantity": 7, "active": true, "ratio": 2.5,
                      "offset": "-42", "note": "kept", "limit": -3,
                      "serial": "9007199254740993"}},
            {"op": "expect.static", "of": "o1", "eq": 10},
            {"op": "expect.static", "of": "o2", "eq": 5},
            {"op": "expect.static", "of": "o3", "eq": 1000},
            {"op": "expect.value", "of": "o4",
             "fields": {"name": "ada", "quantity": 7, "active": true, "ratio": 2.5,
                        "offset": "-42", "note": "kept", "limit": -3,
                        "serial": "9007199254740993"}},
        ]),
    );
    let golden = parity(vec![statics]);
    assert_eq!(outcome(&golden, "o1")["value"], json!(10));
    assert_eq!(
        outcome(&golden, "o4")["message"],
        "contract.sdk.v1.EightFields"
    );
}

#[test]
fn the_surface_is_the_same_on_both_backends_but_for_the_unary_name() {
    let members = [
        ("list", "list"),
        ("watch", "stream"),
        ("clamp", "sync"),
        ("echo_fields", "sync"),
        ("MAX_PAGE_SIZE", "sync"),
        ("batch_get_widgets", "batch"),
        ("list_widget_parts", "list"),
    ];
    let ops: Vec<Value> = members
        .iter()
        .map(|(member, kind)| json!({"op": "expect.surface", "member": member, "kind": kind}))
        .collect();
    parity(vec![sdk("the surface is judged", &json!(ops))]);

    let surface = |member: &str, kind: &str| {
        vec![sdk(
            FAILING,
            &json!([{"op": "expect.surface", "member": member, "kind": kind}]),
        )]
    };
    let (direct, ffi) = runs(surface("get_widget", "suspend"));
    assert!(direct.run.is_ok());
    assert_eq!(
        ffi.run.expect_err("ffi calls it unary").text,
        "`get_widget` is not a `suspend` of the surface"
    );
    let (direct, ffi) = runs(surface("get_widget", "unary"));
    assert!(ffi.run.is_ok());
    assert_eq!(
        direct.run.expect_err("direct calls it suspend").text,
        "`get_widget` is a `suspend` method of the surface, not `unary`"
    );
    let (direct, ffi) = fails(surface("nope", "sync"));
    assert_eq!(direct.text, "`nope` is not a member of the surface");
    assert_eq!(ffi.text, "`nope` is not a `sync` of the surface");
    let (direct, ffi) = fails(surface("list", "stream"));
    assert_eq!(
        direct.text,
        "`list` is a `list` method of the surface, not `stream`"
    );
    assert_eq!(ffi.text, "`list` is not a `stream` of the surface");
}

#[test]
fn an_anonymous_caller_sends_no_credential() {
    let anonymous = step(
        "host",
        "the caller is anonymous",
        &json!([{"op": "host.anonymous"}]),
    );
    let steps = vec![
        widget("w1", "Anvil"),
        anonymous,
        open(),
        get_widget("o2", "w1"),
        fx(
            "the server saw one request",
            &json!({"op": "count", "eq": 1}),
        ),
        fx(
            "no request carried a credential",
            &json!({"op": "anonymous"}),
        ),
        fx(
            "every traceparent is valid",
            &json!({"op": "traceparent_valid"}),
        ),
    ];
    let golden = parity(steps);
    assert_eq!(outcome(&golden, "o2")["fields"]["name"], "Anvil");
}

#[test]
fn a_caller_names_the_bearer_its_requests_carry() {
    let caller = step(
        "host",
        "the caller carries its own bearer",
        &json!([{"op": "host.caller", "subject": "ada", "org": "acme",
                 "bearer": "Bearer custom"}]),
    );
    let steps = vec![
        widget("w1", "Anvil"),
        caller,
        open(),
        get_widget("o2", "w1"),
        fx(
            "the request carried it",
            &json!({"op": "credentials", "eq": ["Bearer custom"]}),
        ),
    ];
    let golden = parity(steps);
    assert_eq!(outcome(&golden, "o2")["kind"], "value");
}

#[test]
fn a_credential_source_that_is_down_fails_the_call_until_the_caller_signs_in() {
    let source =
        |text: &str, mode: &str| step("host", text, &json!([{"op": "host.source", "mode": mode}]));
    let judged = sdk(
        "the refused calls are judged",
        &json!([
            {"op": "expect.error", "of": "c1", "platform": "SERVICE_UNAVAILABLE"},
            {"op": "expect.error", "of": "c3", "platform": "SERVICE_UNAVAILABLE"},
            {"op": "expect.no_error", "of": "c2"},
            {"op": "expect.no_error", "of": "c4"},
        ]),
    );
    let steps = vec![
        widget("w1", "Anvil"),
        ada(),
        open(),
        source("the source rejects", "rejects"),
        get_widget("c1", "w1"),
        ada(),
        get_widget("c2", "w1"),
        source("the caller signs out", "sign_out"),
        get_widget("c3", "w1"),
        ada(),
        get_widget("c4", "w1"),
        judged,
        fx(
            "two calls reached the server",
            &json!({"op": "count", "eq": 2}),
        ),
    ];
    let golden = parity(steps);
    assert_eq!(outcome(&golden, "c1")["kind"], "refused");
    assert_eq!(outcome(&golden, "c4")["kind"], "value");
}

#[test]
fn an_sdk_opened_on_the_alternate_address_is_opened() {
    let alt = sdk(
        "the caller opens the SDK on the alternate address",
        &json!([
            {"op": "open", "id": "o1", "base": "alt"},
            {"op": "expect.no_error", "of": "o1"},
        ]),
    );
    let golden = parity(vec![ada(), alt]);
    assert_eq!(outcome(&golden, "o1")["kind"], "opened");
}

fn handles() -> Vec<Value> {
    let batch = sdk(
        "the caller opens a batch",
        &json!([{"op": "batch.open", "id": "b", "sdk": "o1", "ids": ["w1"]}]),
    );
    [vec![widget("w1", "Anvil")], numbers_list(), vec![batch]].concat()
}

/// An op that is refused, with the refusal each backend gives it.
struct Bad {
    id: &'static str,
    op: Value,
    direct: &'static str,
    ffi_code: &'static str,
    ffi: &'static str,
}

fn bad(
    id: &'static str,
    op: &Value,
    direct: &'static str,
    ffi_code: &'static str,
    ffi: &'static str,
) -> Bad {
    let mut op = op.clone();
    op["id"] = json!(id);
    Bad {
        id,
        op,
        direct,
        ffi_code,
        ffi,
    }
}

fn wrong_handles() -> Vec<Bad> {
    let not_list = "`b` is not a list";
    let not_stream = "`o2` is not a batch or a watch";
    let never = "`ghost` was never opened";
    let nothing = "`ghost` holds nothing open";
    vec![
        bad(
            "h1",
            &json!({"op": "list.next", "of": "b"}),
            not_list,
            "NOT_A_LIST",
            not_list,
        ),
        bad(
            "h2",
            &json!({"op": "list.first_page", "of": "b"}),
            not_list,
            "NOT_A_LIST",
            not_list,
        ),
        bad(
            "h3",
            &json!({"op": "walk", "of": "b", "by": "pages", "scoped": "none"}),
            not_list,
            "NOT_A_LIST",
            not_list,
        ),
        bad(
            "h4",
            &json!({"op": "batch.read", "of": "o2"}),
            "`o2` is not a batch",
            "NOT_A_STREAM",
            not_stream,
        ),
        bad(
            "h5",
            &json!({"op": "watch.next", "of": "o2"}),
            "`o2` is not a watch",
            "NOT_A_STREAM",
            not_stream,
        ),
        bad(
            "h6",
            &json!({"op": "watch.collect", "of": "o2"}),
            "`o2` is not a watch",
            "NOT_A_STREAM",
            not_stream,
        ),
        bad(
            "g1",
            &json!({"op": "list.next", "of": "ghost"}),
            never,
            "NOT_OPEN",
            nothing,
        ),
        bad(
            "g2",
            &json!({"op": "list.first_page", "of": "ghost"}),
            never,
            "NOT_OPEN",
            nothing,
        ),
        bad(
            "g3",
            &json!({"op": "list.span", "of": "ghost"}),
            never,
            "NOT_OPEN",
            nothing,
        ),
        bad(
            "g4",
            &json!({"op": "walk", "of": "ghost", "by": "items", "scoped": "none"}),
            never,
            "NOT_OPEN",
            nothing,
        ),
        bad(
            "g5",
            &json!({"op": "batch.read", "of": "ghost"}),
            never,
            "NOT_OPEN",
            nothing,
        ),
        bad(
            "g6",
            &json!({"op": "watch.next", "of": "ghost"}),
            never,
            "NOT_OPEN",
            nothing,
        ),
        bad(
            "g7",
            &json!({"op": "watch.collect", "of": "ghost"}),
            never,
            "NOT_OPEN",
            nothing,
        ),
    ]
}

fn unopened_sdks() -> Vec<Bad> {
    let message = "`ghost` is not an open SDK";
    vec![
        bad(
            "s1",
            &json!({"op": "list.open", "sdk": "ghost", "client": "numbers",
                    "method": "list", "args": {}}),
            message,
            "NOT_OPEN",
            message,
        ),
        bad(
            "s2",
            &json!({"op": "call", "sdk": "ghost", "client": "widgets",
                    "method": "get_widget", "args": {"id": "w1"}}),
            message,
            "NOT_OPEN",
            message,
        ),
        bad(
            "s3",
            &json!({"op": "call.concurrent", "sdk": "ghost", "client": "widgets",
                    "method": "get_widget", "args": {"id": "w1"}, "n": 2}),
            message,
            "NOT_OPEN",
            message,
        ),
        bad(
            "s4",
            &json!({"op": "batch.open", "sdk": "ghost", "ids": ["w1"]}),
            message,
            "NOT_OPEN",
            message,
        ),
        bad(
            "s5",
            &json!({"op": "watch.open", "sdk": "ghost", "ticks": 1}),
            message,
            "NOT_OPEN",
            message,
        ),
    ]
}

fn unsupported_calls() -> Vec<Bad> {
    vec![
        bad(
            "u1",
            &json!({"op": "call", "sdk": "o1", "client": "widgets",
                    "method": "nope", "args": {}}),
            "`nope` of Widgets is not a unary call of the surface",
            "UNSUPPORTED",
            "the ffi backend cannot run the call Widgets.nope",
        ),
        bad(
            "u2",
            &json!({"op": "call", "sdk": "o1", "client": "numbers",
                    "method": "list", "args": {}}),
            "`list` of Numbers is not a unary call of the surface",
            "UNSUPPORTED",
            "the ffi backend cannot run the call Numbers.list",
        ),
        bad(
            "u3",
            &json!({"op": "list.open", "sdk": "o1", "client": "numbers",
                    "method": "nope", "args": {}}),
            "`nope` of Numbers is not a list of the surface",
            "UNSUPPORTED",
            "the ffi backend cannot run the list Numbers.nope",
        ),
        bad(
            "u4",
            &json!({"op": "list.open", "sdk": "o1", "client": "events",
                    "method": "watch", "args": {}}),
            "`watch` of Events is not a list of the surface",
            "UNSUPPORTED",
            "the ffi backend cannot run the list Events.watch",
        ),
    ]
}

fn assert_refused_alike(cases: &[Bad]) {
    let ops: Vec<Value> = cases.iter().map(|case| case.op.clone()).collect();
    let (direct, ffi) = pair(
        [
            handles(),
            vec![sdk("the caller misuses its handles", &json!(ops))],
        ]
        .concat(),
    );
    for case in cases {
        assert_direct_refusal(&direct, case.id, case.direct);
        assert_ffi_refusal(&ffi, case.id, case.ffi_code, case.ffi);
    }
}

#[test]
fn a_handle_of_the_wrong_kind_is_refused_by_each_backend_in_its_own_words() {
    assert_refused_alike(&wrong_handles());
}

#[test]
fn an_sdk_that_is_not_open_is_refused_by_each_backend_in_its_own_words() {
    assert_refused_alike(&unopened_sdks());
}

#[test]
fn a_call_the_surface_does_not_have_is_refused_by_each_backend_in_its_own_words() {
    assert_refused_alike(&unsupported_calls());
}

#[test]
fn a_concurrent_call_the_surface_does_not_have_is_refused() {
    let concurrent = sdk(
        "the caller calls an unknown method at once",
        &json!([{"op": "call.concurrent", "id": "cc", "sdk": "o1", "client": "widgets",
                 "method": "nope", "args": {}, "n": 2}]),
    );
    let (direct, ffi) = pair([handles(), vec![concurrent]].concat());
    let each = outcome(&direct, "cc")["of"]
        .as_array()
        .expect("one answer each");
    assert_eq!(each.len(), 2);
    for answer in each {
        assert_eq!(
            answer["refusal"]["message"],
            "`nope` of Widgets is not a unary call of the surface"
        );
    }
    assert_ffi_refusal(
        &ffi,
        "cc",
        "UNSUPPORTED",
        "the ffi backend cannot run the concurrent call Widgets.nope",
    );
}

#[test]
fn handles_dropped_by_a_release_are_not_open_any_more() {
    let release = sdk(
        "the caller releases everything it holds",
        &json!([
            {"op": "expect.page", "of": "o4", "numbers": [1, 2]},
            {"op": "wait", "ms": 20},
            {"op": "release", "gc": false},
            {"op": "release", "gc": true},
            {"op": "list.next", "id": "o5", "of": "o2"},
        ]),
    );
    let (direct, ffi) = pair([numbers_list(), vec![next("o4", "o2"), release]].concat());
    assert_eq!(outcome(&direct, "o4")["page"]["items"], json!([1, 2]));
    assert_direct_refusal(&direct, "o5", "`o2` was never opened");
    assert_ffi_refusal(&ffi, "o5", "NOT_OPEN", "`o2` holds nothing open");
}

#[test]
fn a_handle_that_is_not_open_cannot_be_cancelled_or_asked_to_fetch_ahead() {
    for (ops, direct, ffi) in [
        (
            json!([{"op": "list.cancel", "of": "ghost"}]),
            "`ghost` was never opened",
            "NOT_OPEN",
        ),
        (
            json!([{"op": "list.with_prefetch", "of": "ghost", "pages": 1}]),
            "`ghost` was never opened",
            "NOT_OPEN",
        ),
        (
            json!([{"op": "list.with_prefetch", "of": "b", "pages": 1}]),
            "`b` is not a list",
            "NOT_A_LIST",
        ),
    ] {
        let mut steps = handles();
        steps.push(sdk(FAILING, &ops));
        let (d, f) = fails(steps);
        assert_eq!(d.step, FAILING);
        assert!(
            d.text.contains("was refused") && d.text.contains(direct),
            "{}",
            d.text
        );
        assert!(
            f.text.contains("was refused") && f.text.contains(ffi),
            "{}",
            f.text
        );
    }
}

#[test]
fn a_batch_has_a_span_and_a_cancel_only_on_the_ffi_backend() {
    let span = sdk(
        "the caller asks a batch for its span and cancels it",
        &json!([
            {"op": "list.span", "id": "s", "of": "b"},
            {"op": "list.cancel", "of": "b"},
        ]),
    );
    let (direct, ffi) = runs([handles(), vec![span]].concat());
    let direct = direct
        .run
        .expect_err("a batch is no list to the direct backend");
    assert!(direct.text.contains("`b` is not a list"), "{}", direct.text);
    let ffi = green(ffi, "ffi");
    assert_eq!(outcome(&ffi, "s")["kind"], "span");
}

#[test]
fn an_op_a_backend_cannot_run_fails_the_step() {
    let ops = json!([{"op": "host.fault", "hook": "credential", "form": "channel"}]);
    let steps = vec![ada(), sdk(FAILING, &ops)];
    let (direct, ffi) = fails(steps);
    assert!(direct.text.contains("was refused"), "{}", direct.text);
    assert!(
        direct.text.contains("the direct backend runs no"),
        "{}",
        direct.text
    );
    assert!(ffi.text.contains("UNSUPPORTED"), "{}", ffi.text);
    assert!(
        ffi.text.contains("the ffi backend cannot run"),
        "{}",
        ffi.text
    );
}

#[test]
fn a_cache_probe_with_no_sdk_open_fails_the_step() {
    let probe = sdk(
        FAILING,
        &json!([{"op": "expect.cache", "client": "numbers", "method": "list",
                 "args": {}, "holds": false}]),
    );
    let (direct, ffi) = fails(vec![probe]);
    assert_eq!(direct.text, "no SDK is open");
    assert_eq!(ffi.text, "no SDK is open");
}

#[test]
fn an_expectation_over_nothing_names_what_is_missing() {
    let prelude = [ada(), open()];
    let cases = [
        (
            json!([{"op": "join", "id": "j", "of": "ghost"}]),
            "`ghost` was never spawned",
        ),
        (
            json!([{"op": "expect.tracer", "spans": [{"name": "nothing", "count": 1}]}]),
            "the tracer recorded 0 span(s) `nothing`, not 1",
        ),
        (
            json!([{"op": "expect.host", "told": 3}]),
            "the host was told 0 time(s), not 3",
        ),
        (
            json!([{"op": "expect.host", "refreshed": 2}]),
            "the credential source refreshed 0 time(s), not 2",
        ),
        (
            json!([{"op": "expect.value", "of": "ghost", "fields": {}}]),
            "no op gave the outcome `ghost`",
        ),
        (
            json!([{"op": "expect.pages", "of": "ghost", "eq": []}]),
            "nothing was read from `ghost`",
        ),
        (
            json!([{"op": "expect.over", "of": "ghost"}]),
            "nothing was read from `ghost`",
        ),
    ];
    for (ops, text) in &cases {
        assert_fails(&prelude, ops, text);
    }
}

#[test]
fn an_expectation_of_the_wrong_kind_of_outcome_says_what_it_found() {
    let prelude = [ada(), open()];
    let cases = [
        (
            json!([{"op": "expect.value", "of": "o1", "fields": {}}]),
            "`o1` is not a value: Opened",
        ),
        (
            json!([{"op": "expect.static", "of": "o1", "eq": 1}]),
            "not a static answer: Opened",
        ),
        (
            json!([{"op": "expect.page", "of": "o1"}]),
            "`o1` is not a page: Opened",
        ),
        (
            json!([{"op": "expect.error", "of": "o1"}]),
            "`o1` was not refused: Opened",
        ),
        (
            json!([{"op": "expect.span", "of": "o1", "is": "present"}]),
            "`o1` is not a span: Opened",
        ),
        (
            json!([{"op": "expect.batch", "of": "o1", "eq": [], "in_order": true}]),
            "not a batch: Opened",
        ),
        (
            json!([{"op": "expect.values", "of": "o1", "each": {}}]),
            "not a list of calls: Opened",
        ),
    ];
    for (ops, text) in &cases {
        assert_fails(&prelude, ops, text);
    }
}

#[test]
fn an_expectation_of_a_refusal_names_the_field_that_differs() {
    let prelude = [ada(), open()];
    let refused = json!({"op": "list.next", "id": "e", "of": "ghost"});
    let cases = [
        (
            json!({"op": "expect.no_error", "of": "e"}),
            "`e` was refused",
        ),
        (
            json!({"op": "expect.error", "of": "e", "class": "page"}),
            "class: expected \"page\", got \"call\"",
        ),
        (
            json!({"op": "expect.error", "of": "e", "code": "NOPE"}),
            "code: expected \"NOPE\", got",
        ),
        (
            json!({"op": "expect.error", "of": "e", "kind": "cursor_expired"}),
            "kind: expected \"cursor_expired\", got \"\"",
        ),
        (
            json!({"op": "expect.error", "of": "e", "pages": 2}),
            "pages: expected 2, got 0",
        ),
        (
            json!({"op": "expect.error", "of": "e", "items": 4}),
            "items: expected 4, got 0",
        ),
        (
            json!({"op": "expect.error", "of": "e", "wait_ms": 5}),
            "wait_ms: expected Some(5), got None",
        ),
        (
            json!({"op": "expect.error", "of": "e", "says": "something else"}),
            "the refusal says",
        ),
        (
            json!({"op": "expect.error", "of": "e", "unauthenticated": true}),
            "is not the unauthenticated refusal",
        ),
    ];
    for (check, text) in &cases {
        assert_fails(&prelude, &json!([refused, check]), text);
    }
}

#[test]
fn an_expectation_over_a_read_list_names_what_it_got() {
    let prelude = [numbers_list(), vec![next("o4", "o2")]].concat();
    let cases = [
        (
            json!({"op": "expect.pages", "of": "o2", "eq": [[9]]}),
            "pages: expected",
        ),
        (
            json!({"op": "expect.items", "of": "o2", "eq": [9]}),
            "items: expected",
        ),
        (
            json!({"op": "expect.ticks", "of": "o2", "eq": [7]}),
            "ticks: expected",
        ),
        (
            json!({"op": "expect.page", "of": "o4", "numbers": [9]}),
            "page: expected",
        ),
        (
            json!({"op": "expect.page", "of": "o4", "has_next": false}),
            "has_next: expected false, got true",
        ),
        (
            json!({"op": "expect.from_cache", "of": "o2", "is": "all"}),
            "fromCache per page: [false]",
        ),
        (json!({"op": "expect.over", "of": "o2"}), "`o2` gave more"),
        (
            json!({"op": "expect.span", "of": "o3", "is": "absent"}),
            "the span is present",
        ),
    ];
    for (check, text) in &cases {
        assert_fails(&prelude, &json!([check]), text);
    }
}

#[test]
fn an_expectation_over_the_spans_names_the_span_that_differs() {
    let prelude = [
        vec![widget("w1", "Anvil"), ada(), open()],
        vec![get_widget("c", "w1")],
    ]
    .concat();
    let ended = format!("span `{GET_WIDGET_SPAN}` ended with Some(\"ok\"), not error");
    let cases = [
        (
            json!({"op": "expect.tracer",
                   "spans": [{"name": GET_WIDGET_SPAN, "count": 2, "status": "error"}]}),
            ended.as_str(),
        ),
        (
            json!({"op": "expect.tracer", "spans": [], "all_ended": "error"}),
            ended.as_str(),
        ),
        (
            json!({"op": "expect.tracer", "spans": [{"name": GET_WIDGET_SPAN, "count": 3}]}),
            "the tracer recorded 2 span(s) `contract.v1.WidgetsService/GetWidget`, not 3",
        ),
    ];
    for (check, text) in &cases {
        assert_fails(&prelude, &json!([check]), text);
    }
}

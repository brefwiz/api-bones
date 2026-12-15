// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The rows of the `sdk-call` step table.
//!
//! Each row lowers one step text to ops; none does I/O. Row kinds: `Fixture`
//! rows script or observe the server, `Host` rows act on the caller, its
//! credential source and its tracer, `Sdk` rows call the SDK or judge what it
//! returned.

use std::sync::OnceLock;

use serde_json::{Value, json};

use super::fixture::{bare, op as fx};
use super::{Captures, Row};
use crate::catalog::{CATALOG_EMITTER, CATALOG_TITLE_KEY};
use crate::compile::{CompileError, Pending, Regs, Trigger};
use crate::program::{
    Base, By, Client, ErrorExpect, Identity, Kind, Op, OpId, Scoped, SourceMode, SpanExpect, SpanIs,
};

type Ops = Result<Vec<Op>, CompileError>;

/// The ids of `text`, a comma-separated list, in order.
fn ids_of(text: &str) -> impl Iterator<Item = &str> {
    text.split(',')
}

/// `"1,2|3,4|5"` as `[[1,2],[3,4],[5]]`; the empty text is no page.
fn number_pages(text: &str) -> Result<Value, CompileError> {
    if text.is_empty() {
        return Ok(json!([]));
    }
    text.split('|')
        .map(numbers_of)
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

/// `"1,2"` as `[1,2]`; the empty text is no number.
fn numbers_of(text: &str) -> Result<Value, CompileError> {
    if text.is_empty() {
        return Ok(json!([]));
    }
    text.split(',')
        .map(|n| {
            n.parse::<u64>()
                .map(Value::from)
                .map_err(|_| CompileError::Build(format!("`{n}` is not a number")))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

/// `"bolt,nut|washer"` as `[["bolt","nut"],["washer"]]`.
fn text_pages(text: &str) -> Value {
    if text.is_empty() {
        return json!([]);
    }
    Value::Array(
        text.split('|')
            .map(|page| Value::Array(page.split(',').map(Value::from).collect()))
            .collect(),
    )
}

fn identity(c: &Captures) -> Identity {
    Identity {
        subject: c.s(0),
        org: c.s(1),
    }
}

/// The fixture op for `pages` pages of `size` consecutive numbers, counted from
/// one; the fixture expands them.
fn sized_pages(pages: u32, size: u32) -> Op {
    fx("pages_seq", json!({"pages": pages, "size": size}))
}

fn eight_fields() -> Value {
    json!({
        "name": "ada", "quantity": 7, "active": true, "ratio": 2.5,
        "offset": "-42", "note": "kept", "limit": -3, "serial": "9007199254740993",
    })
}

fn refuse(service: &str, first: usize, kind: &str, extra: Value) -> Op {
    let mut fields = json!({"service": service, "first": first, "kind": kind});
    if let (Value::Object(base), Value::Object(more)) = (&mut fields, extra) {
        base.extend(more);
    }
    fx("refuse", fields)
}

fn open_list(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    sdk: OpId,
    (client, method, args): (Client, &str, Value),
    page_size: Option<u32>,
    prefetch: Option<u8>,
) -> OpId {
    let id = r.fresh();
    let span = r.fresh();
    ops.push(Op::ListOpen {
        id: id.clone(),
        sdk,
        client,
        method: method.to_owned(),
        args,
        page_size,
        prefetch,
        trace: r.trace.clone(),
    });
    ops.push(Op::ListSpan {
        id: span.clone(),
        of: id.clone(),
    });
    r.list = Some(id.clone());
    r.list_span = Some(span);
    r.list_owner = r.caller.clone();
    id
}

fn numbers_call() -> (Client, &'static str, Value) {
    (Client::Numbers, "list", json!({}))
}

fn parts_call(id: &str) -> (Client, &'static str, Value) {
    (
        Client::Widgets,
        "list_widget_parts",
        json!({"widget_id": id}),
    )
}

fn walk(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    list: OpId,
    by: By,
    leave_after: Option<u32>,
) -> Result<OpId, CompileError> {
    let id = r.fresh();
    r.place(
        ops,
        Op::Walk {
            id,
            of: list,
            by,
            leave_after,
            scoped: Scoped::None,
        },
    )
}

/// Which SDK a filling walk goes through.
#[derive(Clone, Copy)]
enum Through {
    /// The scenario's SDK, whose session later steps read through.
    Session,
    /// One no later step reads through.
    OwnSdk,
}

/// One complete walk that fills the revision cache; what it sent, counted and
/// recorded is forgotten, since it is not the call under test.
fn fill(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    through: Through,
    call: (Client, &str, Value),
) -> Result<(), CompileError> {
    let owner = r.who()?;
    let sdk = match through {
        Through::Session => r.sdk(ops),
        // An SDK of its own: a session drops what it cached for earlier
        // callers, and the cache of each caller must outlive the next one's.
        Through::OwnSdk => {
            let id = r.fresh();
            ops.push(Op::Open {
                id: id.clone(),
                base: Base::Server,
                default_page_size: r.default_page_size,
            });
            id
        }
    };
    let list = r.fresh();
    let span = r.fresh();
    let walked = r.fresh();
    ops.push(Op::ListOpen {
        id: list.clone(),
        sdk,
        client: call.0,
        method: call.1.to_owned(),
        args: call.2,
        page_size: None,
        prefetch: None,
        trace: None,
    });
    ops.push(Op::ListSpan {
        id: span,
        of: list.clone(),
    });
    ops.push(Op::Walk {
        id: walked.clone(),
        of: list,
        by: By::Pages,
        leave_after: None,
        scoped: Scoped::None,
    });
    ops.push(Op::ExpectNoError { of: walked });
    ops.push(fx("forget", json!({})));
    ops.push(Op::HostForget);
    if !r.cache_owners.contains(&owner) {
        r.cache_owners.push(owner);
    }
    Ok(())
}

/// A call whose outcome is a value.
pub(super) fn call(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    sdk: OpId,
    method: &str,
    client: Client,
    args: Value,
) -> Result<(), CompileError> {
    let id = r.fresh();
    let trace = r.trace.clone();
    let outcome = r.place(
        ops,
        Op::Call {
            id,
            sdk,
            client,
            method: method.to_owned(),
            args,
            trace,
        },
    )?;
    r.value = Some(outcome);
    Ok(())
}

fn tracer(spans: Vec<SpanExpect>, all_ended: Option<&str>, carried: Option<bool>) -> Vec<Op> {
    vec![Op::ExpectTracer {
        spans,
        all_ended: all_ended.map(str::to_owned),
        carried,
    }]
}

/// The tracer expectation of `count` spans named `name`.
fn spans_named(name: String, count: usize) -> Vec<Op> {
    tracer(
        vec![SpanExpect {
            name,
            count,
            status: None,
            under: None,
            span: None,
        }],
        None,
        None,
    )
}

fn refusal(r: &Regs, check: ErrorExpect) -> Ops {
    Ok(vec![Op::ExpectError {
        of: Regs::need(&r.last, "a call that can be refused")?,
        check,
    }])
}

fn error_code(code: &str) -> ErrorExpect {
    ErrorExpect {
        code: Some(code.to_owned()),
        ..ErrorExpect::default()
    }
}

fn source(mode: SourceMode) -> Vec<Op> {
    vec![Op::HostSource { mode }]
}

/// The caller whose cache a step names: the one whose walk was in progress, or
/// else the caller now.
fn affected(r: &Regs) -> Result<Identity, CompileError> {
    r.list_owner.clone().map_or_else(|| r.who(), Ok)
}

fn probe(who: Identity, holds: bool) -> Op {
    let call = numbers_call();
    Op::ExpectCache {
        client: call.0,
        method: call.1.to_owned(),
        args: call.2,
        holds,
        who: Some(who),
    }
}

macro_rules! row {
    ($kind:ident, $pattern:expr, $build:expr) => {
        Row {
            pattern: $pattern,
            kind: Kind::$kind,
            build: $build,
        }
    };
}

/// The table.
pub(super) fn table() -> &'static [Row] {
    static TABLE: OnceLock<Vec<Row>> = OnceLock::new();
    TABLE.get_or_init(build_table)
}

fn build_table() -> Vec<Row> {
    let mut t = server_rows();
    t.extend(cursor_and_stream_server_rows());
    t.extend(observation_rows());
    t.extend(budget_page_credential_rows());
    t.extend(host_rows());
    t.extend(credential_source_rows());
    t.extend(host_and_tracer_rows());
    t.extend(call_rows());
    t.extend(each_widget_rows());
    t.extend(open_rows());
    t.extend(opener_rows());
    t.extend(static_rows());
    t.extend(list_rows());
    t.extend(opened_list_rows());
    t.extend(first_page_rows());
    t.extend(pending_read_rows());
    t.extend(stream_rows());
    t.extend(expectation_rows());
    t.extend(walk_end_expectation_rows());
    t.extend(span_and_refusal_expectation_rows());
    t.extend(static_and_surface_expectation_rows());
    t.extend(cache_rows());
    t.extend(object_rows());
    t.extend(object_answer_rows());
    t.extend(catalog_rows());
    t.extend(catalog_load_rows());
    t.extend(super::fleet::fleet_rows());
    t.extend(super::host::host_capability_rows());
    t.extend(super::host::browser_rows());
    t
}

fn server_rows() -> Vec<Row> {
    vec![
        row!(
            Fixture,
            "the widgets server has the widget {string} named {string}",
            |c, _| { Ok(vec![fx("widget", json!({"id": c.s(0), "name": c.s(1)}))]) }
        ),
        row!(
            Fixture,
            "the widgets server has the widgets {string} named {string}",
            |c, _| {
                Ok(ids_of(&c.s(0))
                    .map(|id| fx("widget", json!({"id": id, "name": c.s(1)})))
                    .collect())
            }
        ),
        row!(
            Fixture,
            "the widget {string} has the parts {string}",
            |c, _| {
                Ok(vec![fx(
                    "parts",
                    json!({"widget": c.s(0), "pages": text_pages(&c.s(1))}),
                )])
            }
        ),
        row!(
            Fixture,
            "the numbers server has the pages {string}",
            |c, _| { Ok(vec![fx("pages", json!({"pages": number_pages(&c.s(0))?}))]) }
        ),
        row!(
            Fixture,
            "the numbers server has {int} pages of {int} numbers each",
            |c, _| { Ok(vec![sized_pages(c.n(0)?, c.n(1)?)]) }
        ),
        row!(
            Fixture,
            "the numbers server takes {int} ms to answer each page",
            |c, _| { Ok(vec![fx("page_delay", json!({"ms": c.n::<u64>(0)?}))]) }
        ),
        row!(
            Fixture,
            "the numbers server answers pages that cannot be decoded",
            |_, _| { Ok(vec![bare("garble")]) }
        ),
        row!(
            Fixture,
            "the widgets server fails the first {int} requests as internal",
            |c, _| { Ok(vec![refuse("widgets", c.n(0)?, "internal", json!({}))]) }
        ),
        row!(
            Fixture,
            "the widgets server refuses the first {int} requests as unavailable",
            |c, _| { Ok(vec![refuse("widgets", c.n(0)?, "unavailable", json!({}))]) }
        ),
        row!(
            Fixture,
            "the widgets server refuses the first {int} requests as resource exhausted with a Retry-After of {int} seconds",
            |c, _| Ok(vec![refuse(
                "widgets",
                c.n(0)?,
                "resource_exhausted",
                json!({"retry_after_s": c.n::<u64>(1)?})
            )])
        ),
        row!(
            Fixture,
            "the widgets server admits {int} requests then refuses the rest as resource exhausted with a Retry-After of {int} seconds",
            |c, _| Ok(vec![refuse(
                "widgets",
                u32::MAX as usize,
                "resource_exhausted",
                json!({"after": c.n::<usize>(0)?, "retry_after_s": c.n::<u64>(1)?})
            )])
        ),
        row!(
            Fixture,
            "the {word} server refuses the first {int} requests as unauthenticated",
            |c, _| { Ok(vec![refuse(&c.s(0), c.n(1)?, "unauthenticated", json!({}))]) }
        ),
    ]
}

fn cursor_and_stream_server_rows() -> Vec<Row> {
    vec![
        row!(
            Fixture,
            "the widgets server refuses the cursor of part page {int} as expired",
            |c, _| {
                Ok(vec![fx(
                    "expire_cursor",
                    json!({"service": "widgets", "page": c.n::<u32>(0)?}),
                )])
            }
        ),
        row!(
            Fixture,
            "the numbers server refuses the cursor of page {int} as expired",
            |c, _| {
                Ok(vec![fx(
                    "expire_cursor",
                    json!({"service": "numbers", "page": c.n::<u32>(0)?}),
                )])
            }
        ),
        row!(Fixture, "the events server streams {int} ticks", |c, r| {
            r.ticks = c.n(0)?;
            Ok(vec![fx("ticks", json!({"count": r.ticks}))])
        }),
        row!(
            Fixture,
            "the events server waits {int} ms before each tick",
            |c, _| { Ok(vec![fx("tick_delay", json!({"ms": c.n::<u64>(0)?}))]) }
        ),
        row!(
            Fixture,
            "the events server refuses the watch as unauthenticated after its first tick",
            |_, _| { Ok(vec![bare("refuse_stream_after_tick")]) }
        ),
        row!(Fixture, "the server has been quiet for {int} ms", |c, _| {
            Ok(vec![Op::GateSettle { quiet_ms: c.n(0)? }])
        }),
    ]
}

fn observation_rows() -> Vec<Row> {
    vec![
        row!(
            Fixture,
            "the other address accepted {int} connection\\(s\\)",
            |c, _| Ok(vec![fx("alt_connections", json!({"eq": c.n::<u32>(0)?}))])
        ),
        row!(
            Fixture,
            "the server was asked for pages of {int} and then of {int}",
            |c, _| Ok(vec![fx(
                "page_sizes",
                json!({"eq": [c.n::<u32>(0)?, c.n::<u32>(1)?]})
            )])
        ),
        row!(Fixture, "the server saw {int} request\\(s\\)", |c, _| {
            Ok(vec![fx("count", json!({"eq": c.n::<u32>(0)?}))])
        }),
        row!(
            Fixture,
            "the server saw the request for cursor {string} aborted before it answered",
            |c, _| Ok(vec![fx("aborted", json!({"cursor": c.s(0)}))])
        ),
        row!(
            Fixture,
            "the server saw the call to {string} aborted before it answered",
            |c, _| Ok(vec![fx("aborted", json!({"method": c.s(0)}))])
        ),
        row!(
            Fixture,
            "every request the server saw carried the baggage {string}",
            |c, _| Ok(vec![fx("baggage", json!({"eq": c.s(0)}))])
        ),
        row!(
            Fixture,
            "every request the server saw carried no baggage",
            |_, _| Ok(vec![bare("no_baggage")])
        ),
        row!(
            Fixture,
            "the server answers with the baggage {string}",
            |c, _| Ok(vec![fx("answer_baggage", json!({"baggage": c.s(0)}))])
        ),
        row!(
            Fixture,
            "the server redirects to a second server",
            |_, _| Ok(vec![bare("redirect_to_second")])
        ),
        row!(
            Fixture,
            "the second server saw {int} request\\(s\\)",
            |c, _| Ok(vec![fx("second_count", json!({"eq": c.n::<u32>(0)?}))])
        ),
        row!(
            Fixture,
            "every request the server saw carried a valid traceparent",
            |_, _| { Ok(vec![bare("traceparent_valid")]) }
        ),
        row!(
            Fixture,
            "every request the server saw carried a traceparent in the trace {string} under a span other than {string}",
            |c, _| Ok(vec![fx(
                "traceparent_in",
                json!({"trace": c.s(0), "not_span": c.s(1)})
            )])
        ),
    ]
}

fn budget_page_credential_rows() -> Vec<Row> {
    vec![
        row!(
            Fixture,
            "every request the server saw stated a call budget above {int} ms and at most {int} ms",
            |c, _| Ok(vec![fx(
                "budget",
                json!({"above_ms": c.n::<u64>(0)?, "at_most_ms": c.n::<u64>(1)?})
            )])
        ),
        row!(
            Fixture,
            "the call budget the server saw shrank from each request to the next",
            |_, _| { Ok(vec![bare("budget_shrinks")]) }
        ),
        row!(
            Fixture,
            "the request the server saw stated no call budget",
            |_, _| { Ok(vec![bare("no_budget")]) }
        ),
        row!(
            Fixture,
            "every request the server saw asked for the part page size {int}",
            |c, _| { Ok(vec![fx("page_size", json!({"eq": c.n::<u32>(0)?}))]) }
        ),
        row!(
            Fixture,
            "every request the server saw asked for the page size {int}",
            |c, _| { Ok(vec![fx("page_size", json!({"eq": c.n::<u32>(0)?}))]) }
        ),
        row!(
            Fixture,
            "the requests the server saw carried the credentials {string} in order",
            |c, r| {
                let credentials = c
                    .s(0)
                    .split(',')
                    .map(|written| sent_credential(r, written))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(vec![fx("credentials", json!({"eq": credentials}))])
            }
        ),
        row!(
            Fixture,
            "every request the server saw carried the caller's credential",
            |_, r| {
                let who = r.who()?;
                Ok(vec![fx(
                    "credential",
                    json!({"subject": who.subject, "org": who.org}),
                )])
            }
        ),
        row!(
            Fixture,
            "no request the server saw carried a credential",
            |_, _| { Ok(vec![bare("anonymous")]) }
        ),
    ]
}

/// The `authorization` a lane's caller sends where a step writes `written`:
/// the feature's `Bearer caller` is the caller's own credential, which here
/// follows the fixture's grammar.
fn sent_credential(r: &Regs, written: &str) -> Result<String, CompileError> {
    if written != "Bearer caller" {
        return Ok(written.to_owned());
    }
    let who = r.who()?;
    Ok(format!("Bearer bones:{}:{}", who.subject, who.org))
}

fn host_rows() -> Vec<Row> {
    vec![
        row!(
            Host,
            "the SDK caller is {string} of organization {string}",
            |c, r| {
                let who = identity(c);
                r.caller = Some(who.clone());
                Ok(vec![Op::HostCaller {
                    subject: who.subject,
                    org: who.org,
                    bearer: None,
                }])
            }
        ),
        row!(
            Host,
            "the caller switches to {string} of organization {string}",
            |c, r| {
                let who = identity(c);
                r.caller = Some(who.clone());
                Ok(vec![Op::HostCaller {
                    subject: who.subject,
                    org: who.org,
                    bearer: None,
                }])
            }
        ),
        row!(Host, "the caller is anonymous", |_, r| {
            r.caller = None;
            Ok(vec![Op::HostAnonymous])
        }),
        row!(Host, "the caller's token is refreshed", |_, r| {
            let who = r.who()?;
            Ok(vec![Op::HostCaller {
                subject: who.subject,
                org: who.org,
                bearer: Some("Bearer refreshed".into()),
            }])
        }),
        row!(
            Host,
            "the server refreshes the caller's token to {string} while it handles a request",
            |c, r| {
                r.trigger = Some(Trigger::Bearer(c.s(0)));
                Ok(vec![Op::GateHold { nth: 1 }])
            }
        ),
        row!(
            Host,
            "the server switches the caller to {string} while it handles a request",
            |c, r| {
                r.trigger = Some(Trigger::Switch(c.s(0)));
                Ok(vec![Op::GateHold { nth: 1 }])
            }
        ),
        row!(
            Host,
            "the server switches the caller to {string} while it handles the request for page {int}",
            |c, r| {
                r.trigger = Some(Trigger::Switch(c.s(0)));
                Ok(vec![Op::GateHold { nth: c.n(1)? }])
            }
        ),
        row!(
            Host,
            "the caller is inside the trace {string} at the span {string}",
            |c, r| {
                r.trace = Some(format!("00-{}-{}-01", c.s(0), c.s(1)));
                Ok(vec![Op::HostTrace {
                    trace: c.s(0),
                    span: c.s(1),
                }])
            }
        ),
        row!(
            Host,
            "the caller's identity changes to {string} before the first send",
            |c, r| {
                let who = r.who()?;
                Ok(source(SourceMode::ChangesBeforeSend {
                    subject: c.s(0),
                    org: who.org,
                }))
            }
        ),
    ]
}

fn credential_source_rows() -> Vec<Row> {
    vec![
        row!(
            Host,
            "the caller's credential source cannot answer",
            |_, _| Ok(source(SourceMode::CannotAnswer))
        ),
        row!(Host, "the caller's credential source rejects", |_, _| {
            Ok(source(SourceMode::Rejects))
        }),
        row!(
            Host,
            "the caller's credential source answers after {int} ms",
            |c, _| { Ok(source(SourceMode::AnswersAfter { ms: c.n(0)? })) }
        ),
        row!(
            Host,
            "the caller's credential source answers the same credential when asked to refresh",
            |_, _| { Ok(source(SourceMode::RefreshSame)) }
        ),
        row!(
            Host,
            "the caller's credential source answers {string} of organization {string} when asked to refresh",
            |c, _| Ok(source(SourceMode::RefreshTo {
                subject: c.s(0),
                org: c.s(1)
            }))
        ),
        row!(
            Host,
            "the credential source answers a credential with the header {string}",
            |c, _| Ok(source(SourceMode::AnswersWithHeader { name: c.s(0) }))
        ),
        row!(Host, "the caller carries the baggage {string}", |c, _| {
            Ok(vec![Op::HostBaggage { text: Some(c.s(0)) }])
        }),
        row!(
            Host,
            "no span the tracer started names the baggage {string}",
            |c, _| Ok(vec![Op::ExpectSpansOmit { baggage: c.s(0) }])
        ),
        row!(Host, "the tracer does not record", |_, _| Ok(vec![
            Op::HostTracer { records: false }
        ])),
        row!(Host, "the caller signs out", |_, _| Ok(source(
            SourceMode::SignOut
        ))),
        row!(Host, "the caller signs in again", |_, r| {
            let who = r.who()?;
            Ok(vec![Op::HostCaller {
                subject: who.subject,
                org: who.org,
                bearer: None,
            }])
        }),
        row!(
            Host,
            "the credential source was asked to refresh {int} time\\(s\\)",
            |c, _| {
                Ok(vec![Op::ExpectHost {
                    told: None,
                    refreshed: Some(c.n(0)?),
                }])
            }
        ),
    ]
}

fn host_and_tracer_rows() -> Vec<Row> {
    vec![
        row!(
            Host,
            "the host was told {int} time\\(s\\) that a server refused the caller as unauthenticated",
            |c, _| Ok(vec![Op::ExpectHost {
                told: Some(c.n(0)?),
                refreshed: None
            }])
        ),
        // The program does not model the kind of a span: the call spans and
        // the client spans of a name are counted together, and the steps that
        // run in a language check each kind.
        row!(
            Host,
            "the tracer started {int} call span(s) and {int} client span(s) named {string}",
            |c, _| Ok(spans_named(
                c.s(2),
                c.n::<usize>(0)?.saturating_add(c.n(1)?)
            ))
        ),
        row!(
            Host,
            "the tracer ended every span it started with the status {string}",
            |c, _| { Ok(tracer(vec![], Some(&c.s(0)), None)) }
        ),
        row!(Host, "every span the tracer recorded ended", |_, _| Ok(
            tracer(vec![], Some("any"), None)
        )),
        row!(
            Host,
            "the tracer recorded {int} client spans named {string} under the span of the walk",
            |c, r| {
                let walk = Regs::need(&r.list_span, "the span of the walk")?;
                Ok(tracer(
                    vec![SpanExpect {
                        name: c.s(1),
                        count: c.n(0)?,
                        status: None,
                        under: Some(walk),
                        span: None,
                    }],
                    None,
                    None,
                ))
            }
        ),
        row!(
            Host,
            "the span of the walk ended once with the status {string}",
            |c, r| {
                let walk = Regs::need(&r.list_span, "the span of the walk")?;
                Ok(tracer(
                    vec![SpanExpect {
                        name: String::new(),
                        count: 1,
                        status: Some(c.s(0)),
                        under: None,
                        span: Some(walk),
                    }],
                    None,
                    None,
                ))
            }
        ),
        row!(
            Host,
            "every request the server saw carried the traceparent of a span the tracer ended",
            |_, _| { Ok(tracer(vec![], None, Some(true))) }
        ),
    ]
}

fn gets_widget(c: &Captures, r: &mut Regs) -> Ops {
    let mut ops = Vec::new();
    let sdk = r.sdk(&mut ops);
    call(
        r,
        &mut ops,
        sdk,
        "get_widget",
        Client::Widgets,
        json!({"id": c.s(0)}),
    )?;
    Ok(ops)
}

fn gets_widget_through_opened(c: &Captures, r: &mut Regs) -> Ops {
    let mut ops = Vec::new();
    let sdk = Regs::need(&r.opened, "the opened SDK")?;
    call(
        r,
        &mut ops,
        sdk,
        "get_widget",
        Client::Widgets,
        json!({"id": c.s(0)}),
    )?;
    Ok(ops)
}

/// A read of the widget that an earlier step made and that succeeded.
fn got_widget(c: &Captures, r: &mut Regs) -> Ops {
    let mut ops = gets_widget(c, r)?;
    let of = Regs::need(&r.value, "the call")?;
    ops.push(Op::ExpectNoError { of });
    Ok(ops)
}

fn open_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller opens the SDK at another address of the server",
            |_, r| {
                let id = r.fresh();
                r.opened = Some(id.clone());
                Ok(vec![Op::Open {
                    id,
                    base: Base::Alt,
                    default_page_size: None,
                }])
            }
        ),
        row!(
            Sdk,
            "the caller opens the SDK at another address of the server with the default page size {int}",
            |c, r| {
                let id = r.fresh();
                r.opened = Some(id.clone());
                Ok(vec![Op::Open {
                    id,
                    base: Base::Alt,
                    default_page_size: Some(c.n(0)?),
                }])
            }
        ),
        row!(Sdk, "the caller opens the SDK", |_, r| {
            let id = r.fresh();
            r.opened = Some(id.clone());
            Ok(vec![Op::Open {
                id,
                base: Base::Server,
                default_page_size: None,
            }])
        }),
    ]
}

/// The ops of a step that asks many reads at once: the list of their outcomes
/// is both the last call and the value in hand.
fn read_many(r: &mut Regs, op: impl FnOnce(OpId, OpId) -> Op) -> Vec<Op> {
    let mut ops = Vec::new();
    let sdk = r.sdk(&mut ops);
    let id = r.fresh();
    r.last = Some(id.clone());
    r.value = Some(id.clone());
    ops.push(op(id, sdk));
    ops
}

/// The ops of a step that asks one widget read many times.
fn repeated_read(c: &Captures, r: &mut Regs, op: impl FnOnce(OpId, OpId, Value, u32) -> Op) -> Ops {
    let (args, count) = (json!({"id": c.s(0)}), c.n(1)?);
    Ok(read_many(r, |id, sdk| op(id, sdk, args, count)))
}

/// The steps that ask many reads at once, one per widget, and judge each
/// answer against its own widget.
fn each_widget_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller gets the widgets {string} through the SDK in concurrent calls",
            |c, r| Ok(read_many(r, |id, sdk| Op::CallEach {
                id,
                sdk,
                client: Client::Widgets,
                method: "get_widget".into(),
                each: ids_of(&c.s(0))
                    .map(|widget| json!({"id": widget}))
                    .collect(),
            }))
        ),
        row!(
            Sdk,
            "every concurrent call answered its own widget out of {string} named {string}",
            |c, r| {
                Ok(vec![Op::ExpectValues {
                    of: Regs::need(&r.value, "the concurrent calls")?,
                    each: json!({"name": c.s(1)}),
                    answered: None,
                    in_order: ids_of(&c.s(0)).map(|id| json!({"id": id})).collect(),
                }])
            }
        ),
    ]
}

fn call_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller has got the widget {string} through the SDK",
            gets_widget
        ),
        row!(
            Sdk,
            "the caller gets the widget {string} through the SDK",
            gets_widget
        ),
        row!(Sdk, "the caller got the widget {string} once", got_widget),
        row!(
            Sdk,
            "the caller has got the widget {string} through the opened SDK",
            gets_widget_through_opened
        ),
        row!(
            Sdk,
            "the caller gets the widget {string} through the opened SDK",
            gets_widget_through_opened
        ),
        row!(
            Sdk,
            "the caller gets the widget {string} through the SDK until one call is refused, at most {int} times",
            |c, r| repeated_read(c, r, |id, sdk, args, max| Op::CallUntilRefused {
                id,
                sdk,
                client: Client::Widgets,
                method: "get_widget".into(),
                args,
                max,
            })
        ),
        row!(
            Sdk,
            "the caller gets the widgets {string} through the SDK",
            |c, r| {
                let mut ops = Vec::new();
                let batch = open_batch(c, r, &mut ops);
                read_batch(r, &mut ops, batch)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller has opened a batch of the widgets {string} through the SDK",
            |c, r| {
                let mut ops = Vec::new();
                open_batch(c, r, &mut ops);
                Ok(ops)
            }
        ),
        row!(Sdk, "the caller reads the batch", |_, r| {
            let mut ops = Vec::new();
            let batch = Regs::need(&r.batch, "the batch")?;
            read_batch(r, &mut ops, batch)?;
            Ok(ops)
        }),
        row!(Sdk, "the caller waits {int} ms", |c, _| Ok(vec![
            Op::Wait { ms: c.n(0)? }
        ])),
        row!(
            Sdk,
            "the caller reads the next page of the list and drops the list once that read has reached the server as request {int}",
            |c, r| {
                let mut ops = held_next_read(r, c.n(0)?, false)?;
                ops.push(Op::Release { gc: false });
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller dropped every page and the host collected its garbage",
            |_, _| { Ok(vec![Op::Release { gc: false }, Op::Release { gc: true }]) }
        ),
    ]
}

fn opener_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller has opened the Api Bones SDK from the caller's session at the address of the server",
            |_, r| {
                let id = r.fresh();
                r.opened = Some(id.clone());
                r.last = Some(id.clone());
                Ok(vec![Op::Open {
                    id,
                    base: Base::Server,
                    default_page_size: None,
                }])
            }
        ),
        row!(
            Sdk,
            "the caller opens the Api Bones SDK from the caller's session without a base address",
            |_, r| {
                let id = r.fresh();
                r.opened = Some(id.clone());
                r.last = Some(id.clone());
                Ok(vec![Op::Open {
                    id,
                    base: Base::None,
                    default_page_size: None,
                }])
            }
        ),
        row!(
            Sdk,
            "the caller has opened the widgets client alone",
            |_, r| {
                if r.sdk.is_some() {
                    return Err(CompileError::Build("the SDK is already open".into()));
                }
                let id = r.fresh();
                r.sdk = Some(id.clone());
                r.opened = Some(id.clone());
                r.last = Some(id.clone());
                Ok(vec![Op::OpenClient {
                    id,
                    base: Base::Server,
                    client: Client::Widgets,
                }])
            }
        ),
        row!(
            Sdk,
            "the numbers client defaults to the page size {int}",
            |c, r| {
                if r.sdk.is_some() {
                    return Err(CompileError::Build("the SDK is already open".into()));
                }
                r.default_page_size = Some(c.n(0)?);
                Ok(vec![])
            }
        ),
    ]
}

fn static_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller clamps {int} between {int} and {int} through the SDK",
            |c, r| {
                let id = r.fresh();
                r.answer = Some(id.clone());
                Ok(vec![Op::Sync {
                    id,
                    function: crate::program::SyncFn::Clamp,
                    args: json!({"value": c.n::<u32>(0)?, "low": c.n::<u32>(1)?, "high": c.n::<u32>(2)?}),
                }])
            }
        ),
        row!(
            Sdk,
            "the caller echoes eight fields through the SDK",
            |_, r| {
                let id = r.fresh();
                r.answer = Some(id.clone());
                Ok(vec![Op::Sync {
                    id,
                    function: crate::program::SyncFn::EchoFields,
                    args: eight_fields(),
                }])
            }
        ),
        row!(
            Sdk,
            "the caller doubles {int} through the SDK module",
            |c, r| {
                let id = r.fresh();
                r.answer = Some(id.clone());
                r.last = Some(id.clone());
                Ok(vec![Op::Sync {
                    id,
                    function: crate::program::SyncFn::Doubled,
                    args: json!({"value": c.n::<u32>(0)?}),
                }])
            }
        ),
        row!(
            Sdk,
            "the caller reads the largest page size through the SDK",
            |_, r| {
                let id = r.fresh();
                r.answer = Some(id.clone());
                Ok(vec![Op::Sync {
                    id,
                    function: crate::program::SyncFn::MaxPageSize,
                    args: json!({}),
                }])
            }
        ),
    ]
}

fn open_batch(c: &Captures, r: &mut Regs, ops: &mut Vec<Op>) -> OpId {
    let sdk = r.sdk(ops);
    let id = r.fresh();
    ops.push(Op::BatchOpen {
        id: id.clone(),
        sdk,
        ids: c.s(0).split(',').map(str::to_owned).collect(),
    });
    r.batch = Some(id.clone());
    id
}

fn read_batch(r: &mut Regs, ops: &mut Vec<Op>, batch: OpId) -> Result<(), CompileError> {
    let id = r.fresh();
    let outcome = r.place(ops, Op::BatchRead { id, of: batch })?;
    r.value = Some(outcome);
    Ok(())
}

fn list_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller lists the parts of the widget {string} through the SDK",
            |c, r| {
                let mut ops = Vec::new();
                let sdk = r.sdk(&mut ops);
                let list = open_list(r, &mut ops, sdk, parts_call(&c.s(0)), None, None);
                walk(r, &mut ops, list, By::Pages, None)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller lists the parts of the widget {string} with the page size {int} through the SDK",
            |c, r| {
                let mut ops = Vec::new();
                let sdk = r.sdk(&mut ops);
                let list = open_list(r, &mut ops, sdk, parts_call(&c.s(0)), Some(c.n(1)?), None);
                walk(r, &mut ops, list, By::Pages, None)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller lists the numbers with the page size {int} through the SDK",
            |c, r| {
                let mut ops = Vec::new();
                let sdk = r.sdk(&mut ops);
                let list = open_list(r, &mut ops, sdk, numbers_call(), Some(c.n(0)?), None);
                walk(r, &mut ops, list, By::Pages, None)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller lists the numbers through the opened SDK",
            |_, r| {
                let mut ops = Vec::new();
                let sdk = Regs::need(&r.opened, "the opened SDK")?;
                let list = open_list(r, &mut ops, sdk, numbers_call(), None, None);
                walk(r, &mut ops, list, By::Pages, None)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller walks the numbers list by pages through the SDK",
            |_, r| walk_numbers(r, By::Pages, None)
        ),
        row!(
            Sdk,
            "the caller walks the numbers list by items through the SDK",
            |_, r| walk_numbers(r, By::Items, None)
        ),
        row!(
            Sdk,
            "the caller walks the numbers list by items and leaves after {int} items",
            |c, r| { walk_numbers(r, By::Items, Some(c.n(0)?)) }
        ),
        row!(
            Sdk,
            "the caller has walked the numbers list through the SDK",
            |_, r| {
                let mut ops = Vec::new();
                fill(r, &mut ops, Through::Session, numbers_call())?;
                Ok(ops)
            }
        ),
    ]
}

fn opened_list_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller has opened a list of the numbers through the SDK",
            |_, r| { Ok(open_numbers(r, None, false, None)) }
        ),
        row!(
            Sdk,
            "the caller has opened a list of the numbers without fetching ahead through the SDK",
            |_, r| { Ok(open_numbers(r, Some(0), false, None)) }
        ),
        row!(
            Sdk,
            "the caller has opened a list of the numbers without fetching ahead and then asked it to fetch ahead through the SDK",
            |_, r| Ok(open_numbers(r, Some(0), false, Some(1)))
        ),
        row!(
            Sdk,
            "the caller has opened a list of the numbers fetching ahead and then asked it not to fetch ahead through the SDK",
            |_, r| Ok(open_numbers(r, Some(1), false, Some(0)))
        ),
        row!(
            Sdk,
            "the caller has opened a list of the numbers inside that trace through the SDK",
            |_, r| {
                Regs::need(&r.trace, "the trace")?;
                Ok(open_numbers(r, None, false, None))
            }
        ),
        row!(
            Sdk,
            "the caller has opened a list of the numbers inside that baggage through the SDK",
            |_, r| Ok(open_numbers(r, None, false, None))
        ),
        row!(
            Sdk,
            "the caller has opened a list of the numbers at another address of the server through the SDK",
            |_, r| Ok(open_numbers(r, None, true, None))
        ),
        row!(
            Sdk,
            "the caller has asked the opened list to fetch {int} page\\(s\\) ahead",
            |c, r| {
                Ok(vec![Op::ListWithPrefetch {
                    of: Regs::need(&r.list, "the list")?,
                    pages: c.n(0)?,
                }])
            }
        ),
        row!(
            Sdk,
            "the caller asks the opened list to fetch {int} page\\(s\\) ahead",
            |c, r| {
                Ok(vec![Op::ListWithPrefetch {
                    of: Regs::need(&r.list, "the list")?,
                    pages: c.n(0)?,
                }])
            }
        ),
        row!(
            Sdk,
            "the caller has resumed the opened list at the cursor {string}",
            |c, r| {
                Ok(vec![Op::ListResumeAt {
                    of: Regs::need(&r.list, "the list")?,
                    cursor: c.s(0),
                }])
            }
        ),
        row!(
            Sdk,
            "the caller has read the first page of the list",
            read_next
        ),
        row!(
            Sdk,
            "the caller has read the next page of the list",
            read_next
        ),
        row!(Sdk, "the caller reads the next page of the list", read_next),
        row!(
            Sdk,
            "the caller has read the first page of the opened list",
            read_first
        ),
        row!(
            Sdk,
            "the caller reads the first page of the opened list",
            read_first
        ),
    ]
}

fn first_page_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller has walked the opened list by items and left after {int} item\\(s\\)",
            |c, r| {
                let list = Regs::need(&r.list, "the list")?;
                let mut ops = Vec::new();
                walk(r, &mut ops, list, By::Items, Some(c.n(0)?))?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller walks the opened list by pages outside that trace",
            |_, r| {
                let list = Regs::need(&r.list, "the list")?;
                let mut ops = Vec::new();
                walk(r, &mut ops, list, By::Pages, None)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller walks the opened list by pages outside that baggage",
            |_, r| {
                let list = Regs::need(&r.list, "the list")?;
                let mut ops = vec![Op::HostBaggage { text: None }];
                walk(r, &mut ops, list, By::Pages, None)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller has walked the opened list by pages to its end",
            |_, r| {
                let list = Regs::need(&r.list, "the list")?;
                let mut ops = Vec::new();
                let of = walk(r, &mut ops, list, By::Pages, None)?;
                ops.push(Op::ExpectNoError { of });
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller's walk of the opened list by pages has been refused",
            |_, r| {
                let list = Regs::need(&r.list, "the list")?;
                let mut ops = Vec::new();
                let of = walk(r, &mut ops, list, By::Pages, None)?;
                ops.push(Op::ExpectError {
                    of,
                    check: ErrorExpect::default(),
                });
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller reads the first page of the numbers list through the SDK",
            |_, r| {
                let mut ops = Vec::new();
                let sdk = r.sdk(&mut ops);
                open_list(r, &mut ops, sdk, numbers_call(), None, None);
                read_first(&Captures::default(), r).map(|more| {
                    ops.extend(more);
                    ops
                })
            }
        ),
        row!(
            Sdk,
            "the caller reads the first page of the numbers list through the SDK having asked to fetch ahead",
            |_, r| {
                let mut ops = Vec::new();
                let sdk = r.sdk(&mut ops);
                let list = open_list(r, &mut ops, sdk, numbers_call(), None, None);
                ops.push(Op::ListWithPrefetch { of: list, pages: 1 });
                read_first(&Captures::default(), r).map(|more| {
                    ops.extend(more);
                    ops
                })
            }
        ),
    ]
}

fn pending_read_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "a read of the next page of the list is pending",
            |_, r| held_next_read(r, 1, true)
        ),
        // The request stays parked until its caller abandons it, so joining
        // the read releases nothing.
        row!(
            Sdk,
            "a read of the next page of the list has reached the server as request {int}",
            |c, r| held_next_read(r, c.n(0)?, false)
        ),
        row!(
            Sdk,
            "a read of the first page of the list is waiting for the caller's credential",
            |_, r| {
                let list = Regs::need(&r.list, "the list")?;
                let (pending, read) = (r.fresh(), r.fresh());
                r.pending = Some(Pending {
                    id: pending.clone(),
                    gated: false,
                });
                Ok(vec![Op::Spawn {
                    id: pending,
                    run: Box::new(Op::ListFirstPage { id: read, of: list }),
                }])
            }
        ),
        row!(
            Sdk,
            "the caller calls the widget {string} and abandons the call once it has reached the server as request {int}",
            |c, r| {
                let mut ops = held_widget_call(r, &c.s(0), c.n(1)?);
                ops.extend(abort_pending(r)?);
                Ok(ops)
            }
        ),
        row!(Sdk, "the pending call ends abandoned", |_, r| join_pending(
            r
        )),
        row!(Sdk, "the caller has cancelled the list", cancel_list),
        row!(Sdk, "the caller cancels the list", cancel_list),
        row!(Sdk, "the page after it has been fetched ahead", |_, _| Ok(
            vec![Op::GateSettle { quiet_ms: 200 }]
        )),
        row!(
            Sdk,
            "the pending read is refused with the code {string}",
            |c, r| {
                let mut ops = join_pending(r)?;
                ops.push(Op::ExpectError {
                    of: r.last.clone().unwrap_or_default(),
                    check: error_code(&c.s(0)),
                });
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the pending read completes with the page {string}",
            |c, r| {
                let mut ops = join_pending(r)?;
                ops.push(Op::ExpectPage {
                    of: r.last.clone().unwrap_or_default(),
                    numbers: Some(numbers_of(&c.s(0))?),
                    has_next: None,
                });
                Ok(ops)
            }
        ),
        row!(Sdk, "the list ends after its first page", list_ends),
    ]
}

/// Starts a read of the list's next page and waits until the gate holds it as
/// request `nth`; `gated` says whether joining the read releases the gate.
fn held_next_read(r: &mut Regs, nth: u32, gated: bool) -> Ops {
    let list = Regs::need(&r.list, "the list")?;
    let (pending, read) = (r.fresh(), r.fresh());
    r.pending = Some(Pending {
        id: pending.clone(),
        gated,
    });
    Ok(vec![
        Op::GateHold { nth },
        Op::Spawn {
            id: pending,
            run: Box::new(Op::ListNext { id: read, of: list }),
        },
        Op::GateAwaitHeld,
    ])
}

/// Starts a call of the widget `id` and waits until the gate holds it as
/// request `nth`; joining it releases nothing, so only its caller ends it.
fn held_widget_call(r: &mut Regs, id: &str, nth: u32) -> Vec<Op> {
    let mut ops = Vec::new();
    let sdk = r.sdk(&mut ops);
    let (pending, call) = (r.fresh(), r.fresh());
    r.pending = Some(Pending {
        id: pending.clone(),
        gated: false,
    });
    ops.extend([
        Op::GateHold { nth },
        Op::Spawn {
            id: pending,
            run: Box::new(Op::Call {
                id: call,
                sdk,
                client: Client::Widgets,
                method: "get_widget".to_owned(),
                args: json!({"id": id}),
                trace: r.trace.clone(),
            }),
        },
        Op::GateAwaitHeld,
    ]);
    ops
}

/// Abandons the pending op, which stays pending until it is joined.
fn abort_pending(r: &Regs) -> Ops {
    let pending = r
        .pending
        .as_ref()
        .ok_or_else(|| CompileError::Build("no call is pending".into()))?;
    Ok(vec![Op::CallAbort {
        of: pending.id.clone(),
    }])
}

/// Reads the list once more and expects that read to find it over.
fn list_ends(_: &Captures, r: &mut Regs) -> Ops {
    let list = Regs::need(&r.list, "the list")?;
    let id = r.fresh();
    Ok(vec![
        Op::ListNext {
            id,
            of: list.clone(),
        },
        Op::ExpectOver { of: list },
    ])
}

/// Reads the watch once more and expects that read to find it over: a watch
/// that was left or refused is over only if its next read gives nothing.
fn watch_ends(_: &Captures, r: &mut Regs) -> Ops {
    let watch = Regs::need(&r.watch, "the watch")?;
    let id = r.fresh();
    Ok(vec![
        Op::WatchNext {
            id,
            of: watch.clone(),
        },
        Op::ExpectOver { of: watch },
    ])
}

fn walk_numbers(r: &mut Regs, by: By, leave_after: Option<u32>) -> Ops {
    let mut ops = Vec::new();
    let sdk = r.sdk(&mut ops);
    let list = open_list(r, &mut ops, sdk, numbers_call(), None, None);
    walk(r, &mut ops, list, by, leave_after)?;
    Ok(ops)
}

/// A list of the numbers, opened with `prefetch`; `then` is the fetch-ahead
/// the list is asked for once it is open.
fn open_numbers(r: &mut Regs, prefetch: Option<u8>, alt: bool, then: Option<u8>) -> Vec<Op> {
    let mut ops = Vec::new();
    let sdk = if alt {
        let id = r.fresh();
        ops.push(Op::Open {
            id: id.clone(),
            base: Base::Alt,
            default_page_size: r.default_page_size,
        });
        r.alt = Some(id.clone());
        id
    } else {
        r.sdk(&mut ops)
    };
    let list = open_list(r, &mut ops, sdk, numbers_call(), None, prefetch);
    if let Some(pages) = then {
        ops.push(Op::ListWithPrefetch { of: list, pages });
    }
    ops
}

fn read_next(_: &Captures, r: &mut Regs) -> Ops {
    let list = Regs::need(&r.list, "the list")?;
    let id = r.fresh();
    let mut ops = Vec::new();
    r.place(&mut ops, Op::ListNext { id, of: list })?;
    Ok(ops)
}

fn read_first(_: &Captures, r: &mut Regs) -> Ops {
    let list = Regs::need(&r.list, "the list")?;
    let id = r.fresh();
    let mut ops = Vec::new();
    let outcome = r.place(&mut ops, Op::ListFirstPage { id, of: list })?;
    r.first_page = Some(outcome);
    Ok(ops)
}

fn cancel_list(_: &Captures, r: &mut Regs) -> Ops {
    Ok(vec![Op::ListCancel {
        of: Regs::need(&r.list, "the list")?,
    }])
}

/// Takes the outcome of the pending op, releasing the gate first when the op
/// is gated.
fn join_pending(r: &mut Regs) -> Ops {
    let pending = r
        .pending
        .take()
        .ok_or_else(|| CompileError::Build("no read is pending".into()))?;
    let id = r.fresh();
    let mut ops = Vec::new();
    if pending.gated {
        ops.push(Op::GateRelease);
    }
    ops.push(Op::Join {
        id: id.clone(),
        of: pending.id,
    });
    r.last = Some(id);
    Ok(ops)
}

fn stream_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller watches the events through the SDK",
            |_, r| watch(r, None)
        ),
        row!(
            Sdk,
            "the caller watches the events through the SDK and leaves after {int} ticks",
            |c, r| { watch(r, Some(c.n(0)?)) }
        ),
        row!(
            Sdk,
            "the caller has opened a watch of the events through the SDK",
            |_, r| {
                let mut ops = Vec::new();
                open_watch(r, &mut ops);
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller has read the first tick of the watch",
            read_tick
        ),
        row!(
            Sdk,
            "the caller has read the next tick of the watch",
            read_tick
        ),
        row!(
            Sdk,
            "the caller reads the next tick of the watch",
            read_tick
        ),
    ]
}

fn open_watch(r: &mut Regs, ops: &mut Vec<Op>) -> OpId {
    let sdk = r.sdk(ops);
    let id = r.fresh();
    ops.push(Op::WatchOpen {
        id: id.clone(),
        sdk,
        ticks: r.ticks,
    });
    r.watch = Some(id.clone());
    id
}

fn watch(r: &mut Regs, leave_after: Option<u32>) -> Ops {
    let mut ops = Vec::new();
    let watch = open_watch(r, &mut ops);
    let id = r.fresh();
    r.place(
        &mut ops,
        Op::WatchCollect {
            id,
            of: watch,
            leave_after,
        },
    )?;
    Ok(ops)
}

fn read_tick(_: &Captures, r: &mut Regs) -> Ops {
    let watch = Regs::need(&r.watch, "the watch")?;
    let id = r.fresh();
    let mut ops = Vec::new();
    r.place(&mut ops, Op::WatchNext { id, of: watch })?;
    Ok(ops)
}

fn expectation_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the response is the widget {string} named {string}",
            |c, r| {
                Ok(vec![Op::ExpectValue {
                    of: Regs::need(&r.value, "a response")?,
                    fields: json!({"id": c.s(0), "name": c.s(1)}),
                }])
            }
        ),
        row!(
            Sdk,
            "the {int} calls before the refusal each answered the widget {string} named {string}",
            |c, r| {
                Ok(vec![Op::ExpectValues {
                    of: Regs::need(&r.value, "the calls asked until refused")?,
                    each: json!({"id": c.s(1), "name": c.s(2)}),
                    answered: Some(c.n(0)?),
                    in_order: Vec::new(),
                }])
            }
        ),
        row!(
            Sdk,
            "the batch delivered the widgets {string} in request order",
            |c, r| {
                let pairs: Vec<Value> = c
                    .s(0)
                    .split(',')
                    .map(|pair| {
                        let (id, name) = pair.split_once('=').unwrap_or((pair, ""));
                        json!({"id": id, "name": name})
                    })
                    .collect();
                Ok(vec![Op::ExpectBatch {
                    of: Regs::need(&r.value, "the batch")?,
                    eq: Value::Array(pairs),
                    in_order: true,
                }])
            }
        ),
        row!(Sdk, "the caller received the pages {string}", |c, r| {
            Ok(vec![Op::ExpectPages {
                of: Regs::need(&r.list, "the list")?,
                eq: number_pages(&c.s(0))?,
            }])
        }),
        row!(
            Sdk,
            "the caller received the part pages {string}",
            |c, r| {
                Ok(vec![Op::ExpectPages {
                    of: Regs::need(&r.list, "the list")?,
                    eq: text_pages(&c.s(0)),
                }])
            }
        ),
        row!(Sdk, "the caller received the items {string}", |c, r| {
            Ok(vec![Op::ExpectItems {
                of: Regs::need(&r.list, "the list")?,
                eq: numbers_of(&c.s(0))?,
            }])
        }),
        row!(Sdk, "the caller received the ticks {string}", |c, r| {
            Ok(vec![Op::ExpectTicks {
                of: Regs::need(&r.watch, "the watch")?,
                eq: numbers_of(&c.s(0))?,
            }])
        }),
        row!(
            Sdk,
            "every page the caller received came from the revision cache",
            |_, r| {
                Ok(vec![Op::ExpectFromCache {
                    of: Regs::need(&r.list, "the list")?,
                    is: crate::program::Cached::All,
                }])
            }
        ),
    ]
}

fn walk_end_expectation_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "no page the caller received came from the revision cache",
            |_, r| {
                Ok(vec![Op::ExpectFromCache {
                    of: Regs::need(&r.list, "the list")?,
                    is: crate::program::Cached::None,
                }])
            }
        ),
        row!(Sdk, "the walk is over", |_, r| Ok(vec![Op::ExpectOver {
            of: Regs::need(&r.list, "the list")?
        }])),
        row!(
            Sdk,
            "the list gives nothing after the caller left",
            list_ends
        ),
        row!(
            Sdk,
            "the watch gives nothing after the caller left",
            watch_ends
        ),
        row!(Sdk, "the watch has ended", watch_ends),
        row!(Sdk, "the walk ended without refusal", no_refusal),
        row!(Sdk, "the watch was not refused", no_refusal),
        row!(Sdk, "the first page holds the numbers {string}", |c, r| {
            Ok(vec![Op::ExpectPage {
                of: Regs::need(&r.first_page, "the first page")?,
                numbers: Some(numbers_of(&c.s(0))?),
                has_next: None,
            }])
        }),
        row!(Sdk, "the first page says a next page follows", |_, r| {
            Ok(vec![Op::ExpectPage {
                of: Regs::need(&r.first_page, "the first page")?,
                numbers: None,
                has_next: Some(true),
            }])
        }),
        row!(Sdk, "the first page says no next page follows", |_, r| {
            Ok(vec![Op::ExpectPage {
                of: Regs::need(&r.first_page, "the first page")?,
                numbers: None,
                has_next: Some(false),
            }])
        }),
        row!(
            Sdk,
            "the numbers list exposes the span of its walk",
            |_, r| {
                Ok(vec![Op::ExpectSpan {
                    of: Regs::need(&r.list_span, "the span")?,
                    is: SpanIs::Present,
                }])
            }
        ),
    ]
}

fn span_and_refusal_expectation_rows() -> Vec<Row> {
    vec![
        row!(Sdk, "the numbers list exposes no span", |_, r| {
            Ok(vec![Op::ExpectSpan {
                of: Regs::need(&r.list_span, "the span")?,
                is: SpanIs::Absent,
            }])
        }),
        row!(Sdk, "the call is refused with the code {string}", |c, r| {
            refusal(r, error_code(&c.s(0)))
        }),
        row!(
            Sdk,
            "the call is refused with the platform code {string}",
            |c, r| {
                refusal(
                    r,
                    ErrorExpect {
                        platform: Some(c.s(0)),
                        ..ErrorExpect::default()
                    },
                )
            }
        ),
        row!(Sdk, "the refusal names a wait of {int} ms", |c, r| {
            refusal(
                r,
                ErrorExpect {
                    wait_ms: Some(c.n(0)?),
                    ..ErrorExpect::default()
                },
            )
        }),
        row!(Sdk, "the refusal may be retried", |_c, r| {
            refusal(
                r,
                ErrorExpect {
                    retryable: Some(true),
                    ..ErrorExpect::default()
                },
            )
        }),
        row!(Sdk, "the refusal says {string}", |c, r| {
            refusal(
                r,
                ErrorExpect {
                    says: Some(c.s(0)),
                    ..ErrorExpect::default()
                },
            )
        }),
        row!(Sdk, "the call is refused as unauthenticated", |_, r| {
            refusal(
                r,
                ErrorExpect {
                    unauthenticated: Some(true),
                    ..ErrorExpect::default()
                },
            )
        }),
        row!(Sdk, "the walk is refused", |_, r| refusal(
            r,
            ErrorExpect::default()
        )),
        row!(
            Sdk,
            "the walk is refused with a PageError of kind {string} after {int} pages and {int} items",
            |c, r| refusal(
                r,
                ErrorExpect {
                    class: Some("page".into()),
                    kind: Some(c.s(0)),
                    pages: Some(c.n(1)?),
                    items: Some(c.n(2)?),
                    ..ErrorExpect::default()
                }
            )
        ),
    ]
}

fn static_and_surface_expectation_rows() -> Vec<Row> {
    vec![
        row!(Sdk, "the static answer is {int}", |c, r| {
            Ok(vec![Op::ExpectStatic {
                of: Regs::need(&r.answer, "a static answer")?,
                eq: json!(c.n::<u64>(0)?),
            }])
        }),
        row!(
            Sdk,
            "the echoed fields are the eight the caller sent",
            |_, r| {
                Ok(vec![Op::ExpectValue {
                    of: Regs::need(&r.answer, "the echo")?,
                    fields: eight_fields(),
                }])
            }
        ),
        row!(
            Sdk,
            "the wrapper lists {string} as a {string} method of the surface {string}",
            |c, _| {
                Ok(vec![Op::ExpectSurface {
                    member: c.s(0),
                    kind: c.s(1),
                }])
            }
        ),
    ]
}

/// The fixture method `GetWidget` is counted by.
const GET_WIDGET: &str = "WidgetsService/GetWidget";

/// The widget view the steps call "the view": the first one opened.
fn first_view(r: &Regs) -> Result<OpId, CompileError> {
    nth_view(r, 0, "the view")
}

fn nth_view(r: &Regs, n: usize, what: &str) -> Result<OpId, CompileError> {
    r.views
        .get(n)
        .cloned()
        .ok_or_else(|| CompileError::Build(format!("no earlier step opened {what}")))
}

/// A call of a method of the object `of`, placed as the latest outcome.
fn object_call(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    of: OpId,
    method: &str,
    args: Value,
) -> Result<OpId, CompileError> {
    let id = r.fresh();
    r.place(
        ops,
        Op::ObjectCall {
            id,
            of,
            method: method.to_owned(),
            args,
        },
    )
}

/// A call of a method of `of` whose answer is judged to be `eq`.
fn object_answer(
    r: &mut Regs,
    of: OpId,
    method: &str,
    args: Value,
    eq: Value,
) -> Result<Vec<Op>, CompileError> {
    let mut ops = Vec::new();
    let answer = object_call(r, &mut ops, of, method, args)?;
    ops.push(Op::ExpectStatic { of: answer, eq });
    Ok(ops)
}

/// A method of `of` that returns a sub-object, placed as the latest outcome.
fn object_sub(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    of: OpId,
    method: &str,
) -> Result<OpId, CompileError> {
    let id = r.fresh();
    r.place(
        ops,
        Op::ObjectSub {
            id,
            of,
            method: method.to_owned(),
        },
    )
}

/// An export of the widgets client that takes the objects `of`.
fn object_pass(r: &mut Regs, ops: &mut Vec<Op>, of: Vec<OpId>) -> Result<OpId, CompileError> {
    let sdk = r.sdk(ops);
    let id = r.fresh();
    r.place(
        ops,
        Op::ObjectPass {
            id,
            sdk,
            client: Client::Widgets,
            method: "same_widget".into(),
            of,
        },
    )
}

/// Opens the view of the widget a step names; it is the next of the views the
/// steps call "the first", "the second" and "the third".
fn open_view(c: &Captures, r: &mut Regs) -> Ops {
    let mut ops = Vec::new();
    let sdk = r.sdk(&mut ops);
    let id = r.fresh();
    let trace = r.trace.clone();
    let view = r.place(
        &mut ops,
        Op::ObjectOpen {
            id,
            sdk,
            client: Client::Widgets,
            method: "open_view".into(),
            args: json!({"id": c.s(0)}),
            trace,
        },
    )?;
    r.views.push(view);
    Ok(ops)
}

fn release_view(_: &Captures, r: &mut Regs) -> Ops {
    Ok(vec![Op::ObjectRelease { of: first_view(r)? }])
}

fn live_views(c: &Captures, r: &mut Regs) -> Ops {
    let mut ops = Vec::new();
    let sdk = r.sdk(&mut ops);
    let count = c.n::<u32>(0)?;
    ops.extend(object_answer(
        r,
        sdk,
        "live_views",
        json!({}),
        json!(count),
    )?);
    Ok(ops)
}

fn same_widget(r: &mut Regs, other: usize, same: bool) -> Ops {
    let of = vec![first_view(r)?, nth_view(r, other, "the view")?];
    let mut ops = Vec::new();
    let answer = object_pass(r, &mut ops, of)?;
    ops.push(Op::ExpectStatic {
        of: answer,
        eq: json!(same),
    });
    Ok(ops)
}

fn object_rows() -> Vec<Row> {
    let mut rows = object_fixture_rows();
    rows.extend(object_view_rows());
    rows.extend(object_call_rows());
    rows.extend(object_stream_rows());
    rows
}

/// Opens a watch of the view; it is the watch the later steps read.
fn open_view_watch(r: &mut Regs, ops: &mut Vec<Op>) -> Result<OpId, CompileError> {
    let of = first_view(r)?;
    let id = r.fresh();
    ops.push(Op::ObjectStream {
        id: id.clone(),
        of,
        objects: Vec::new(),
        method: "watch".into(),
        args: json!({"ticks": r.ticks}),
    });
    r.watch = Some(id.clone());
    Ok(id)
}

/// Opens a watch through the widgets client export that takes the view.
fn open_watch_taking_view(_: &Captures, r: &mut Regs) -> Ops {
    let view = first_view(r)?;
    let mut ops = Vec::new();
    let sdk = r.sdk(&mut ops);
    let id = r.fresh();
    ops.push(Op::ObjectStream {
        id: id.clone(),
        of: sdk,
        objects: vec![view],
        method: "watch_view".into(),
        args: json!({"ticks": r.ticks}),
    });
    r.watch = Some(id);
    Ok(ops)
}

fn object_stream_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller has opened a watch that takes the view through the SDK",
            open_watch_taking_view
        ),
        row!(
            Sdk,
            "the caller has opened a watch of the view through the SDK",
            |_, r| {
                let mut ops = Vec::new();
                open_view_watch(r, &mut ops)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller has watched the view and left after {int} ticks",
            |c, r| {
                let mut ops = Vec::new();
                let of = open_view_watch(r, &mut ops)?;
                let id = r.fresh();
                r.place(
                    &mut ops,
                    Op::WatchCollect {
                        id,
                        of,
                        leave_after: Some(c.n(0)?),
                    },
                )?;
                Ok(ops)
            }
        ),
        row!(Sdk, "the caller closes the watches of the view", |_, r| {
            let mut ops = Vec::new();
            let of = first_view(r)?;
            let closed = object_call(r, &mut ops, of, "close_watches", json!({}))?;
            ops.push(Op::ExpectNoError { of: closed });
            Ok(ops)
        }),
    ]
}

fn object_fixture_rows() -> Vec<Row> {
    vec![
        row!(
            Fixture,
            "the widgets server has the widget {string} named {string} of kind {string}",
            |c, _| {
                Ok(vec![fx(
                    "widget",
                    json!({"id": c.s(0), "name": c.s(1), "kind": c.s(2)}),
                )])
            }
        ),
        row!(
            Fixture,
            "the widgets server takes {int} ms to answer each widget",
            |c, _| { Ok(vec![fx("widget_delay", json!({"ms": c.n::<u64>(0)?}))]) }
        ),
        row!(
            Fixture,
            "the server served {int} request\\(s\\) to GetWidget",
            |c, _| {
                Ok(vec![fx(
                    "count",
                    json!({"eq": c.n::<u32>(0)?, "method": GET_WIDGET}),
                )])
            }
        ),
    ]
}

fn object_view_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller opens the view of the widget {string} through the SDK",
            open_view
        ),
        row!(
            Sdk,
            "the caller opens a second view of the widget {string} through the SDK",
            open_view
        ),
        row!(
            Sdk,
            "the caller opens a third view of the widget {string} through the SDK",
            open_view
        ),
        row!(
            Sdk,
            "the caller has opened the view of the widget {string} through the SDK",
            open_view
        ),
        row!(
            Sdk,
            "the caller has opened a second view of the widget {string} through the SDK",
            open_view
        ),
        row!(Sdk, "the live views are {int}", live_views),
        row!(Sdk, "the caller has read the label of the view", |_, r| {
            let mut ops = Vec::new();
            let of = first_view(r)?;
            r.label = Some(object_sub(r, &mut ops, of, "label")?);
            Ok(ops)
        }),
        row!(Sdk, "the caller lets go of the view", release_view),
        row!(Sdk, "the caller releases the view", release_view),
        row!(Sdk, "the caller has released the view", release_view),
        row!(
            Sdk,
            "the caller drops the views without releasing them and the host collects its garbage",
            |_, r| {
                r.views.clear();
                Ok(vec![Op::ObjectCollect])
            }
        ),
        row!(Sdk, "the caller reloads the view", |_, r| {
            let mut ops = Vec::new();
            let of = first_view(r)?;
            r.reloaded = Some(object_call(r, &mut ops, of, "reload", json!({}))?);
            Ok(ops)
        }),
    ]
}

fn object_call_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller reloads the view and lets go of it while the reload is pending",
            |_, r| {
                let view = first_view(r)?;
                let (pending, joined) = (r.fresh(), r.fresh());
                let reload = Op::ObjectCall {
                    id: pending.clone(),
                    of: view.clone(),
                    method: "reload".into(),
                    args: json!({}),
                };
                r.last = Some(joined.clone());
                r.reloaded = Some(joined.clone());
                Ok(vec![
                    Op::Spawn {
                        id: pending.clone(),
                        run: Box::new(reload),
                    },
                    Op::ObjectRelease { of: view },
                    Op::Join {
                        id: joined,
                        of: pending,
                    },
                ])
            }
        ),
        row!(
            Sdk,
            "the caller calls the name, the label and the kind check of the view",
            |_, r| {
                let (mut ops, view) = (Vec::new(), first_view(r)?);
                let name = object_call(r, &mut ops, view.clone(), "name", json!({}))?;
                let label = object_sub(r, &mut ops, view.clone(), "label")?;
                let kind = object_call(r, &mut ops, view, "kind_is", json!({"kind": "tool"}))?;
                r.calls = vec![name, label, kind];
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller asks whether the first and second views show the same widget",
            |_, r| {
                let of = vec![first_view(r)?, nth_view(r, 1, "a second view")?];
                let mut ops = Vec::new();
                object_pass(r, &mut ops, of)?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "each of the three calls is refused with the code {string}",
            |c, r| {
                ensure_calls(r)?;
                Ok(r.calls
                    .iter()
                    .map(|call| Op::ExpectError {
                        of: call.clone(),
                        check: error_code(&c.s(0)),
                    })
                    .collect())
            }
        ),
        row!(Sdk, "no call is refused", no_refusal),
    ]
}

fn object_answer_rows() -> Vec<Row> {
    vec![
        row!(Sdk, "the name of the view is {string}", |c, r| {
            let of = first_view(r)?;
            object_answer(r, of, "name", json!({}), json!(c.s(0)))
        }),
        row!(Sdk, "the label of the view reads {string}", |c, r| {
            let (mut ops, view) = (Vec::new(), first_view(r)?);
            let label = object_sub(r, &mut ops, view, "label")?;
            ops.extend(object_answer(r, label, "text", json!({}), json!(c.s(0)))?);
            Ok(ops)
        }),
        row!(Sdk, "the label read before still reads {string}", |c, r| {
            let label = Regs::need(&r.label, "a label read")?;
            object_answer(r, label, "text", json!({}), json!(c.s(0)))
        }),
        row!(Sdk, "the view is of the kind {string}", |c, r| {
            let of = first_view(r)?;
            object_answer(r, of, "kind_is", json!({"kind": c.s(0)}), json!(true))
        }),
        row!(Sdk, "the view is not of the kind {string}", |c, r| {
            let of = first_view(r)?;
            object_answer(r, of, "kind_is", json!({"kind": c.s(0)}), json!(false))
        }),
        row!(Sdk, "the reloaded view is named {string}", reloaded_named),
        row!(
            Sdk,
            "the reload answers a view named {string}",
            reloaded_named
        ),
        row!(
            Sdk,
            "the first and second views show the same widget",
            |_, r| same_widget(r, 1, true)
        ),
        row!(
            Sdk,
            "the first and third views do not show the same widget",
            |_, r| same_widget(r, 2, false)
        ),
    ]
}

/// The refusal the steps judge: the latest call that made one.
fn refusal_of_call(r: &Regs) -> Result<OpId, CompileError> {
    Regs::need(&r.value, "a call that was refused")
}

/// Renders the refusal of the latest call in `locale`; the rendering is not
/// "the latest" outcome, so later steps still judge the refusal itself.
pub(super) fn render(
    r: &mut Regs,
    locale: &str,
    time_zone: Option<String>,
) -> Result<(OpId, Op), CompileError> {
    let of = refusal_of_call(r)?;
    let id = r.fresh();
    Ok((
        id.clone(),
        Op::CatalogRender {
            id,
            of,
            locale: locale.to_owned(),
            time_zone,
        },
    ))
}

/// The rendering of the refusal in `locale` is judged to be `text` with `hint`
/// (`None` states that there is none).
fn rendered(
    r: &mut Regs,
    locale: &str,
    time_zone: Option<String>,
    text: &str,
    hint: Option<&str>,
) -> Ops {
    let (id, op) = render(r, locale, time_zone)?;
    Ok(vec![
        op,
        Op::ExpectValue {
            of: id,
            fields: json!({"text": text, "hint": hint}),
        },
    ])
}

/// The chunk imports the lane recorded are exactly `chunks`.
fn chunks_are(r: &mut Regs, chunks: Value) -> Vec<Op> {
    let id = r.fresh();
    vec![
        Op::CatalogChunks { id: id.clone() },
        Op::ExpectStatic { of: id, eq: chunks },
    ]
}

/// `<emitter>/<locale>` of each of the two emitters of the fixture, imported
/// `times` times.
fn chunks_of(locale: &str, times: u32) -> Value {
    json!({(format!("bones/{locale}")): times, (format!("{CATALOG_EMITTER}/{locale}")): times})
}

fn catalog_rows() -> Vec<Row> {
    vec![
        row!(
            Fixture,
            "the widgets server refuses the widget {string} as {string} with the holder {string}",
            |c, _| {
                Ok(vec![fx(
                    "refuse_widget",
                    json!({"id": c.s(0), "code": c.s(1), "holder": c.s(2)}),
                )])
            }
        ),
        row!(
            Fixture,
            "the widgets server refuses the widget {string} as {string} until {string}",
            |c, _| {
                Ok(vec![fx(
                    "refuse_widget",
                    json!({"id": c.s(0), "code": c.s(1), "until": c.s(2)}),
                )])
            }
        ),
        row!(
            Fixture,
            "the widgets server refuses the widget {string} as {string}",
            |c, _| {
                Ok(vec![fx(
                    "refuse_widget",
                    json!({"id": c.s(0), "code": c.s(1)}),
                )])
            }
        ),
        row!(
            Sdk,
            "the call is refused with the code {string} from the emitter {string} with the platform code {string} and the Connect code {string}",
            |c, r| {
                refusal(
                    r,
                    ErrorExpect {
                        code: Some(c.s(0)),
                        emitter: Some(c.s(1)),
                        platform: Some(c.s(2)),
                        connect: Some(c.s(3)),
                        ..ErrorExpect::default()
                    },
                )
            }
        ),
        row!(
            Sdk,
            "the refusal renders in {string} as {string} with the hint {string}",
            |c, r| rendered(r, &c.s(0), None, &c.s(1), Some(&c.s(2)))
        ),
        row!(
            Sdk,
            "the refusal renders in {string} as {string} with no hint",
            |c, r| rendered(r, &c.s(0), None, &c.s(1), None)
        ),
        row!(
            Sdk,
            "the refusal renders in {string} in the time zone {string} as {string} with no hint",
            |c, r| rendered(r, &c.s(0), Some(c.s(1)), &c.s(2), None)
        ),
        row!(
            Sdk,
            "the refusal renders in {string} as the catalog title of {string} with the holder {string}",
            |c, r| {
                let (id, op) = render(r, &c.s(0), None)?;
                let title = json!({(CATALOG_TITLE_KEY): {
                    "code": c.s(1), "locale": c.s(0), "args": {"holder": c.s(2)},
                }});
                Ok(vec![
                    op,
                    Op::ExpectValue {
                        of: id,
                        fields: json!({"text": title}),
                    },
                ])
            }
        ),
        row!(
            Sdk,
            "rendering the refusal in {string} is refused with the rule {string}",
            |c, r| {
                let (id, op) = render(r, &c.s(0), None)?;
                Ok(vec![
                    op,
                    Op::ExpectError {
                        of: id,
                        check: ErrorExpect {
                            class: Some("format".into()),
                            code: Some(c.s(1)),
                            ..ErrorExpect::default()
                        },
                    },
                ])
            }
        ),
    ]
}

fn catalog_load_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "the caller loads the error catalog {string}",
            |c, _| { Ok(vec![Op::CatalogLoad { locale: c.s(0) }]) }
        ),
        row!(
            Sdk,
            "the caller is loading the error catalog {string}",
            |c, r| {
                let first = r.fresh();
                r.pending = Some(Pending {
                    id: first.clone(),
                    gated: false,
                });
                Ok(vec![Op::Spawn {
                    id: first,
                    run: Box::new(Op::CatalogLoad { locale: c.s(0) }),
                }])
            }
        ),
        row!(
            Sdk,
            "the caller loads the error catalog {string} while that load is pending",
            |c, r| {
                let first = r
                    .pending
                    .take()
                    .ok_or_else(|| CompileError::Build("no load is pending".into()))?
                    .id;
                let second = r.fresh();
                let (joined_first, joined_second) = (r.fresh(), r.fresh());
                Ok(vec![
                    Op::Spawn {
                        id: second.clone(),
                        run: Box::new(Op::CatalogLoad { locale: c.s(0) }),
                    },
                    Op::Join {
                        id: joined_first.clone(),
                        of: first,
                    },
                    Op::Join {
                        id: joined_second.clone(),
                        of: second,
                    },
                    Op::ExpectNoError { of: joined_first },
                    Op::ExpectNoError { of: joined_second },
                ])
            }
        ),
        row!(Sdk, "no catalog chunk was imported", |_, r| Ok(chunks_are(
            r,
            json!({})
        ))),
        row!(
            Sdk,
            "the catalog chunks imported are the {string} and {string} chunks of {string} and nothing else",
            |c, r| {
                let (bones, service, locale) = (c.s(0), c.s(1), c.s(2));
                Ok(chunks_are(
                    r,
                    json!({(format!("{bones}/{locale}")): 1, (format!("{service}/{locale}")): 1}),
                ))
            }
        ),
        row!(
            Sdk,
            "each catalog chunk of {string} was imported once",
            |c, r| { Ok(chunks_are(r, chunks_of(&c.s(0), 1))) }
        ),
    ]
}

fn ensure_calls(r: &Regs) -> Result<(), CompileError> {
    if r.calls.is_empty() {
        return Err(CompileError::Build("no earlier step made the calls".into()));
    }
    Ok(())
}

fn reloaded_named(c: &Captures, r: &mut Regs) -> Ops {
    let of = Regs::need(&r.reloaded, "a reloaded view")?;
    object_answer(r, of, "name", json!({}), json!(c.s(0)))
}

fn no_refusal(_: &Captures, r: &mut Regs) -> Ops {
    Ok(vec![Op::ExpectNoError {
        of: Regs::need(&r.last, "a call that can be refused")?,
    }])
}

fn cache_rows() -> Vec<Row> {
    vec![
        row!(
            Sdk,
            "a second SDK has filled the revision cache with the numbers list",
            |_, r| {
                let mut ops = Vec::new();
                fill(r, &mut ops, Through::OwnSdk, numbers_call())?;
                Ok(ops)
            }
        ),
        row!(Sdk, "the revision cache holds the numbers list", |_, r| {
            let mut ops = Vec::new();
            fill(r, &mut ops, Through::OwnSdk, numbers_call())?;
            Ok(ops)
        }),
        row!(
            Sdk,
            "the caller's session holds the numbers list",
            |_, r| {
                let mut ops = Vec::new();
                fill(r, &mut ops, Through::Session, numbers_call())?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the revision cache holds the parts of the widget {string}",
            |c, r| {
                let mut ops = Vec::new();
                fill(r, &mut ops, Through::OwnSdk, parts_call(&c.s(0)))?;
                Ok(ops)
            }
        ),
        row!(
            Sdk,
            "the caller reads the numbers list through the same session",
            |_, r| {
                let mut ops = Vec::new();
                let sdk = Regs::need(&r.sdk, "the session")?;
                let list = open_list(r, &mut ops, sdk, numbers_call(), None, None);
                walk(r, &mut ops, list, By::Pages, None)?;
                Ok(ops)
            }
        ),
        row!(Sdk, "the caller's revision cache is empty", |_, r| {
            if r.cache_owners.is_empty() {
                return Err(CompileError::Build(
                    "no step filled the revision cache".into(),
                ));
            }
            Ok(r.cache_owners
                .iter()
                .cloned()
                .map(|who| probe(who, false))
                .collect())
        }),
        row!(
            Sdk,
            "the revision cache still holds the numbers list",
            |_, r| Ok(vec![probe(r.who()?, true)])
        ),
        row!(
            Sdk,
            "the revision cache still holds the numbers list of the other caller",
            |_, r| { Ok(vec![probe(other_owner(r)?, true)]) }
        ),
        row!(
            Sdk,
            "the revision cache no longer holds the numbers list of the caller who was replaying",
            |_, r| { Ok(vec![probe(affected(r)?, false)]) }
        ),
    ]
}

/// A caller whose walk filled the cache and who is not the one affected.
fn other_owner(r: &Regs) -> Result<Identity, CompileError> {
    let hit = affected(r)?;
    r.cache_owners
        .iter()
        .find(|owner| **owner != hit)
        .cloned()
        .ok_or_else(|| CompileError::Build("no other caller filled the revision cache".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(subject: &str) -> Identity {
        Identity {
            subject: subject.to_owned(),
            org: "acme".to_owned(),
        }
    }

    fn regs_with(set: impl FnOnce(&mut Regs)) -> Regs {
        let mut regs = Regs::default();
        set(&mut regs);
        regs
    }

    fn fixture_json(op: &Op) -> &Value {
        let Op::Fixture { json } = op else {
            panic!("not a fixture op: {op:?}");
        };
        json
    }

    fn build_error(result: Result<impl std::fmt::Debug, CompileError>) -> String {
        match result {
            Err(CompileError::Build(why)) => why,
            other => panic!("not a build error: {other:?}"),
        }
    }

    #[test]
    fn number_pages_split_on_bars_and_commas() {
        assert_eq!(
            number_pages("1,2|3,4|5").unwrap(),
            json!([[1, 2], [3, 4], [5]])
        );
        assert_eq!(number_pages("").unwrap(), json!([]));
        assert_eq!(numbers_of("7").unwrap(), json!([7]));
        assert_eq!(numbers_of("").unwrap(), json!([]));
    }

    #[test]
    fn a_page_that_is_not_a_number_names_the_text() {
        assert_eq!(build_error(numbers_of("1,x")), "`x` is not a number");
        assert_eq!(build_error(number_pages("1|-2")), "`-2` is not a number");
    }

    #[test]
    fn text_pages_split_on_bars_and_commas() {
        assert_eq!(
            text_pages("bolt,nut|washer"),
            json!([["bolt", "nut"], ["washer"]])
        );
        assert_eq!(text_pages(""), json!([]));
    }

    #[test]
    fn a_fixture_op_carries_its_fields_and_a_refusal_merges_its_extras() {
        assert_eq!(
            fixture_json(&sized_pages(3, 10)),
            &json!({"op": "pages_seq", "pages": 3, "size": 10})
        );
        assert_eq!(
            fixture_json(&refuse("numbers", 2, "unavailable", json!({"after": 1}))),
            &json!({
                "op": "refuse", "service": "numbers", "first": 2,
                "kind": "unavailable", "after": 1,
            })
        );
        assert_eq!(
            fixture_json(&refuse("numbers", 0, "internal", json!(null))),
            &json!({"op": "refuse", "service": "numbers", "first": 0, "kind": "internal"})
        );
        assert_eq!(
            eight_fields().as_object().map(serde_json::Map::len),
            Some(8)
        );
        assert_eq!(eight_fields()["serial"], json!("9007199254740993"));
    }

    #[test]
    fn captures_make_an_identity_and_the_canned_calls() {
        let who = identity(&Captures(vec!["ada".to_owned(), "acme".to_owned()]));
        assert_eq!(who, named("ada"));
        assert_eq!(numbers_call(), (Client::Numbers, "list", json!({})));
        assert_eq!(
            parts_call("w1"),
            (
                Client::Widgets,
                "list_widget_parts",
                json!({"widget_id": "w1"})
            )
        );
    }

    #[test]
    fn expectation_helpers_build_their_ops() {
        assert_eq!(
            error_code("CANCELED"),
            ErrorExpect {
                code: Some("CANCELED".to_owned()),
                ..ErrorExpect::default()
            }
        );
        assert_eq!(
            source(SourceMode::RefreshSame),
            vec![Op::HostSource {
                mode: SourceMode::RefreshSame
            }]
        );
        assert_eq!(
            tracer(Vec::new(), Some("ok"), Some(true)),
            vec![Op::ExpectTracer {
                spans: Vec::new(),
                all_ended: Some("ok".to_owned()),
                carried: Some(true),
            }]
        );
        assert_eq!(
            probe(named("ada"), true),
            Op::ExpectCache {
                client: Client::Numbers,
                method: "list".to_owned(),
                args: json!({}),
                holds: true,
                who: Some(named("ada")),
            }
        );
    }

    #[test]
    fn a_refusal_needs_a_call_that_can_be_refused() {
        let mut regs = Regs::default();
        assert!(
            build_error(refusal(&regs, error_code("X"))).contains("a call that can be refused")
        );
        assert!(
            build_error(no_refusal(&Captures::default(), &mut regs))
                .contains("a call that can be refused")
        );
        regs.last = Some("o9".to_owned());
        assert_eq!(
            refusal(&regs, error_code("X")).unwrap(),
            vec![Op::ExpectError {
                of: "o9".to_owned(),
                check: error_code("X"),
            }]
        );
        assert_eq!(
            no_refusal(&Captures::default(), &mut regs).unwrap(),
            vec![Op::ExpectNoError {
                of: "o9".to_owned()
            }]
        );
    }

    #[test]
    fn the_caller_whose_cache_is_affected_is_the_walker_else_the_caller_now() {
        let mut regs = Regs::default();
        assert!(build_error(affected(&regs)).contains("no step named the caller"));
        regs.caller = Some(named("ada"));
        assert_eq!(affected(&regs).unwrap(), named("ada"));
        regs.list_owner = Some(named("bob"));
        assert_eq!(affected(&regs).unwrap(), named("bob"));
    }

    #[test]
    fn another_owner_is_a_cache_filler_other_than_the_affected_caller() {
        let mut regs = regs_with(|r| {
            r.caller = Some(named("ada"));
            r.cache_owners = vec![named("ada")];
        });
        assert!(build_error(other_owner(&regs)).contains("no other caller"));
        regs.cache_owners.push(named("bob"));
        assert_eq!(other_owner(&regs).unwrap(), named("bob"));
    }

    #[test]
    fn a_written_bearer_is_sent_as_is_unless_it_names_the_caller() {
        let mut regs = Regs::default();
        assert_eq!(sent_credential(&regs, "Bearer x").unwrap(), "Bearer x");
        assert!(build_error(sent_credential(&regs, "Bearer caller")).contains("the caller"));
        regs.caller = Some(named("ada"));
        assert_eq!(
            sent_credential(&regs, "Bearer caller").unwrap(),
            "Bearer bones:ada:acme"
        );
    }

    #[test]
    fn a_list_open_registers_the_list_its_span_and_its_owner() {
        let mut regs = regs_with(|r| r.caller = Some(named("ada")));
        let mut ops = Vec::new();
        let list = open_list(
            &mut regs,
            &mut ops,
            "o0".to_owned(),
            numbers_call(),
            Some(5),
            None,
        );
        assert_eq!(ops.len(), 2);
        assert!(matches!(
            &ops[0],
            Op::ListOpen { id, sdk, page_size: Some(5), prefetch: None, .. }
                if *id == list && sdk == "o0"
        ));
        assert!(matches!(&ops[1], Op::ListSpan { of, .. } if *of == list));
        assert_eq!(regs.list, Some(list));
        assert_eq!(regs.list_owner, Some(named("ada")));
        assert!(regs.list_span.is_some());
    }

    #[test]
    fn a_walk_places_its_op_and_becomes_the_latest_outcome() {
        let mut regs = Regs::default();
        let mut ops = Vec::new();
        let id = walk(&mut regs, &mut ops, "l1".to_owned(), By::Items, Some(2)).unwrap();
        assert_eq!(regs.last, Some(id.clone()));
        assert_eq!(
            ops,
            vec![Op::Walk {
                id,
                of: "l1".to_owned(),
                by: By::Items,
                leave_after: Some(2),
                scoped: Scoped::None,
            }]
        );
    }

    #[test]
    fn a_fill_needs_a_caller_and_records_each_owner_once() {
        let mut regs = Regs::default();
        let mut ops = Vec::new();
        assert!(
            build_error(fill(&mut regs, &mut ops, Through::OwnSdk, numbers_call()))
                .contains("no step named the caller")
        );
        regs.caller = Some(named("ada"));
        fill(&mut regs, &mut ops, Through::OwnSdk, numbers_call()).unwrap();
        fill(&mut regs, &mut ops, Through::Session, numbers_call()).unwrap();
        assert_eq!(regs.cache_owners, vec![named("ada")]);
        assert!(regs.sdk.is_some());
        assert!(ops.contains(&Op::HostForget));
        assert_eq!(
            ops.iter()
                .filter(|op| matches!(op, Op::Open { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn a_call_is_a_value_outcome_carrying_the_trace() {
        let mut regs = regs_with(|r| r.trace = Some("00-t".to_owned()));
        let mut ops = Vec::new();
        call(
            &mut regs,
            &mut ops,
            "o0".to_owned(),
            "get",
            Client::Widgets,
            json!({"id": "w"}),
        )
        .unwrap();
        assert!(matches!(
            &ops[0],
            Op::Call { method, client: Client::Widgets, trace: Some(trace), .. }
                if method == "get" && trace == "00-t"
        ));
        assert_eq!(regs.value, regs.last);
        assert!(regs.value.is_some());
    }

    #[test]
    fn a_batch_opens_with_its_ids_and_reads_into_the_value() {
        let mut regs = Regs::default();
        let mut ops = Vec::new();
        let batch = open_batch(&Captures(vec!["a,b".to_owned()]), &mut regs, &mut ops);
        assert!(matches!(
            ops.last(),
            Some(Op::BatchOpen { ids, .. }) if ids == &["a".to_owned(), "b".to_owned()]
        ));
        assert_eq!(regs.batch, Some(batch.clone()));
        read_batch(&mut regs, &mut ops, batch.clone()).unwrap();
        assert!(matches!(ops.last(), Some(Op::BatchRead { of, .. }) if *of == batch));
        assert_eq!(regs.value, regs.last);
    }

    #[test]
    fn list_steps_need_the_list_and_act_on_it() {
        let none = Captures::default();
        let mut regs = Regs::default();
        for build in [list_ends, read_next, read_first, cancel_list] {
            assert!(build_error(build(&none, &mut regs)).contains("the list"));
        }
        regs.list = Some("l1".to_owned());
        assert!(matches!(
            list_ends(&none, &mut regs).unwrap().as_slice(),
            [Op::ListNext { of, .. }, Op::ExpectOver { of: over }] if of == "l1" && over == "l1"
        ));
        assert!(matches!(
            read_next(&none, &mut regs).unwrap().as_slice(),
            [Op::ListNext { of, .. }] if of == "l1"
        ));
        assert!(regs.last.is_some());
        assert!(matches!(
            read_first(&none, &mut regs).unwrap().as_slice(),
            [Op::ListFirstPage { of, .. }] if of == "l1"
        ));
        assert_eq!(regs.first_page, regs.last);
        assert_eq!(
            cancel_list(&none, &mut regs).unwrap(),
            vec![Op::ListCancel {
                of: "l1".to_owned()
            }]
        );
    }

    #[test]
    fn watch_steps_need_the_watch_and_act_on_it() {
        let none = Captures::default();
        let mut regs = Regs::default();
        assert!(build_error(watch_ends(&none, &mut regs)).contains("the watch"));
        assert!(build_error(read_tick(&none, &mut regs)).contains("the watch"));
        regs.watch = Some("w1".to_owned());
        assert!(matches!(
            watch_ends(&none, &mut regs).unwrap().as_slice(),
            [Op::WatchNext { of, .. }, Op::ExpectOver { of: over }] if of == "w1" && over == "w1"
        ));
        assert!(matches!(
            read_tick(&none, &mut regs).unwrap().as_slice(),
            [Op::WatchNext { of, .. }] if of == "w1"
        ));
    }

    #[test]
    fn a_watch_opens_with_its_ticks_and_collects_them() {
        let mut regs = regs_with(|r| r.ticks = 4);
        let ops = watch(&mut regs, Some(2)).unwrap();
        assert!(matches!(
            ops.as_slice(),
            [
                Op::Open { .. },
                Op::WatchOpen { ticks: 4, .. },
                Op::WatchCollect {
                    leave_after: Some(2),
                    ..
                }
            ]
        ));
        assert!(regs.watch.is_some());
    }

    #[test]
    fn a_numbers_walk_opens_the_list_and_walks_it() {
        let mut regs = Regs::default();
        let ops = walk_numbers(&mut regs, By::Pages, Some(1)).unwrap();
        assert!(matches!(
            ops.as_slice(),
            [
                Op::Open { .. },
                Op::ListOpen { .. },
                Op::ListSpan { .. },
                Op::Walk {
                    by: By::Pages,
                    leave_after: Some(1),
                    ..
                }
            ]
        ));
    }

    #[test]
    fn numbers_open_on_the_alternate_address_and_ask_for_fetch_ahead() {
        let mut regs = Regs::default();
        let ops = open_numbers(&mut regs, Some(2), true, Some(3));
        assert!(matches!(
            ops.as_slice(),
            [
                Op::Open {
                    base: Base::Alt,
                    ..
                },
                Op::ListOpen {
                    prefetch: Some(2),
                    ..
                },
                Op::ListSpan { .. },
                Op::ListWithPrefetch { pages: 3, .. }
            ]
        ));
        assert!(regs.alt.is_some());
        let mut plain = Regs::default();
        let ops = open_numbers(&mut plain, None, false, None);
        assert!(matches!(
            ops.as_slice(),
            [
                Op::Open {
                    base: Base::Server,
                    ..
                },
                Op::ListOpen { .. },
                Op::ListSpan { .. }
            ]
        ));
        assert!(plain.alt.is_none());
    }

    #[test]
    fn a_held_read_is_pending_until_joined_and_released_only_when_gated() {
        let mut regs = Regs::default();
        assert!(build_error(held_next_read(&mut regs, 1, true)).contains("the list"));
        regs.list = Some("l1".to_owned());
        let ops = held_next_read(&mut regs, 2, true).unwrap();
        assert!(matches!(
            ops.as_slice(),
            [Op::GateHold { nth: 2 }, Op::Spawn { .. }, Op::GateAwaitHeld]
        ));
        let pending = regs.pending.clone().expect("pending");
        assert!(pending.gated);
        let ops = join_pending(&mut regs).unwrap();
        assert!(matches!(
            ops.as_slice(),
            [Op::GateRelease, Op::Join { of, .. }] if *of == pending.id
        ));
        assert!(regs.pending.is_none());
        assert!(build_error(join_pending(&mut regs)).contains("no read is pending"));
        held_next_read(&mut regs, 1, false).unwrap();
        assert!(matches!(
            join_pending(&mut regs).unwrap().as_slice(),
            [Op::Join { .. }]
        ));
    }

    #[test]
    fn a_held_widget_call_is_abandoned_and_then_joined_without_a_release() {
        let mut regs = Regs::default();
        assert!(build_error(abort_pending(&regs)).contains("no call is pending"));
        let ops = held_widget_call(&mut regs, "w1", 1);
        assert!(matches!(
            ops.as_slice(),
            [
                Op::Open { .. },
                Op::GateHold { nth: 1 },
                Op::Spawn { run, .. },
                Op::GateAwaitHeld,
            ] if matches!(&**run, Op::Call { method, args, .. }
                if method == "get_widget" && args["id"] == "w1")
        ));
        let pending = regs.pending.clone().expect("pending");
        assert!(!pending.gated);
        assert!(matches!(
            abort_pending(&regs).unwrap().as_slice(),
            [Op::CallAbort { of }] if *of == pending.id
        ));
        assert!(matches!(
            join_pending(&mut regs).unwrap().as_slice(),
            [Op::Join { of, .. }] if *of == pending.id
        ));
        assert!(regs.pending.is_none());
    }

    /// The ops the row that matches the step `text` lowers it to.
    fn lowered(text: &str, regs: &mut Regs) -> Vec<Op> {
        let (row, caught) = table()
            .iter()
            .find_map(|row| {
                super::super::Pattern::new(row.pattern)
                    .ok()?
                    .captures(text)
                    .map(|caught| (row, caught))
            })
            .unwrap_or_else(|| panic!("no row matches `{text}`"));
        (row.build)(&caught, regs).unwrap()
    }

    #[test]
    fn a_fixture_row_serves_one_widget_per_id() {
        let ops = lowered(
            "the widgets server has the widgets \"w1,w2\" named \"Anvil\"",
            &mut Regs::default(),
        );
        let served: Vec<&Value> = ops.iter().map(fixture_json).collect();
        assert_eq!(
            served,
            [
                &json!({"op": "widget", "id": "w1", "name": "Anvil"}),
                &json!({"op": "widget", "id": "w2", "name": "Anvil"}),
            ]
        );
    }

    #[test]
    fn one_concurrent_call_is_asked_per_id_and_its_outcome_is_the_value() {
        let mut regs = Regs::default();
        let ops = lowered(
            "the caller gets the widgets \"w1,w2,w3\" through the SDK in concurrent calls",
            &mut regs,
        );
        let Some(Op::CallEach {
            id,
            client: Client::Widgets,
            method,
            each,
            ..
        }) = ops.last()
        else {
            panic!("not one call per id: {ops:?}");
        };
        assert_eq!(method, "get_widget");
        assert_eq!(
            each,
            &[
                json!({"id": "w1"}),
                json!({"id": "w2"}),
                json!({"id": "w3"})
            ]
        );
        assert_eq!(regs.value.as_ref(), Some(id));
        assert_eq!(regs.last.as_ref(), Some(id));
    }

    #[test]
    fn each_concurrent_call_is_expected_to_answer_its_own_widget_in_order() {
        let mut regs = regs_with(|r| r.value = Some("o3".to_owned()));
        let ops = lowered(
            "every concurrent call answered its own widget out of \"w2,w1\" named \"Anvil\"",
            &mut regs,
        );
        assert_eq!(
            ops,
            vec![Op::ExpectValues {
                of: "o3".to_owned(),
                each: json!({"name": "Anvil"}),
                answered: None,
                in_order: vec![json!({"id": "w2"}), json!({"id": "w1"})],
            }]
        );
        let none = Captures(vec!["w1".to_owned(), "Anvil".to_owned()]);
        let row = table()
            .iter()
            .find(|row| row.pattern.contains("its own widget"))
            .unwrap();
        assert!(build_error((row.build)(&none, &mut Regs::default())).contains("the concurrent"));
    }

    #[test]
    fn call_spans_and_client_spans_of_a_name_are_counted_together() {
        let step = |text: &str| lowered(text, &mut Regs::default());
        let both =
            step("the tracer started 1 call span and 1 client span named \"contract.v1.W/Get\"");
        let more =
            step("the tracer started 2 call spans and 1 client span named \"contract.v1.W/Get\"");
        let counted = |ops: &[Op]| match ops {
            [Op::ExpectTracer { spans, .. }] => spans.iter().map(|s| s.count).collect::<Vec<_>>(),
            other => panic!("not one tracer expectation: {other:?}"),
        };
        assert_eq!(counted(&both), [2]);
        assert_eq!(counted(&more), [3]);
        let none_of_a_kind =
            step("the tracer started 0 call spans and 1 client span named \"contract.v1.W/Get\"");
        assert_eq!(counted(&none_of_a_kind), [1]);
    }

    #[test]
    fn the_table_is_built_once() {
        let first = table();
        assert!(std::ptr::eq(first, table()));
    }
}

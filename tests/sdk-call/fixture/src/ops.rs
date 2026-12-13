// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The operations of `POST /op`: script the server, park its requests, and
//! observe what its requests carried. Every language sends the same JSON; no
//! language owns any of it.
//!
//! Setup ops: `widget`, `widget_delay`, `refuse_widget`, `parts`, `pages`, `pages_seq`, `page_delay`, `ticks`, `tick_delay`,
//! `refuse`, `refuse_unprocessed`, `unprocessed`, `refuse_stream_after_tick`, `expire_cursor`, `garble`, `revoke_session`, `answer_baggage`,
//! `redirect_to_second`.
//! Gates: `hold`, `await_held`, `release`, `settle`.
//! Observations: `mark`, `forget`, `seen`, `traceparents`, `count`, `page_size`, `budget`, `no_budget`,
//! `budget_shrinks`, `traceparent_valid`, `traceparent_in`, `credential`,
//! `second_count`, `credentials`, `anonymous`, `revision`, `aborted`, `cookie_in`, `csrf_in`, `no_caller`.
//!
//! Every blocking op is bounded at ten seconds in the fixture.

use std::time::Duration;

use api_bones::connect::{ErrorInfo, parse_rfc3339};
use connectrpc::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::redirect::Second;
use crate::scenario::{Dropped, Refusal, Scenario, Seen, Service, WidgetRefusal, cookie_of};

/// The gate a gate op names when it names none.
const DEFAULT_GATE: &str = "gate";

/// The emitter of the service refusals `refuse_widget` raises.
const WIDGET_EMITTER: &str = "api-bones-test-service";

/// One operation.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// The widgets server has the widget `id` named `name`.
    Widget {
        id: String,
        name: String,
        /// The kind of the widget; empty when the op names none.
        #[serde(default)]
        kind: String,
    },
    /// The widgets server takes `ms` to answer each `GetWidget`.
    WidgetDelay { ms: u64 },
    /// Every widget `GetWidget` answers carries the `baggage` header
    /// `baggage`.
    AnswerBaggage { baggage: String },
    /// Every call from now on is redirected, as a `307`, to a second server.
    RedirectToSecond,
    /// The second server saw `eq` connections; a request needs one.
    SecondCount { eq: usize },
    /// `GetWidget` of the widget `id` is refused with the service code `code`
    /// of the emitter `api-bones-test-service`: `WIDGET_LOCKED` names a
    /// `holder`, `WIDGET_EMBARGOED` an RFC 3339 instant `until`, and
    /// `WIDGET_RETIRED`, which no catalog carries, names none.
    RefuseWidget {
        id: String,
        code: String,
        #[serde(default)]
        holder: Option<String>,
        #[serde(default)]
        until: Option<String>,
    },
    /// The widget `widget` has these pages of parts.
    Parts {
        widget: String,
        pages: Vec<Vec<String>>,
    },
    /// The numbers server has these pages.
    Pages { pages: Vec<Vec<u32>> },
    /// The numbers server has `pages` pages of `size` consecutive numbers,
    /// counted from one.
    PagesSeq { pages: u32, size: u32 },
    /// The numbers server takes `ms` to answer each page.
    PageDelay { ms: u64 },
    /// The events server streams `count` ticks.
    Ticks { count: u32 },
    /// The events server waits `ms` before each tick.
    TickDelay { ms: u64 },
    /// The next `first` HTTP/2 connections have their first stream refused
    /// without being processed.
    RefuseUnprocessed { first: usize },
    /// Reads back how many streams were refused without being processed.
    Unprocessed,
    /// The first `first` requests, to `service` or to every service, are
    /// refused as `kind`; a `resource_exhausted` refusal names a retry after
    /// of `retry_after_s` seconds. The first `after` of those requests are
    /// admitted before the refusals start.
    Refuse {
        kind: Refusal,
        first: usize,
        #[serde(default)]
        after: usize,
        #[serde(default)]
        service: Option<Service>,
        #[serde(default)]
        retry_after_s: u64,
    },
    /// The events stream refuses as unauthenticated in place of its second
    /// tick.
    RefuseStreamAfterTick,
    /// The cursor of the `page`-th page, counted from one, of `service`
    /// (numbers or widgets) is refused as expired.
    ExpireCursor { service: Service, page: usize },
    /// The numbers server answers bytes no decoder reads.
    Garble,
    /// The session `session`, one `OpenSession` opened, is revoked: its
    /// requests are refused as unauthenticated.
    RevokeSession { session: String },

    /// Parks the `nth` request, counted from one over every request or over
    /// those of `method` (`Service/Method`), at the gate `gate`.
    Hold {
        nth: usize,
        #[serde(default)]
        method: Option<String>,
        #[serde(default)]
        gate: Option<String>,
    },
    /// Waits until a request is parked at the gate.
    AwaitHeld {
        #[serde(default)]
        gate: Option<String>,
    },
    /// Lets the parked request go on.
    Release {
        #[serde(default)]
        gate: Option<String>,
    },
    /// Waits until the server has been quiet for `quiet_ms`.
    Settle { quiet_ms: u64 },
    /// The caller dropped a parked request before the server answered it: the
    /// read of the page at `cursor`, or a request of `method`. Exactly one of
    /// the two is named.
    Aborted {
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        method: Option<String>,
    },

    /// Starts the window the `revision` observation reads.
    Mark,
    /// Returns every request the server saw, as `value`.
    Seen,
    /// Returns the `traceparent` of every request the server saw, in order,
    /// as `value`: an array of strings.
    Traceparents,
    /// Drops every request seen so far and starts a fresh revision window.
    Forget,
    /// The server saw `eq` requests, of `method` when named.
    Count {
        eq: usize,
        #[serde(default)]
        method: Option<String>,
    },
    /// Every request asked for the page size `eq`.
    PageSize { eq: u32 },
    /// The requests asked for the page sizes `eq`, one each and in order.
    PageSizes { eq: Vec<u32> },
    /// The scenario's other address accepted `eq` connections.
    AltConnections { eq: usize },
    /// Every request stated a call budget above `above_ms` and at most
    /// `at_most_ms`.
    Budget { above_ms: u64, at_most_ms: u64 },
    /// No request stated a call budget.
    NoBudget,
    /// The call budget shrank from each request to the next.
    BudgetShrinks,
    /// Every request carried the `baggage` header `eq`, byte for byte.
    Baggage { eq: String },
    /// No request carried a `baggage` header.
    NoBaggage,
    /// Every request carried a valid traceparent.
    TraceparentValid,
    /// Every request carried a traceparent in the trace `trace` under a span
    /// other than `not_span`.
    TraceparentIn { trace: String, not_span: String },
    /// Every request carried the credential of `subject` of `org`, of the tag
    /// `tag` when named. The grammar is `Bearer bones:<subject>:<org>[:<tag>]`.
    Credential {
        subject: String,
        org: String,
        #[serde(default)]
        tag: Option<String>,
    },
    /// The requests carried exactly these `authorization` values, in order.
    Credentials { eq: Vec<String> },
    /// No request carried a credential.
    Anonymous,
    /// Every first-page list request since the last `mark` offered the
    /// revision it holds (`carried`), or none did.
    Revision { carried: bool },
    /// The `nth` request, counted from one, carried the cookie `name`.
    CookieIn { nth: usize, name: String },
    /// The `nth` request, counted from one, carried the CSRF header `eq`; an
    /// empty `eq` says it carried none.
    CsrfIn { nth: usize, eq: String },
    /// No request carried a header that identifies the caller: a cookie, an
    /// authorization, a CSRF header or a relayed identity.
    NoCaller,
}

/// What an op that succeeded gives back.
pub type Outcome = Result<Option<Value>, String>;

/// The credential an `authorization` value of the fixture's grammar names:
/// the subject, the organization and the tag, if any.
#[must_use]
pub fn parse_credential(authorization: &str) -> Option<(&str, &str, Option<&str>)> {
    let mut parts = authorization.strip_prefix("Bearer bones:")?.split(':');
    let subject = parts.next().filter(|s| !s.is_empty())?;
    let org = parts.next().filter(|s| !s.is_empty())?;
    let tag = parts.next();
    parts.next().is_none().then_some((subject, org, tag))
}

/// The trace and span of a W3C `traceparent` of version 00, if it is one.
#[must_use]
pub fn parse_traceparent(traceparent: &str) -> Option<(&str, &str)> {
    let mut parts = traceparent.split('-');
    let (version, trace, span, flags) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let hex = |text: &str, len: usize| {
        text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    let nonzero = |text: &str| text.bytes().any(|b| b != b'0');
    (parts.next().is_none()
        && version == "00"
        && hex(trace, 32)
        && nonzero(trace)
        && hex(span, 16)
        && nonzero(span)
        && hex(flags, 2))
    .then_some((trace, span))
}

fn every(seen: &[Seen], what: &str, mut holds: impl FnMut(&Seen) -> Result<(), String>) -> Outcome {
    if seen.is_empty() {
        return Err(format!("the server saw no request to check for {what}"));
    }
    for (index, request) in seen.iter().enumerate() {
        holds(request).map_err(|why| format!("request {}: {why}", index + 1))?;
    }
    Ok(None)
}

/// The most numbers one `pages_seq` op scripts.
const SEQUENCE_LIMIT: u32 = 1_000_000;

fn sequential_pages(pages: u32, size: u32) -> Result<Vec<Vec<u32>>, String> {
    if pages
        .checked_mul(size)
        .is_none_or(|total| total > SEQUENCE_LIMIT)
    {
        return Err(format!(
            "{pages} pages of {size} numbers exceed {SEQUENCE_LIMIT} numbers"
        ));
    }
    Ok((0..pages)
        .map(|page| (page * size + 1..=(page + 1) * size).collect())
        .collect())
}

/// The refusal of `GetWidget` the script names: the platform code of the
/// service code, and the one argument its message takes.
fn widget_refusal(
    code: &str,
    holder: Option<String>,
    until: Option<String>,
) -> Result<WidgetRefusal, String> {
    let info = ErrorInfo {
        emitter: WIDGET_EMITTER.to_owned(),
        ..ErrorInfo::from_code(code)
    };
    let (connect, info) = match (code, holder, until) {
        ("WIDGET_LOCKED", Some(holder), None) => (
            ErrorCode::Aborted,
            info.with_arg("holder", holder).map_err(|e| e.to_string())?,
        ),
        ("WIDGET_EMBARGOED", None, Some(until)) => {
            let until = parse_rfc3339(&until, "until")
                .map_err(|e| e.message.unwrap_or_else(|| "invalid `until`".to_owned()))?;
            (
                ErrorCode::FailedPrecondition,
                info.with_arg("until", until).map_err(|e| e.to_string())?,
            )
        }
        ("WIDGET_RETIRED", None, None) => (ErrorCode::Aborted, info),
        _ => {
            return Err(format!(
                "`{code}` is refused with the holder of WIDGET_LOCKED, the instant of \
                 WIDGET_EMBARGOED or nothing for WIDGET_RETIRED"
            ));
        }
    };
    Ok(WidgetRefusal { connect, info })
}

fn gate(name: Option<String>) -> String {
    name.unwrap_or_else(|| DEFAULT_GATE.to_owned())
}

/// The abandoned request an `aborted` observation names.
fn dropped<'a>(cursor: Option<&'a str>, method: Option<&'a str>) -> Result<Dropped<'a>, String> {
    match (cursor, method) {
        (Some(cursor), None) => Ok(Dropped::Cursor(cursor)),
        (None, Some(method)) => Ok(Dropped::Method(method)),
        _ => Err("`aborted` names a `cursor` or a `method`, one of the two".to_owned()),
    }
}

impl Op {
    /// Runs the op against the scenario.
    ///
    /// # Errors
    /// The text of what the scenario refused: an op it cannot run or an observation that does not hold.
    pub async fn run(self, scenario: &Scenario) -> Outcome {
        match self {
            Self::RevokeSession { session } => scenario.revoke_session(&session).map(|()| None),
            Self::Hold {
                nth,
                method,
                gate: name,
            } => scenario.hold(&gate(name), nth, method).map(|()| None),
            Self::AwaitHeld { gate: name } => scenario.await_held(&gate(name)).await.map(|()| None),
            Self::Release { gate: name } => scenario.release(&gate(name)).map(|()| None),
            Self::Aborted { cursor, method } => {
                match dropped(cursor.as_deref(), method.as_deref()) {
                    Ok(wanted) => scenario.await_aborted(wanted).await.map(|()| None),
                    Err(why) => Err(why),
                }
            }
            Self::Settle { quiet_ms } => scenario
                .settle(Duration::from_millis(quiet_ms))
                .await
                .map(|()| None),
            other => other.script_op(scenario),
        }
    }

    /// Runs an op that scripts what the servers answer.
    fn script_op(self, scenario: &Scenario) -> Outcome {
        match self {
            Self::Widget { id, name, kind } => {
                script(scenario, |s| {
                    s.kinds.insert(id.clone(), kind);
                    s.widgets.insert(id, name);
                });
                Ok(None)
            }
            Self::WidgetDelay { ms } => {
                script(scenario, |s| s.widget_delay_ms = ms);
                Ok(None)
            }
            Self::AnswerBaggage { baggage } => {
                script(scenario, |s| s.answer_baggage = Some(baggage));
                Ok(None)
            }
            Self::RedirectToSecond => {
                let second = Second::bind().map_err(|e| e.to_string())?;
                script(scenario, |s| s.second = Some(second));
                Ok(None)
            }
            Self::RefuseWidget {
                id,
                code,
                holder,
                until,
            } => {
                let refusal = widget_refusal(&code, holder, until)?;
                script(scenario, |s| {
                    s.refused_widgets.insert(id, refusal);
                });
                Ok(None)
            }
            Self::Parts { widget, pages } => {
                script(scenario, |s| {
                    s.parts.insert(widget, pages);
                });
                Ok(None)
            }
            Self::Pages { pages } => {
                script(scenario, |s| s.pages = pages);
                Ok(None)
            }
            Self::PagesSeq { pages, size } => {
                let numbered = sequential_pages(pages, size)?;
                script(scenario, |s| s.pages = numbered);
                Ok(None)
            }
            Self::PageDelay { ms } => {
                script(scenario, |s| s.page_delay_ms = ms);
                Ok(None)
            }
            Self::Ticks { count } => {
                script(scenario, |s| s.ticks = count);
                Ok(None)
            }
            Self::TickDelay { ms } => {
                script(scenario, |s| s.tick_ms = ms);
                Ok(None)
            }
            Self::RefuseUnprocessed { first } => {
                scenario.owe_unprocessed(first);
                Ok(None)
            }
            Self::Unprocessed => Ok(Some(json!(scenario.with(|s| s.unprocessed)))),
            Self::Refuse {
                kind,
                first,
                after,
                service,
                retry_after_s,
            } => {
                scenario.owe(service, kind, first, after, retry_after_s);
                Ok(None)
            }
            Self::RefuseStreamAfterTick => {
                script(scenario, |s| s.refuse_after_tick = true);
                Ok(None)
            }
            Self::ExpireCursor { service, page } => {
                if page == 0 || !matches!(service, Service::Numbers | Service::Widgets) {
                    return Err("a cursor is expired on the numbers or widgets server, \
                                at a page counted from one"
                        .to_owned());
                }
                script(scenario, |s| s.expire = Some((service, page - 1)));
                Ok(None)
            }
            Self::Garble => {
                script(scenario, |s| s.garble = true);
                Ok(None)
            }
            other => other.record_op(scenario),
        }
    }

    /// Runs an op that reads or resets the record of requests, or checks it.
    fn record_op(self, scenario: &Scenario) -> Outcome {
        match self {
            Self::Mark => {
                script(scenario, |s| s.mark = s.seen.len());
                Ok(None)
            }
            Self::Seen => scenario.with(|s| {
                serde_json::to_value(&s.seen)
                    .map(Some)
                    .map_err(|e| e.to_string())
            }),
            Self::Traceparents => scenario.with(|s| {
                Ok(Some(Value::from(
                    s.seen
                        .iter()
                        .map(|r| r.traceparent.clone())
                        .collect::<Vec<_>>(),
                )))
            }),
            Self::Forget => {
                script(scenario, |s| {
                    s.seen.clear();
                    s.mark = 0;
                });
                Ok(None)
            }
            Self::SecondCount { eq } => scenario.with(|s| {
                let got = s
                    .second
                    .as_mut()
                    .ok_or_else(|| "no op started the second server".to_owned())?
                    .connections();
                if got == eq {
                    Ok(None)
                } else {
                    Err(format!("the second server saw {got} request(s), not {eq}"))
                }
            }),
            Self::AltConnections { eq } => {
                let got = scenario.with(|s| s.alt_connections);
                if got == eq {
                    Ok(None)
                } else {
                    Err(format!(
                        "the other address accepted {got} connection(s), not {eq}"
                    ))
                }
            }
            observation => scenario.with(|state| observation.observe(&state.seen, state.marked())),
        }
    }

    /// Checks the record of requests; `marked` is the window of the last mark.
    fn observe(self, seen: &[Seen], marked: &[Seen]) -> Outcome {
        match self {
            Self::Count { eq, method } => {
                let got = seen
                    .iter()
                    .filter(|s| method.as_deref().is_none_or(|m| s.method == m))
                    .count();
                if got == eq {
                    Ok(None)
                } else {
                    Err(format!("the server saw {got} request(s), not {eq}"))
                }
            }
            Self::PageSizes { eq } => {
                let got: Vec<u32> = seen.iter().map(|s| s.page_size).collect();
                if got == eq {
                    Ok(None)
                } else {
                    Err(format!("asked for the page sizes {got:?}, not {eq:?}"))
                }
            }
            Self::PageSize { eq } => every(seen, "a page size", |s| {
                if s.page_size == eq {
                    Ok(())
                } else {
                    Err(format!("asked for the page size {}, not {eq}", s.page_size))
                }
            }),
            Self::Budget {
                above_ms,
                at_most_ms,
            } => every(seen, "a call budget", |s| {
                if s.timeout_ms > above_ms && s.timeout_ms <= at_most_ms {
                    Ok(())
                } else {
                    Err(format!(
                        "connect-timeout-ms was {}, not above {above_ms} and at most {at_most_ms}",
                        s.timeout_ms
                    ))
                }
            }),
            Self::NoBudget => every(seen, "a call budget", |s| {
                if s.timeout_ms == 0 {
                    Ok(())
                } else {
                    Err(format!("connect-timeout-ms was {}", s.timeout_ms))
                }
            }),
            Self::BudgetShrinks => budget_shrinks(seen),
            Self::Baggage { eq } => every(seen, "baggage", |s| {
                if s.baggage.as_deref() == Some(eq.as_str()) {
                    Ok(())
                } else {
                    Err(format!("baggage was {:?}, not {eq:?}", s.baggage))
                }
            }),
            Self::NoBaggage => every(seen, "an absent baggage", |s| match &s.baggage {
                None => Ok(()),
                Some(carried) => Err(format!("baggage was {carried:?}")),
            }),
            Self::TraceparentValid => every(seen, "a traceparent", |s| {
                parse_traceparent(&s.traceparent)
                    .map(|_| ())
                    .ok_or_else(|| format!("not a traceparent: {:?}", s.traceparent))
            }),
            Self::TraceparentIn { trace, not_span } => every(seen, "a traceparent", |s| {
                match parse_traceparent(&s.traceparent) {
                    None => Err(format!("not a traceparent: {:?}", s.traceparent)),
                    Some((got, _)) if got != trace => {
                        Err(format!("the trace was {got}, not {trace}"))
                    }
                    Some((_, span)) if span == not_span => {
                        Err(format!("the span was {span}, the one it must differ from"))
                    }
                    Some(_) => Ok(()),
                }
            }),
            other => other.observe_caller(seen, marked),
        }
    }

    /// Checks what the requests carried: credentials, cookies and caller headers.
    fn observe_caller(self, seen: &[Seen], marked: &[Seen]) -> Outcome {
        match self {
            Self::Credential { subject, org, tag } => every(seen, "a credential", |s| {
                match parse_credential(&s.authorization) {
                    Some((got_subject, got_org, got_tag))
                        if got_subject == subject
                            && got_org == org
                            && tag.as_deref().is_none_or(|t| Some(t) == got_tag) =>
                    {
                        Ok(())
                    }
                    _ => Err(format!(
                        "the credential was {:?}, not {subject} of {org}",
                        s.authorization
                    )),
                }
            }),
            Self::Credentials { eq } => {
                let got: Vec<&str> = seen.iter().map(|s| s.authorization.as_str()).collect();
                if got == eq {
                    Ok(None)
                } else {
                    Err(format!("the credentials were {got:?}, not {eq:?}"))
                }
            }
            Self::Anonymous => every(seen, "a credential", |s| {
                if s.authorization.is_empty() {
                    Ok(())
                } else {
                    Err(format!("the request carried {:?}", s.authorization))
                }
            }),
            Self::Revision { carried } => revision(marked, carried),
            Self::CookieIn { nth, name } => {
                let request = nth_request(seen, nth)?;
                if cookie_of(&request.cookie, &name).is_some() {
                    Ok(None)
                } else {
                    Err(format!(
                        "request {nth} carried the cookies {:?}, not {name}",
                        request.cookie
                    ))
                }
            }
            Self::CsrfIn { nth, eq } => {
                let request = nth_request(seen, nth)?;
                if request.csrf == eq {
                    Ok(None)
                } else {
                    Err(format!(
                        "request {nth} carried the CSRF header {:?}, not {eq:?}",
                        request.csrf
                    ))
                }
            }
            Self::NoCaller => every(seen, "a caller header", |s| {
                let carried = [
                    ("Cookie", &s.cookie),
                    ("Authorization", &s.authorization),
                    ("CSRF", &s.csrf),
                    ("relayed identity", &s.relayed),
                ];
                match carried.iter().find(|(_, value)| !value.is_empty()) {
                    None => Ok(()),
                    Some((name, value)) => Err(format!("the request carried {name} {value:?}")),
                }
            }),
            // The ops of the other kinds never reach here.
            _ => Err("not an observation".to_owned()),
        }
    }
}

/// The `nth` request of the record, counted from one.
fn nth_request(seen: &[Seen], nth: usize) -> Result<&Seen, String> {
    nth.checked_sub(1)
        .and_then(|index| seen.get(index))
        .ok_or_else(|| format!("the server saw {} request(s), no request {nth}", seen.len()))
}

/// Every retry of a call must be sent with less budget than the one before.
fn budget_shrinks(seen: &[Seen]) -> Outcome {
    if seen.len() < 2 {
        return Err("the call was not retried".to_owned());
    }
    for (index, pair) in seen.windows(2).enumerate() {
        if pair[1].timeout_ms >= pair[0].timeout_ms {
            return Err(format!(
                "the budget did not shrink from {} to {} at request {}",
                pair[0].timeout_ms,
                pair[1].timeout_ms,
                index + 2
            ));
        }
    }
    Ok(None)
}

/// Whether every first-page list request of `marked` carried a revision, as
/// `carried` says.
fn revision(marked: &[Seen], carried: bool) -> Outcome {
    let firsts: Vec<&Seen> = marked.iter().filter(|s| s.first_page).collect();
    if firsts.is_empty() {
        return Err("no first-page list request since the mark".to_owned());
    }
    match firsts.iter().find(|s| s.revision_carried != carried) {
        None => Ok(None),
        Some(_) if carried => Err("a first-page list request carried no revision".to_owned()),
        Some(_) => Err("a first-page list request carried a revision".to_owned()),
    }
}

fn script(scenario: &Scenario, f: impl FnOnce(&mut crate::scenario::State)) {
    scenario.with(f);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aborted_observation_names_one_of_cursor_and_method() {
        assert!(matches!(
            dropped(Some("c1"), None),
            Ok(Dropped::Cursor("c1"))
        ));
        assert!(matches!(
            dropped(None, Some("S/M")),
            Ok(Dropped::Method("S/M"))
        ));
        for (cursor, method) in [(None, None), (Some("c1"), Some("S/M"))] {
            let why = dropped(cursor, method).unwrap_err();
            assert!(why.contains("one of the two"), "{why}");
        }
    }

    #[test]
    fn sequential_pages_are_consecutive_numbers_from_one() {
        assert_eq!(
            sequential_pages(3, 2),
            Ok(vec![vec![1, 2], vec![3, 4], vec![5, 6]])
        );
    }

    #[test]
    fn sequential_pages_stop_at_the_limit() {
        let pages = sequential_pages(1_000, SEQUENCE_LIMIT / 1_000).unwrap();
        assert_eq!(
            pages.last().and_then(|page| page.last()),
            Some(&SEQUENCE_LIMIT)
        );
        for (count, size) in [(1, SEQUENCE_LIMIT + 1), (u32::MAX, 2)] {
            let why = sequential_pages(count, size).unwrap_err();
            assert!(why.contains("exceed"), "{why}");
        }
    }

    #[test]
    fn a_widget_refusal_names_its_platform_code_and_argument() {
        let locked = widget_refusal("WIDGET_LOCKED", Some("ada".into()), None).unwrap();
        assert_eq!(locked.connect, ErrorCode::Aborted);
        assert_eq!(locked.info.code, "WIDGET_LOCKED");
        assert_eq!(locked.info.emitter, WIDGET_EMITTER);
        assert_eq!(locked.info.args.len(), 1);
        let embargoed = widget_refusal(
            "WIDGET_EMBARGOED",
            None,
            Some("2026-03-01T23:30:00Z".into()),
        )
        .unwrap();
        assert_eq!(embargoed.connect, ErrorCode::FailedPrecondition);
        assert!(embargoed.info.args.contains_key("until"));
        let retired = widget_refusal("WIDGET_RETIRED", None, None).unwrap();
        assert_eq!(retired.connect, ErrorCode::Aborted);
        assert!(retired.info.args.is_empty());
    }

    #[test]
    fn a_widget_refusal_without_its_argument_or_with_a_bad_one_is_refused() {
        assert!(widget_refusal("WIDGET_LOCKED", None, None).is_err());
        assert!(widget_refusal("WIDGET_EMBARGOED", Some("ada".into()), None).is_err());
        assert!(widget_refusal("WIDGET_RETIRED", Some("ada".into()), None).is_err());
        assert!(widget_refusal("WIDGET_UNKNOWN", None, None).is_err());
        let why = widget_refusal("WIDGET_EMBARGOED", None, Some("tomorrow".into())).unwrap_err();
        assert!(why.contains("until"), "{why}");
    }

    #[test]
    fn credential_grammar() {
        assert_eq!(
            parse_credential("Bearer bones:ada:acme"),
            Some(("ada", "acme", None))
        );
        assert_eq!(
            parse_credential("Bearer bones:ada:acme:r2"),
            Some(("ada", "acme", Some("r2")))
        );
        assert_eq!(parse_credential("Bearer caller"), None);
        assert_eq!(parse_credential("Bearer bones:ada"), None);
        assert_eq!(parse_credential("Bearer bones:ada:acme:r2:x"), None);
        assert_eq!(parse_credential(""), None);
    }

    #[test]
    fn traceparent_grammar() {
        let ok = format!("00-{}-{}-01", "a".repeat(32), "b".repeat(16));
        assert!(parse_traceparent(&ok).is_some());
        let zero = format!("00-{}-{}-01", "0".repeat(32), "b".repeat(16));
        assert!(parse_traceparent(&zero).is_none());
        assert!(parse_traceparent("00-abc-def-01").is_none());
        assert!(parse_traceparent("").is_none());
        let upper = format!("00-{}-{}-01", "A".repeat(32), "b".repeat(16));
        assert!(parse_traceparent(&upper).is_none());
    }

    fn request(cookie: &str, csrf: &str) -> Seen {
        Seen {
            method: "SessionService/WhoAmI".to_owned(),
            authorization: String::new(),
            traceparent: String::new(),
            baggage: None,
            client_sdk: None,
            timeout_ms: 0,
            page_size: 0,
            first_page: false,
            revision_carried: false,
            cookie: cookie.to_owned(),
            csrf: csrf.to_owned(),
            relayed: String::new(),
            origin: String::new(),
        }
    }

    fn observe(op: &str, seen: &[Seen]) -> Outcome {
        serde_json::from_str::<Op>(op)
            .expect(op)
            .observe(seen, seen)
    }

    #[test]
    fn a_request_is_named_by_its_place_in_the_record() {
        let seen = [request("", ""), request("bw_session=s1", "")];
        assert!(nth_request(&seen, 2).is_ok());
        for nth in [0, 3] {
            let why = nth_request(&seen, nth).unwrap_err();
            assert!(why.contains("saw 2 request(s)"), "{why}");
        }
    }

    #[test]
    fn a_cookie_is_carried_by_the_request_that_names_it() {
        let seen = [request("", ""), request("theme=dark; bw_session=s1", "")];
        let cookie = |nth, name| format!(r#"{{"op":"cookie_in","nth":{nth},"name":"{name}"}}"#);
        assert_eq!(observe(&cookie(2, "bw_session"), &seen), Ok(None));
        let why = observe(&cookie(1, "bw_session"), &seen).unwrap_err();
        assert!(why.contains("request 1 carried the cookies \"\""), "{why}");
        assert!(observe(&cookie(2, "other"), &seen).is_err());
        assert!(
            observe(&cookie(3, "bw_session"), &seen)
                .unwrap_err()
                .contains("no request 3")
        );
    }

    #[test]
    fn a_csrf_header_is_the_one_the_request_carried() {
        let seen = [request("", "csrf-s1"), request("", "")];
        let csrf = |nth, eq| format!(r#"{{"op":"csrf_in","nth":{nth},"eq":"{eq}"}}"#);
        assert_eq!(observe(&csrf(1, "csrf-s1"), &seen), Ok(None));
        assert_eq!(observe(&csrf(2, ""), &seen), Ok(None));
        let why = observe(&csrf(1, ""), &seen).unwrap_err();
        assert!(
            why.contains(r#"carried the CSRF header "csrf-s1", not """#),
            "{why}"
        );
        assert!(observe(&csrf(3, ""), &seen).is_err());
    }

    #[test]
    fn a_request_with_a_caller_header_is_not_anonymous_on_the_public_path() {
        let none = [request("", ""), request("", "")];
        assert_eq!(observe(r#"{"op":"no_caller"}"#, &none), Ok(None));
        assert!(observe(r#"{"op":"no_caller"}"#, &[]).is_err());

        let mut carried = [
            request("bw_session=s1", ""),
            request("", "csrf-s1"),
            request("", ""),
            request("", ""),
        ];
        carried[2].authorization = "Bearer caller".to_owned();
        carried[3].relayed = "relayed".to_owned();
        for (index, name) in ["Cookie", "CSRF", "Authorization", "relayed identity"]
            .into_iter()
            .enumerate()
        {
            let only = std::slice::from_ref(&carried[index]);
            let why = observe(r#"{"op":"no_caller"}"#, only).unwrap_err();
            assert!(
                why.contains(&format!("the request carried {name}")),
                "{why}"
            );
        }
    }

    #[tokio::test]
    async fn a_session_the_server_opened_is_revoked_and_one_it_did_not_is_refused() {
        let scenario = Scenario::new("ops".to_owned(), "00".to_owned());
        let revoke = |session: &str| {
            serde_json::from_value::<Op>(
                serde_json::json!({"op": "revoke_session", "session": session}),
            )
            .expect("a revoke op")
        };
        let why = revoke("s1").run(&scenario).await.unwrap_err();
        assert!(why.contains("opened no session"), "{why}");
        let session = scenario.open_session();
        assert!(!scenario.session_revoked(&session));
        assert_eq!(revoke(&session).run(&scenario).await, Ok(None));
        assert!(scenario.session_revoked(&session));
    }

    #[test]
    fn unknown_fields_are_refused() {
        let op: Result<Op, _> =
            serde_json::from_str(r#"{"op":"widget","id":"a","name":"b","extra":1}"#);
        assert!(op.is_err());
        let op: Result<Op, _> = serde_json::from_str(r#"{"op":"nope"}"#);
        assert!(op.is_err());
    }
}

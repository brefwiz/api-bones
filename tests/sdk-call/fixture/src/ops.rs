// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The operations of `POST /op`: script the server, park its requests, and
//! observe what its requests carried. Every language sends the same JSON; no
//! language owns any of it.
//!
//! Setup ops: `widget`, `parts`, `pages`, `pages_seq`, `page_delay`, `ticks`, `tick_delay`,
//! `refuse`, `refuse_stream_after_tick`, `expire_cursor`, `garble`.
//! Gates: `hold`, `await_held`, `release`, `settle`.
//! Observations: `mark`, `forget`, `seen`, `traceparents`, `count`, `page_size`, `budget`, `no_budget`,
//! `budget_shrinks`, `traceparent_valid`, `traceparent_in`, `credential`,
//! `credentials`, `anonymous`, `revision`, `aborted`.
//!
//! Every blocking op is bounded at ten seconds in the fixture.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::scenario::{Refusal, Scenario, Seen, Service};

/// The gate a gate op names when it names none.
const DEFAULT_GATE: &str = "gate";

/// One operation.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// The widgets server has the widget `id` named `name`.
    Widget { id: String, name: String },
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
    /// The first `first` requests, to `service` or to every service, are
    /// refused as `kind`; a `resource_exhausted` refusal names a retry after
    /// of `retry_after_s` seconds.
    Refuse {
        kind: Refusal,
        first: usize,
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
    /// The caller dropped the parked read of the page at `cursor` before the
    /// server answered it.
    Aborted { cursor: String },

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
    /// Every request stated a call budget above `above_ms` and at most
    /// `at_most_ms`.
    Budget { above_ms: u64, at_most_ms: u64 },
    /// No request stated a call budget.
    NoBudget,
    /// The call budget shrank from each request to the next.
    BudgetShrinks,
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

fn gate(name: Option<String>) -> String {
    name.unwrap_or_else(|| DEFAULT_GATE.to_owned())
}

impl Op {
    /// Runs the op against the scenario.
    ///
    /// # Errors
    /// The text of what the scenario refused: an op it cannot run or an observation that does not hold.
    pub async fn run(self, scenario: &Scenario) -> Outcome {
        match self {
            Self::Widget { id, name } => {
                script(scenario, |s| {
                    s.widgets.insert(id, name);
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
            Self::Refuse {
                kind,
                first,
                service,
                retry_after_s,
            } => {
                scenario.owe(service, kind, first, retry_after_s);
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

            Self::Hold {
                nth,
                method,
                gate: name,
            } => scenario.hold(&gate(name), nth, method).map(|()| None),
            Self::AwaitHeld { gate: name } => scenario.await_held(&gate(name)).await.map(|()| None),
            Self::Release { gate: name } => scenario.release(&gate(name)).map(|()| None),
            Self::Aborted { cursor } => scenario.await_aborted(&cursor).await.map(|()| None),
            Self::Settle { quiet_ms } => scenario
                .settle(Duration::from_millis(quiet_ms))
                .await
                .map(|()| None),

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
            // The ops of the other kinds never reach here.
            _ => Err("not an observation".to_owned()),
        }
    }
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

    #[test]
    fn unknown_fields_are_refused() {
        let op: Result<Op, _> =
            serde_json::from_str(r#"{"op":"widget","id":"a","name":"b","extra":1}"#);
        assert!(op.is_err());
        let op: Result<Op, _> = serde_json::from_str(r#"{"op":"nope"}"#);
        assert!(op.is_err());
    }
}

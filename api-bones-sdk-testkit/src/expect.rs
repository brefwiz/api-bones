// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The expectations every backend is judged by.
//!
//! One module, shared by the direct and the ffi backend: an expectation reads
//! the [`Outcome`]s the interpreter collected and nothing else. Expectations
//! that need the fixture, the host or a new walk (`expect.host`,
//! `expect.tracer`, `expect.cache`, `expect.surface`) are judged by the
//! interpreter, which owns those channels.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::outcome::{Outcome, PageOut, Refusal};
use crate::program::{Cached, ErrorExpect, Op, OpId, SpanIs};

/// What a list, a watch or a batch delivered so far, over every read of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Delivered {
    /// The pages, in order.
    pub pages: Vec<PageOut>,
    /// The items or ticks, in order.
    pub items: Vec<Value>,
    /// Whether it gave nothing more after it ended.
    pub over: bool,
    /// The refusal that ended it.
    pub refusal: Option<Refusal>,
}

/// What the expectations read.
#[derive(Debug, Default)]
pub struct State {
    /// The outcome of every op that has an id.
    pub outcomes: BTreeMap<OpId, Outcome>,
    /// What each list, watch and batch delivered, by the id it was opened with.
    pub delivered: BTreeMap<OpId, Delivered>,
}

impl State {
    fn outcome(&self, of: &str) -> Result<&Outcome, String> {
        self.outcomes
            .get(of)
            .ok_or_else(|| format!("no op gave the outcome `{of}`"))
    }

    fn delivered(&self, of: &str) -> Result<&Delivered, String> {
        self.delivered
            .get(of)
            .ok_or_else(|| format!("nothing was read from `{of}`"))
    }
}

fn same<T: PartialEq + std::fmt::Debug>(what: &str, got: &T, want: &T) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what}: expected {want:?}, got {got:?}"))
    }
}

/// Every key of `want` is in `got` with an equal value.
fn fields_hold(got: &Value, want: &Value) -> Result<(), String> {
    let (Some(got), Some(want)) = (got.as_object(), want.as_object()) else {
        return Err(format!("fields are not objects: {got} / {want}"));
    };
    for (key, expected) in want {
        match got.get(key) {
            Some(found) if found == expected => {}
            other => return Err(format!("field `{key}`: expected {expected}, got {other:?}")),
        }
    }
    Ok(())
}

fn value_fields<'a>(outcome: &'a Outcome, of: &str) -> Result<&'a Value, String> {
    match outcome {
        Outcome::Value { fields, .. } => Ok(fields),
        Outcome::Refused { refusal } => Err(format!("`{of}` was refused: {}", refusal.code)),
        other => Err(format!("`{of}` is not a value: {other:?}")),
    }
}

fn items_of(values: &Value) -> Vec<Value> {
    values.as_array().cloned().unwrap_or_default()
}

fn refusal_matches(refusal: &Refusal, want: &ErrorExpect) -> Result<(), String> {
    let text_of = |locale: &str| {
        refusal.formatted[locale]["text"]
            .as_str()
            .map(str::to_owned)
    };
    let checks: [(&str, Option<String>, String); 4] = [
        ("class", want.class.clone(), refusal.class.clone()),
        ("code", want.code.clone(), refusal.code.clone()),
        ("platform", want.platform.clone(), refusal.platform.clone()),
        (
            "kind",
            want.kind.clone(),
            refusal.page_kind.clone().unwrap_or_default(),
        ),
    ];
    for (what, wanted, got) in checks {
        if let Some(wanted) = wanted {
            same(what, &got, &wanted)?;
        }
    }
    if let Some(pages) = want.pages {
        same(
            "pages",
            &refusal.delivered_pages.unwrap_or_default(),
            &pages,
        )?;
    }
    if let Some(items) = want.items {
        same(
            "items",
            &refusal.delivered_items.unwrap_or_default(),
            &items,
        )?;
    }
    if let Some(wait) = want.wait_ms {
        same("wait_ms", &refusal.wait_ms, &Some(wait))?;
    }
    if let Some(retryable) = want.retryable {
        same("retryable", &refusal.retryable, &retryable)?;
    }
    if let Some(emitter) = &want.emitter {
        same("emitter", &refusal.emitter, emitter)?;
    }
    if let Some(connect) = &want.connect {
        same("connect", &refusal.connect, connect)?;
    }
    if let Some(says) = &want.says {
        if &refusal.message != says && text_of("en").as_ref() != Some(says) {
            return Err(format!(
                "the refusal says `{}`, not `{says}`",
                refusal.message
            ));
        }
    }
    if let Some(capability) = &want.capability {
        if !refusal.message.contains(capability.as_str()) {
            return Err(format!(
                "the refusal names no capability `{capability}`: `{}`",
                refusal.message
            ));
        }
    }
    if want.unauthenticated == Some(true) && refusal.platform != "UNAUTHORIZED" {
        return Err(format!(
            "`{}` is not the unauthenticated refusal",
            refusal.platform
        ));
    }
    Ok(())
}

fn batch_holds(got: &Outcome, want: &Value, in_order: bool) -> Result<(), String> {
    let Outcome::Values { of } = got else {
        return Err(format!("not a batch: {got:?}"));
    };
    let mut delivered: Vec<Value> = Vec::new();
    for chunk in of {
        delivered.push(value_fields(chunk, "a chunk")?.clone());
    }
    let mut wanted = items_of(want);
    if !in_order {
        delivered.sort_by_key(Value::to_string);
        wanted.sort_by_key(Value::to_string);
    }
    same("batch", &delivered.len(), &wanted.len())?;
    for (got, want) in delivered.iter().zip(&wanted) {
        fields_hold(got, want)?;
    }
    Ok(())
}

/// Every call of `all` holds `each`. With `answered`, exactly that many calls
/// were answered and the one after them, the last, was refused. With
/// `in_order`, the call at each position also holds the fields at that
/// position, and no call is left over.
fn calls_hold(
    all: &[Outcome],
    each: &Value,
    answered: Option<u32>,
    in_order: &[Value],
) -> Result<(), String> {
    let held = match answered {
        None => all,
        Some(count) => match all.split_last() {
            Some((last, before)) if last.refusal().is_some() => {
                same("calls before the refusal", &before.len(), &(count as usize))?;
                before
            }
            _ => return Err(format!("the last call was not refused: {all:?}")),
        },
    };
    held.iter()
        .try_for_each(|one| fields_hold(value_fields(one, "a call")?, each))?;
    if in_order.is_empty() {
        return Ok(());
    }
    same("calls answered in order", &held.len(), &in_order.len())?;
    held.iter()
        .zip(in_order)
        .enumerate()
        .try_for_each(|(at, (one, want))| {
            fields_hold(value_fields(one, "a call")?, want)
                .map_err(|red| format!("call {at} of the order: {red}"))
        })
}

/// Judges `op` when it is an expectation over outcomes alone; `None` when it
/// is not one (the interpreter judges the rest, or runs it).
#[must_use]
pub fn judge(op: &Op, state: &State) -> Option<Result<(), String>> {
    Some(match op {
        Op::ExpectValue { of, fields } => state
            .outcome(of)
            .and_then(|o| value_fields(o, of))
            .and_then(|got| fields_hold(got, fields)),
        Op::ExpectValues {
            of,
            each,
            answered,
            in_order,
        } => state.outcome(of).and_then(|o| match o {
            Outcome::Values { of: all } => calls_hold(all, each, *answered, in_order),
            other => Err(format!("not a list of calls: {other:?}")),
        }),
        Op::ExpectStatic { of, eq } => state.outcome(of).and_then(|o| match o {
            Outcome::Static { value } => same("static answer", value, eq),
            other => Err(format!("not a static answer: {other:?}")),
        }),
        Op::ExpectPages { of, eq } => state.delivered(of).and_then(|d| {
            let pages: Vec<Value> = d
                .pages
                .iter()
                .map(|p| Value::Array(p.items.clone()))
                .collect();
            same("pages", &Value::Array(pages), eq)
        }),
        Op::ExpectItems { of, eq } => state
            .delivered(of)
            .and_then(|d| same("items", &Value::Array(d.items.clone()), eq)),
        Op::ExpectPage {
            of,
            numbers,
            has_next,
        } => state.outcome(of).and_then(|o| {
            let Outcome::Page { page } = o else {
                return Err(format!("`{of}` is not a page: {o:?}"));
            };
            if let Some(numbers) = numbers {
                same("page", &Value::Array(page.items.clone()), numbers)?;
            }
            has_next.map_or(Ok(()), |want| same("has_next", &page.has_next, &want))
        }),
        Op::ExpectFromCache { of, is } => state.delivered(of).and_then(|d| {
            if d.pages.is_empty() {
                return Err("no page was delivered".to_owned());
            }
            let all = d.pages.iter().all(|p| p.from_cache);
            let none = d.pages.iter().all(|p| !p.from_cache);
            match is {
                Cached::All if all => Ok(()),
                Cached::None if none => Ok(()),
                _ => Err(format!(
                    "fromCache per page: {:?}",
                    d.pages.iter().map(|p| p.from_cache).collect::<Vec<_>>()
                )),
            }
        }),
        Op::ExpectOver { of } => state.delivered(of).and_then(|d| {
            if d.over {
                Ok(())
            } else {
                Err(format!("`{of}` gave more"))
            }
        }),
        Op::ExpectTicks { of, eq } => state
            .delivered(of)
            .and_then(|d| same("ticks", &Value::Array(d.items.clone()), eq)),
        Op::ExpectBatch { of, eq, in_order } => state
            .outcome(of)
            .and_then(|o| batch_holds(o, eq, *in_order)),
        Op::ExpectError { of, check } => state.outcome(of).and_then(|o| match o.refusal() {
            Some(refusal) => refusal_matches(refusal, check),
            None => Err(format!("`{of}` was not refused: {o:?}")),
        }),
        Op::ExpectNoError { of } => state.outcome(of).and_then(|o| match o.refusal() {
            None => Ok(()),
            Some(refusal) => Err(format!("`{of}` was refused: {}", refusal.code)),
        }),
        Op::ExpectSpan { of, is } => state.outcome(of).and_then(|o| {
            let Outcome::Span { traceparent } = o else {
                return Err(format!("`{of}` is not a span: {o:?}"));
            };
            match is {
                SpanIs::Present if traceparent.is_some() => Ok(()),
                SpanIs::Present => Err("the span is absent".to_owned()),
                SpanIs::Absent if traceparent.is_none() => Ok(()),
                SpanIs::Absent => Err("the span is present".to_owned()),
                SpanIs::SameAs { of: other } => match state.outcome(other)? {
                    Outcome::Span { traceparent: again } => same("span", traceparent, again),
                    o => Err(format!("`{other}` is not a span: {o:?}")),
                },
            }
        }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn page(items: &[u64], has_next: bool, from_cache: bool) -> PageOut {
        PageOut {
            items: items.iter().map(|n| json!(n)).collect(),
            has_next,
            from_cache,
            revision: true,
        }
    }

    fn state() -> State {
        let mut state = State::default();
        state.outcomes.insert(
            "o1".into(),
            Outcome::Value {
                message: "contract.v1.Widget".into(),
                fields: json!({"id": "w1", "name": "Anvil"}),
            },
        );
        state.outcomes.insert(
            "o2".into(),
            Outcome::Page {
                page: page(&[1, 2], true, false),
            },
        );
        state.delivered.insert(
            "l".into(),
            Delivered {
                pages: vec![page(&[1, 2], true, true), page(&[3], false, true)],
                items: vec![json!(1), json!(2), json!(3)],
                over: true,
                refusal: None,
            },
        );
        state
    }

    fn holds(op: &Op) -> Result<(), String> {
        judge(op, &state()).expect("an expectation over outcomes")
    }

    #[test]
    fn a_value_holds_by_subset_and_a_wrong_field_is_red() {
        assert!(
            holds(&Op::ExpectValue {
                of: "o1".into(),
                fields: json!({"name": "Anvil"})
            })
            .is_ok()
        );
        let red = holds(&Op::ExpectValue {
            of: "o1".into(),
            fields: json!({"name": "Bolt"}),
        });
        assert!(red.unwrap_err().contains("name"));
    }

    #[test]
    fn the_unauthenticated_refusal_is_known_by_its_platform_code() {
        let want = ErrorExpect {
            unauthenticated: Some(true),
            ..ErrorExpect::default()
        };
        let mut refusal = Refusal {
            class: "call".to_owned(),
            code: "BATCH_IDENTITY_CHANGED".to_owned(),
            platform: "UNAUTHORIZED".to_owned(),
            connect: "unauthenticated".to_owned(),
            emitter: String::new(),
            page_kind: None,
            delivered_pages: None,
            delivered_items: None,
            violations: Vec::new(),
            retryable: false,
            wait_ms: None,
            message: String::new(),
            formatted: json!({}),
        };
        assert_eq!(refusal_matches(&refusal, &want), Ok(()));
        refusal.platform = "SERVICE_UNAVAILABLE".to_owned();
        assert_eq!(
            refusal_matches(&refusal, &want),
            Err("`SERVICE_UNAVAILABLE` is not the unauthenticated refusal".to_owned())
        );
    }

    #[test]
    fn pages_items_and_cache_origin_are_judged_over_what_was_delivered() {
        assert!(
            holds(&Op::ExpectPages {
                of: "l".into(),
                eq: json!([[1, 2], [3]])
            })
            .is_ok()
        );
        assert!(
            holds(&Op::ExpectPages {
                of: "l".into(),
                eq: json!([[3, 4], [1]])
            })
            .is_err()
        );
        assert!(
            holds(&Op::ExpectItems {
                of: "l".into(),
                eq: json!([1, 2, 3])
            })
            .is_ok()
        );
        assert!(
            holds(&Op::ExpectFromCache {
                of: "l".into(),
                is: Cached::All
            })
            .is_ok()
        );
        assert!(
            holds(&Op::ExpectFromCache {
                of: "l".into(),
                is: Cached::None
            })
            .is_err()
        );
        assert!(holds(&Op::ExpectOver { of: "l".into() }).is_ok());
        assert!(
            holds(&Op::ExpectOver {
                of: "nowhere".into()
            })
            .is_err()
        );
    }

    #[test]
    fn a_page_is_judged_by_numbers_and_has_next() {
        assert!(
            holds(&Op::ExpectPage {
                of: "o2".into(),
                numbers: Some(json!([1, 2])),
                has_next: Some(true)
            })
            .is_ok()
        );
        assert!(
            holds(&Op::ExpectPage {
                of: "o2".into(),
                numbers: None,
                has_next: Some(false)
            })
            .is_err()
        );
    }

    #[test]
    fn a_value_is_not_a_refusal_and_a_refusal_is_not_a_value() {
        assert!(holds(&Op::ExpectNoError { of: "o1".into() }).is_ok());
        assert!(
            holds(&Op::ExpectError {
                of: "o1".into(),
                check: ErrorExpect::default()
            })
            .is_err()
        );
    }

    #[test]
    fn expectations_that_need_a_channel_are_left_to_the_interpreter() {
        assert!(
            judge(
                &Op::ExpectHost {
                    told: Some(0),
                    refreshed: None
                },
                &state()
            )
            .is_none()
        );
        assert!(judge(&Op::GateRelease, &state()).is_none());
    }
}

#[cfg(test)]
mod judgement_tests {
    use serde_json::json;

    use super::*;

    fn refusal(code: &str) -> Refusal {
        Refusal {
            class: "page".to_owned(),
            code: code.to_owned(),
            platform: "RATE_LIMITED".to_owned(),
            connect: "resource_exhausted".to_owned(),
            emitter: "api".to_owned(),
            page_kind: Some("cursor_expired".to_owned()),
            delivered_pages: Some(2),
            delivered_items: Some(5),
            violations: Vec::new(),
            retryable: true,
            wait_ms: Some(250),
            message: "slow down".to_owned(),
            formatted: json!({"en": {"text": "Please slow down", "hint": ""}}),
        }
    }

    fn value(fields: Value) -> Outcome {
        Outcome::Value {
            message: "contract.v1.Widget".to_owned(),
            fields,
        }
    }

    fn state_of(entries: Vec<(&str, Outcome)>) -> State {
        let mut state = State::default();
        for (id, outcome) in entries {
            state.outcomes.insert(id.to_owned(), outcome);
        }
        state
    }

    fn verdict(op: &Op, state: &State) -> Result<(), String> {
        judge(op, state).expect("an expectation over outcomes")
    }

    #[test]
    fn a_missing_outcome_or_delivery_names_what_is_missing() {
        let state = State::default();
        assert_eq!(
            verdict(
                &Op::ExpectStatic {
                    of: "x".into(),
                    eq: json!(1)
                },
                &state
            ),
            Err("no op gave the outcome `x`".to_owned())
        );
        assert_eq!(
            verdict(
                &Op::ExpectItems {
                    of: "l".into(),
                    eq: json!([])
                },
                &state
            ),
            Err("nothing was read from `l`".to_owned())
        );
        assert_eq!(
            verdict(
                &Op::ExpectTicks {
                    of: "w".into(),
                    eq: json!([])
                },
                &state
            ),
            Err("nothing was read from `w`".to_owned())
        );
    }

    #[test]
    fn a_value_is_judged_by_field_and_its_failures_say_why() {
        let state = state_of(vec![
            ("v", value(json!({"id": "w1"}))),
            (
                "r",
                Outcome::Refused {
                    refusal: refusal("NO"),
                },
            ),
            ("u", Outcome::Unit),
        ]);
        let expect = |of: &str, fields: Value| {
            verdict(
                &Op::ExpectValue {
                    of: of.into(),
                    fields,
                },
                &state,
            )
        };
        assert_eq!(expect("v", json!({"id": "w1"})), Ok(()));
        assert_eq!(
            expect("v", json!({"missing": 1})),
            Err("field `missing`: expected 1, got None".to_owned())
        );
        assert_eq!(
            expect("v", json!({"id": "w2"})),
            Err("field `id`: expected \"w2\", got Some(String(\"w1\"))".to_owned())
        );
        assert_eq!(
            expect("v", json!([1])),
            Err("fields are not objects: {\"id\":\"w1\"} / [1]".to_owned())
        );
        assert_eq!(
            expect("r", json!({})),
            Err("`r` was refused: NO".to_owned())
        );
        assert_eq!(
            expect("u", json!({})),
            Err("`u` is not a value: Unit".to_owned())
        );
    }

    #[test]
    fn concurrent_calls_each_hold_the_fields_asked() {
        let state = state_of(vec![
            (
                "all",
                Outcome::Values {
                    of: vec![value(json!({"n": 1, "k": "a"})), value(json!({"n": 1}))],
                },
            ),
            ("one", value(json!({"n": 1}))),
            (
                "bad",
                Outcome::Values {
                    of: vec![Outcome::Refused {
                        refusal: refusal("BUSY"),
                    }],
                },
            ),
        ]);
        let each = |of: &str, each: Value| {
            verdict(
                &Op::ExpectValues {
                    of: of.into(),
                    each,
                    answered: None,
                    in_order: Vec::new(),
                },
                &state,
            )
        };
        assert_eq!(each("all", json!({"n": 1})), Ok(()));
        assert_eq!(
            each("all", json!({"k": "a"})),
            Err("field `k`: expected \"a\", got None".to_owned())
        );
        assert_eq!(
            each("one", json!({})),
            Err(format!("not a list of calls: {:?}", state.outcomes["one"]))
        );
        assert_eq!(
            each("bad", json!({})),
            Err("`a call` was refused: BUSY".to_owned())
        );

        let answered = |of: &str, count: u32| {
            verdict(
                &Op::ExpectValues {
                    of: of.into(),
                    each: json!({}),
                    answered: Some(count),
                    in_order: Vec::new(),
                },
                &state,
            )
        };
        assert_eq!(answered("bad", 0), Ok(()));
        assert_eq!(
            answered("bad", 1),
            Err("calls before the refusal: expected 1, got 0".to_owned())
        );
        assert!(
            answered("all", 2).is_err_and(|red| red.starts_with("the last call was not refused: "))
        );
    }

    #[test]
    fn concurrent_calls_answer_each_in_its_own_position() {
        let state = state_of(vec![
            (
                "all",
                Outcome::Values {
                    of: vec![
                        value(json!({"id": "w1", "name": "A"})),
                        value(json!({"id": "w2", "name": "A"})),
                    ],
                },
            ),
            (
                "mixed",
                Outcome::Values {
                    of: vec![
                        value(json!({"id": "w1"})),
                        Outcome::Refused {
                            refusal: refusal("BUSY"),
                        },
                    ],
                },
            ),
        ]);
        let ordered = |of: &str, each: Value, in_order: Vec<Value>| {
            verdict(
                &Op::ExpectValues {
                    of: of.into(),
                    each,
                    answered: None,
                    in_order,
                },
                &state,
            )
        };
        let ids = |ids: &[&str]| ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>();
        assert_eq!(
            ordered("all", json!({"name": "A"}), ids(&["w1", "w2"])),
            Ok(())
        );
        assert_eq!(
            ordered("all", json!({}), ids(&["w2", "w1"])),
            Err(
                "call 0 of the order: field `id`: expected \"w2\", got Some(String(\"w1\"))"
                    .to_owned()
            )
        );
        assert_eq!(
            ordered("all", json!({}), ids(&["w1"])),
            Err("calls answered in order: expected 1, got 2".to_owned())
        );
        assert_eq!(
            ordered("all", json!({"name": "B"}), ids(&["w1", "w2"])),
            Err("field `name`: expected \"B\", got Some(String(\"A\"))".to_owned())
        );
        assert_eq!(
            ordered("mixed", json!({}), ids(&["w1", "w2"])),
            Err("`a call` was refused: BUSY".to_owned())
        );
    }

    #[test]
    fn a_static_answer_is_equal_or_red() {
        let state = state_of(vec![
            ("s", Outcome::Static { value: json!(42) }),
            ("u", Outcome::Unit),
        ]);
        let stat = |of: &str, eq: Value| verdict(&Op::ExpectStatic { of: of.into(), eq }, &state);
        assert_eq!(stat("s", json!(42)), Ok(()));
        assert_eq!(
            stat("s", json!(41)),
            Err("static answer: expected Number(41), got Number(42)".to_owned())
        );
        assert_eq!(
            stat("u", json!(1)),
            Err("not a static answer: Unit".to_owned())
        );
    }

    fn pages(numbers: Option<Value>, has_next: Option<bool>) -> Op {
        Op::ExpectPage {
            of: "p".into(),
            numbers,
            has_next,
        }
    }

    #[test]
    fn a_page_expectation_names_what_differs() {
        let page = PageOut {
            items: vec![json!(1)],
            has_next: false,
            from_cache: false,
            revision: true,
        };
        let state = state_of(vec![("p", Outcome::Page { page }), ("u", Outcome::Unit)]);
        assert_eq!(
            verdict(&pages(Some(json!([1])), Some(false)), &state),
            Ok(())
        );
        assert_eq!(verdict(&pages(None, None), &state), Ok(()));
        assert_eq!(
            verdict(&pages(Some(json!([2])), None), &state),
            Err("page: expected Array [Number(2)], got Array [Number(1)]".to_owned())
        );
        assert_eq!(
            verdict(&pages(None, Some(true)), &state),
            Err("has_next: expected true, got false".to_owned())
        );
        let unit = Op::ExpectPage {
            of: "u".into(),
            numbers: None,
            has_next: None,
        };
        assert_eq!(
            verdict(&unit, &state),
            Err("`u` is not a page: Unit".to_owned())
        );
    }

    fn delivered(pages: Vec<PageOut>, over: bool, ticks: Vec<Value>) -> Delivered {
        Delivered {
            pages,
            items: ticks,
            over,
            refusal: None,
        }
    }

    fn page_out(from_cache: bool) -> PageOut {
        PageOut {
            items: vec![],
            has_next: false,
            from_cache,
            revision: false,
        }
    }

    #[test]
    fn the_cache_origin_is_all_none_or_red_and_needs_a_page() {
        let mut state = State::default();
        state
            .delivered
            .insert("none".into(), delivered(vec![], false, vec![]));
        state.delivered.insert(
            "mixed".into(),
            delivered(vec![page_out(true), page_out(false)], false, vec![]),
        );
        state.delivered.insert(
            "cold".into(),
            delivered(vec![page_out(false)], false, vec![]),
        );
        let from =
            |of: &str, is: Cached| verdict(&Op::ExpectFromCache { of: of.into(), is }, &state);
        assert_eq!(
            from("none", Cached::All),
            Err("no page was delivered".to_owned())
        );
        assert_eq!(
            from("mixed", Cached::All),
            Err("fromCache per page: [true, false]".to_owned())
        );
        assert_eq!(
            from("mixed", Cached::None),
            Err("fromCache per page: [true, false]".to_owned())
        );
        assert_eq!(from("cold", Cached::None), Ok(()));
        assert_eq!(
            from("cold", Cached::All),
            Err("fromCache per page: [false]".to_owned())
        );
    }

    #[test]
    fn an_over_walk_is_over_and_one_that_gave_more_is_red() {
        let mut state = State::default();
        state
            .delivered
            .insert("more".into(), delivered(vec![], false, vec![json!(1)]));
        assert_eq!(
            verdict(&Op::ExpectOver { of: "more".into() }, &state),
            Err("`more` gave more".to_owned())
        );
        assert_eq!(
            verdict(
                &Op::ExpectTicks {
                    of: "more".into(),
                    eq: json!([1])
                },
                &state
            ),
            Ok(())
        );
        assert_eq!(
            verdict(
                &Op::ExpectTicks {
                    of: "more".into(),
                    eq: json!([2])
                },
                &state
            ),
            Err("ticks: expected Array [Number(2)], got Array [Number(1)]".to_owned())
        );
    }

    fn batch(of: &str, eq: Value, in_order: bool, state: &State) -> Result<(), String> {
        verdict(
            &Op::ExpectBatch {
                of: of.into(),
                eq,
                in_order,
            },
            state,
        )
    }

    #[test]
    fn a_batch_is_judged_in_order_or_as_a_set() {
        let state = state_of(vec![
            (
                "b",
                Outcome::Values {
                    of: vec![value(json!({"id": "2"})), value(json!({"id": "1"}))],
                },
            ),
            ("u", Outcome::Unit),
            (
                "r",
                Outcome::Values {
                    of: vec![Outcome::Refused {
                        refusal: refusal("GONE"),
                    }],
                },
            ),
        ]);
        let want = json!([{"id": "1"}, {"id": "2"}]);
        assert_eq!(batch("b", want.clone(), false, &state), Ok(()));
        assert_eq!(
            batch("b", want, true, &state),
            Err("field `id`: expected \"1\", got Some(String(\"2\"))".to_owned())
        );
        assert_eq!(
            batch("b", json!([{"id": "1"}]), false, &state),
            Err("batch: expected 1, got 2".to_owned())
        );
        assert_eq!(
            batch("u", json!([]), false, &state),
            Err("not a batch: Unit".to_owned())
        );
        assert_eq!(
            batch("r", json!([]), false, &state),
            Err("`a chunk` was refused: GONE".to_owned())
        );
        assert_eq!(
            batch("b", json!("not a list"), false, &state).unwrap_err(),
            "batch: expected 0, got 2"
        );
    }

    fn error(of: &str, check: ErrorExpect, state: &State) -> Result<(), String> {
        verdict(
            &Op::ExpectError {
                of: of.into(),
                check,
            },
            state,
        )
    }

    #[test]
    fn a_refusal_is_judged_on_every_field_it_is_asked_about() {
        let state = state_of(vec![
            (
                "r",
                Outcome::Refused {
                    refusal: refusal("CURSOR"),
                },
            ),
            ("u", Outcome::Unit),
        ]);
        let all = ErrorExpect {
            class: Some("page".into()),
            code: Some("CURSOR".into()),
            platform: Some("RATE_LIMITED".into()),
            kind: Some("cursor_expired".into()),
            pages: Some(2),
            items: Some(5),
            says: Some("slow down".into()),
            wait_ms: Some(250),
            unauthenticated: Some(false),
            emitter: Some("api".into()),
            connect: Some("resource_exhausted".into()),
            capability: Some("slow".into()),
            retryable: Some(true),
        };
        assert_eq!(error("r", all.clone(), &state), Ok(()));
        assert_eq!(error("r", ErrorExpect::default(), &state), Ok(()));
        assert_eq!(
            error("u", ErrorExpect::default(), &state),
            Err("`u` was not refused: Unit".to_owned())
        );

        let red = |change: fn(&mut ErrorExpect), text: &str| {
            let mut want = all.clone();
            change(&mut want);
            assert_eq!(error("r", want, &state), Err(text.to_owned()));
        };
        red(
            |w| w.retryable = Some(false),
            "retryable: expected false, got true",
        );
        red(
            |w| w.class = Some("call".into()),
            "class: expected \"call\", got \"page\"",
        );
        red(
            |w| w.code = Some("X".into()),
            "code: expected \"X\", got \"CURSOR\"",
        );
        red(
            |w| w.platform = Some("X".into()),
            "platform: expected \"X\", got \"RATE_LIMITED\"",
        );
        red(
            |w| w.kind = Some("X".into()),
            "kind: expected \"X\", got \"cursor_expired\"",
        );
        red(|w| w.pages = Some(9), "pages: expected 9, got 2");
        red(|w| w.items = Some(9), "items: expected 9, got 5");
        red(
            |w| w.wait_ms = Some(9),
            "wait_ms: expected Some(9), got Some(250)",
        );
        red(
            |w| w.says = Some("other".into()),
            "the refusal says `slow down`, not `other`",
        );
        red(
            |w| w.unauthenticated = Some(true),
            "`RATE_LIMITED` is not the unauthenticated refusal",
        );
        red(
            |w| w.emitter = Some("bones".into()),
            "emitter: expected \"bones\", got \"api\"",
        );
        red(
            |w| w.connect = Some("unavailable".into()),
            "connect: expected \"unavailable\", got \"resource_exhausted\"",
        );
        red(
            |w| w.capability = Some("storage".into()),
            "the refusal names no capability `storage`: `slow down`",
        );
    }

    #[test]
    fn a_refusal_names_the_capability_its_message_states() {
        let mut refused = refusal("HOST_CAPABILITY_UNAVAILABLE");
        refused.message = "the host supplies no storage".to_owned();
        let state = state_of(vec![("r", Outcome::Refused { refusal: refused })]);
        let names = |capability: &str| ErrorExpect {
            capability: Some(capability.into()),
            ..ErrorExpect::default()
        };
        assert_eq!(error("r", names("storage"), &state), Ok(()));
        assert_eq!(
            error("r", names("camera"), &state),
            Err(
                "the refusal names no capability `camera`: `the host supplies no storage`"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_refusal_may_say_its_text_in_english_instead_of_its_message() {
        let state = state_of(vec![(
            "r",
            Outcome::Refused {
                refusal: refusal("C"),
            },
        )]);
        let says = |text: &str| ErrorExpect {
            says: Some(text.into()),
            ..ErrorExpect::default()
        };
        assert_eq!(error("r", says("Please slow down"), &state), Ok(()));
        assert_eq!(error("r", says("slow down"), &state), Ok(()));
    }

    #[test]
    fn an_absent_page_kind_and_absent_counts_read_as_empty_and_zero() {
        let mut bare = refusal("C");
        bare.page_kind = None;
        bare.delivered_pages = None;
        bare.delivered_items = None;
        bare.wait_ms = None;
        let want = ErrorExpect {
            kind: Some(String::new()),
            pages: Some(0),
            items: Some(0),
            ..ErrorExpect::default()
        };
        assert_eq!(refusal_matches(&bare, &want), Ok(()));
        let delayed = ErrorExpect {
            wait_ms: Some(1),
            ..ErrorExpect::default()
        };
        assert_eq!(
            refusal_matches(&bare, &delayed),
            Err("wait_ms: expected Some(1), got None".to_owned())
        );
    }

    #[test]
    fn no_error_holds_for_anything_but_a_refusal() {
        let state = state_of(vec![
            (
                "r",
                Outcome::Refused {
                    refusal: refusal("NO"),
                },
            ),
            ("u", Outcome::Unit),
        ]);
        let no_error = |of: &str| verdict(&Op::ExpectNoError { of: of.into() }, &state);
        assert_eq!(no_error("u"), Ok(()));
        assert_eq!(no_error("r"), Err("`r` was refused: NO".to_owned()));
        assert_eq!(
            no_error("zz"),
            Err("no op gave the outcome `zz`".to_owned())
        );
    }

    fn span(traceparent: Option<&str>) -> Outcome {
        Outcome::Span {
            traceparent: traceparent.map(str::to_owned),
        }
    }

    #[test]
    fn a_span_is_present_absent_or_the_same_as_another() {
        let state = state_of(vec![
            ("a", span(Some("tp1"))),
            ("b", span(Some("tp1"))),
            ("c", span(Some("tp2"))),
            ("none", span(None)),
            ("u", Outcome::Unit),
        ]);
        let is = |of: &str, is: SpanIs| verdict(&Op::ExpectSpan { of: of.into(), is }, &state);
        let same_as = |other: &str| SpanIs::SameAs { of: other.into() };
        assert_eq!(is("a", SpanIs::Present), Ok(()));
        assert_eq!(
            is("none", SpanIs::Present),
            Err("the span is absent".to_owned())
        );
        assert_eq!(is("none", SpanIs::Absent), Ok(()));
        assert_eq!(
            is("a", SpanIs::Absent),
            Err("the span is present".to_owned())
        );
        assert_eq!(is("a", same_as("b")), Ok(()));
        assert_eq!(
            is("a", same_as("c")),
            Err("span: expected Some(\"tp2\"), got Some(\"tp1\")".to_owned())
        );
        assert_eq!(
            is("a", same_as("u")),
            Err("`u` is not a span: Unit".to_owned())
        );
        assert_eq!(
            is("a", same_as("zz")),
            Err("no op gave the outcome `zz`".to_owned())
        );
        assert_eq!(
            is("u", SpanIs::Present),
            Err("`u` is not a span: Unit".to_owned())
        );
    }
}

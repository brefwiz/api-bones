// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The rows of the host-capability surface and of the browser host.
//!
//! The host-capability rows run on every target: an export that needs a store
//! on a host that supplies none is refused in Rust before anything is sent.
//! The browser rows run on the TypeScript browser lane only: tabs of one
//! browser context, the origins that serve them, and what the page holds. No
//! row names a language, a key or a cookie value; the lane host reads the
//! origins' own records and the page.

use serde_json::json;

use super::fixture::{bare, op as fx};
use super::rows::{call, render};
use super::{Build, Captures, Row};
use crate::compile::{CompileError, Regs, TabSdk};
use crate::program::{
    BrowserBase, BrowserClaim, BrowserOrigin, Client, ErrorExpect, HostSessionMember, Kind, Op,
    OpId, TabAction,
};

/// The tab a new browser context opens.
const FIRST_TAB: &str = "A";

/// The prefix of every key the SDK stores in the browser.
const KEY_PREFIX: &str = "brefwiz.api-bones/v1/";

/// The cookie the fixture's session service sets, and the only one it knows.
const SESSION_COOKIE: &str = "bw_session";

/// The header that carries every cookie of a request.
const COOKIE_HEADER: &str = "Cookie";

/// The header an SDK names itself in.
const CLIENT_SDK_HEADER: &str = "x-client-sdk";

/// The tab the ops run in.
fn current(r: &Regs) -> Result<String, CompileError> {
    Regs::need(&r.tab, "a browser context")
}

/// Runs the ops that follow in the page of `tab`.
fn into_tab(r: &mut Regs, ops: &mut Vec<Op>, tab: &str) {
    ops.push(Op::BrowserIn {
        tab: tab.to_owned(),
    });
    r.tab = Some(tab.to_owned());
}

/// Opens an SDK in `tab`, without making it the tab's own.
fn open(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    tab: &str,
    base: BrowserBase,
    in_memory_store: bool,
) -> OpId {
    let id = r.fresh();
    ops.push(Op::BrowserOpen {
        id: id.clone(),
        tab: tab.to_owned(),
        base,
        in_memory_store,
    });
    id
}

/// Opens an SDK in `tab` and makes it the tab's own: the one "the SDK" names,
/// and the one a reload of the page opens again.
fn open_held(
    r: &mut Regs,
    ops: &mut Vec<Op>,
    tab: &str,
    base: BrowserBase,
    in_memory_store: bool,
) -> OpId {
    let id = open(r, ops, tab, base, in_memory_store);
    r.tab_sdks.insert(
        tab.to_owned(),
        TabSdk {
            id: id.clone(),
            base,
            in_memory_store,
        },
    );
    id
}

/// The SDK of `tab`: the one it holds, or else one opened at the page origin.
fn held(r: &mut Regs, ops: &mut Vec<Op>, tab: &str) -> OpId {
    if let Some(own) = r.tab_sdks.get(tab).map(|own| own.id.clone()) {
        return own;
    }
    open_held(r, ops, tab, BrowserBase::Page, false)
}

/// The SDK of the tab the ops run in.
fn here(r: &mut Regs, ops: &mut Vec<Op>) -> Result<OpId, CompileError> {
    let tab = current(r)?;
    Ok(held(r, ops, &tab))
}

/// Reloads the page of `tab`, which drops every SDK it held, and opens the
/// SDK the tab held again. `in_memory_store` overrides how it is opened.
fn reload(r: &mut Regs, ops: &mut Vec<Op>, tab: &str, in_memory_store: Option<bool>) {
    ops.push(Op::BrowserTab {
        tab: tab.to_owned(),
        action: TabAction::Reload,
    });
    into_tab(r, ops, tab);
    let own = r.tab_sdks.get(tab).cloned();
    if own.is_none() && in_memory_store.is_none() {
        return;
    }
    let base = own.as_ref().map_or(BrowserBase::Page, |own| own.base);
    let kept = own.as_ref().is_some_and(|own| own.in_memory_store);
    open_held(r, ops, tab, base, in_memory_store.unwrap_or(kept));
}

/// Places a call whose outcome is a value or a refusal, and makes it "the
/// call" that later steps judge.
fn placed(r: &mut Regs, ops: &mut Vec<Op>, op: Op) -> Result<OpId, CompileError> {
    let outcome = r.place(ops, op)?;
    r.value = Some(outcome.clone());
    Ok(outcome)
}

/// The answer of `of` is `eq`.
fn answer_is(of: OpId, eq: &str) -> Op {
    Op::ExpectStatic { of, eq: json!(eq) }
}

/// A row of the browser host.
fn row(pattern: &'static str, kind: Kind, build: Build) -> Row {
    Row {
        pattern,
        kind,
        build,
    }
}

/// An origin's count of served requests.
fn served(origin: BrowserOrigin, count: u32) -> Vec<Op> {
    vec![Op::BrowserExpect {
        claim: BrowserClaim::Served { origin, count },
    }]
}

/// A tab's own action.
fn tab_action(tab: String, action: TabAction) -> Vec<Op> {
    vec![Op::BrowserTab { tab, action }]
}

/// The step names `expected`, the only value the lane host knows how to judge.
fn only(what: &str, got: &str, expected: &str) -> Result<(), CompileError> {
    if got == expected {
        Ok(())
    } else {
        Err(CompileError::Build(format!(
            "`{got}` is not the {what} `{expected}` the lane judges"
        )))
    }
}

/// Opens the cookie session in the SDK of the tab the ops run in.
fn open_session(_: &Captures, r: &mut Regs) -> Result<Vec<Op>, CompileError> {
    let mut ops = Vec::new();
    let sdk = here(r, &mut ops)?;
    let id = r.fresh();
    let id = placed(r, &mut ops, Op::BrowserOpenSession { id, sdk })?;
    r.session = Some(id);
    Ok(ops)
}

/// The rows of the host-capability surface.
pub(super) fn host_capability_rows() -> Vec<Row> {
    vec![
        Row {
            pattern: "the caller is anonymous on a host with no store",
            kind: Kind::Host,
            build: |_, r| {
                r.caller = None;
                Ok(vec![Op::HostAnonymous, Op::HostBare])
            },
        },
        Row {
            pattern: "the caller remembers the widget {string} through the SDK",
            kind: Kind::Sdk,
            build: |c, r| {
                let mut ops = Vec::new();
                let sdk = if r.tab.is_some() {
                    here(r, &mut ops)?
                } else {
                    r.sdk(&mut ops)
                };
                let id = r.fresh();
                placed(
                    r,
                    &mut ops,
                    Op::HostRemember {
                        id,
                        sdk,
                        widget: c.s(0),
                    },
                )?;
                Ok(ops)
            },
        },
        Row {
            pattern: "the refusal names the capability {string}",
            kind: Kind::Sdk,
            build: |c, r| {
                Ok(vec![Op::ExpectError {
                    of: Regs::need(&r.last, "a call that can be refused")?,
                    check: ErrorExpect {
                        capability: Some(c.s(0)),
                        ..ErrorExpect::default()
                    },
                }])
            },
        },
        Row {
            pattern: "the refusal renders as {string} in {string} and as {string} in {string}",
            kind: Kind::Sdk,
            build: |c, r| {
                let mut ops = Vec::new();
                for (text, locale) in [(c.s(0), c.s(1)), (c.s(2), c.s(3))] {
                    let (id, render) = render(r, &locale, None)?;
                    ops.push(render);
                    ops.push(Op::ExpectValue {
                        of: id,
                        fields: json!({"text": text}),
                    });
                }
                Ok(ops)
            },
        },
    ]
}

/// Opens the backend-for-frontend SDK of the page origin in the tab the ops
/// run in, and makes it the tab's own.
fn open_bff(_: &Captures, r: &mut Regs) -> Result<Vec<Op>, CompileError> {
    let tab = current(r)?;
    let id = r.fresh();
    r.tab_sdks.insert(
        tab.clone(),
        TabSdk {
            id: id.clone(),
            base: BrowserBase::Page,
            in_memory_store: false,
        },
    );
    Ok(vec![Op::BrowserOpenBff { id, tab }])
}

/// Opens an SDK whose session names `member`, and makes the outcome "the call"
/// that later steps judge.
fn open_naming(r: &mut Regs, member: HostSessionMember) -> Result<Vec<Op>, CompileError> {
    let tab = current(r)?;
    let id = r.fresh();
    let mut ops = Vec::new();
    placed(r, &mut ops, Op::BrowserOpenNaming { id, tab, member })?;
    Ok(ops)
}

/// The rows of the sessions a browser's SDK is opened with.
fn browser_session_member_rows() -> Vec<Row> {
    vec![
        row(
            "the SDK is opened with a backend-for-frontend session",
            Kind::Sdk,
            open_bff,
        ),
        row(
            "the caller opens the SDK with a session naming a cookie jar",
            Kind::Sdk,
            |_, r| open_naming(r, HostSessionMember::CookieJar),
        ),
        row(
            "the caller opens the SDK with a session naming a client identity",
            Kind::Sdk,
            |_, r| open_naming(r, HostSessionMember::ClientIdentity),
        ),
        row(
            "the caller opens the SDK with a session naming a server trust",
            Kind::Sdk,
            |_, r| open_naming(r, HostSessionMember::ServerTrust),
        ),
    ]
}

/// The rows of the browser host.
pub(super) fn browser_rows() -> Vec<Row> {
    let mut rows = context_and_origin_rows();
    rows.extend(page_rows());
    rows.extend(store_rows());
    rows.extend(session_rows());
    rows.extend(browser_session_member_rows());
    rows.extend(tab_and_signal_rows());
    rows.extend(freeze_rows());
    rows
}

fn context_and_origin_rows() -> Vec<Row> {
    vec![
        row(
            "the caller is anonymous in a new browser context",
            Kind::Host,
            |_, r| {
                r.caller = None;
                r.tab = Some(FIRST_TAB.to_owned());
                r.tab_sdks.clear();
                Ok(vec![
                    Op::HostAnonymous,
                    Op::BrowserTab {
                        tab: FIRST_TAB.to_owned(),
                        action: TabAction::Open,
                    },
                    Op::BrowserIn {
                        tab: FIRST_TAB.to_owned(),
                    },
                ])
            },
        ),
        row(
            "the page origin has the widget {string} named {string} of kind {string}",
            Kind::Fixture,
            |c, _| {
                Ok(vec![fx(
                    "widget",
                    json!({"id": c.s(0), "name": c.s(1), "kind": c.s(2)}),
                )])
            },
        ),
        // The second origin starts every scenario with no widget: there is
        // nothing to script, so the step holds it to having served nothing.
        row("the second origin serves no widget", Kind::Host, |_, _| {
            Ok(served(BrowserOrigin::Second, 0))
        }),
        row(
            "the page origin served {int} request\\(s\\)",
            Kind::Host,
            |c, _| Ok(served(BrowserOrigin::Page, c.n(0)?)),
        ),
        row(
            "the second origin served {int} request\\(s\\)",
            Kind::Host,
            |c, _| Ok(served(BrowserOrigin::Second, c.n(0)?)),
        ),
    ]
}

fn page_rows() -> Vec<Row> {
    vec![
        row(
            "the caller opens the SDK with no base address and gets the widget {string}",
            Kind::Sdk,
            |c, r| {
                let mut ops = Vec::new();
                let tab = current(r)?;
                let sdk = open_held(r, &mut ops, &tab, BrowserBase::None, false);
                call(
                    r,
                    &mut ops,
                    sdk,
                    "get_widget",
                    Client::Widgets,
                    json!({"id": c.s(0)}),
                )?;
                Ok(ops)
            },
        ),
        row("the name of the widget is {string}", Kind::Sdk, |c, r| {
            Ok(vec![Op::ExpectValue {
                of: Regs::need(&r.value, "a response")?,
                fields: json!({"name": c.s(0)}),
            }])
        }),
    ]
}

fn store_rows() -> Vec<Row> {
    vec![
        row("the page reloads", Kind::Sdk, |_, r| {
            let mut ops = Vec::new();
            let tab = current(r)?;
            reload(r, &mut ops, &tab, None);
            Ok(ops)
        }),
        row(
            "the page reloads and the SDK is opened with an in-memory durable store",
            Kind::Sdk,
            |_, r| {
                let mut ops = Vec::new();
                let tab = current(r)?;
                reload(r, &mut ops, &tab, Some(true));
                Ok(ops)
            },
        ),
        row(
            "the SDK is opened with an in-memory durable store",
            Kind::Sdk,
            |_, r| {
                let mut ops = Vec::new();
                let tab = current(r)?;
                open_held(r, &mut ops, &tab, BrowserBase::Page, true);
                Ok(ops)
            },
        ),
        row(
            "the remembered name of the widget {string} is {string}",
            Kind::Sdk,
            |c, r| {
                let mut ops = Vec::new();
                let sdk = here(r, &mut ops)?;
                recalled(r, &mut ops, sdk, &c.s(0), &c.s(1));
                Ok(ops)
            },
        ),
        row(
            "the caller remembers the widget {string} through an SDK for the page origin",
            Kind::Sdk,
            |c, r| {
                let mut ops = Vec::new();
                let tab = current(r)?;
                let sdk = open_held(r, &mut ops, &tab, BrowserBase::Page, false);
                let id = r.fresh();
                placed(
                    r,
                    &mut ops,
                    Op::HostRemember {
                        id,
                        sdk,
                        widget: c.s(0),
                    },
                )?;
                Ok(ops)
            },
        ),
        row(
            "the remembered name of the widget {string} through an SDK for the second origin on the same page is {string}",
            Kind::Sdk,
            |c, r| {
                let mut ops = Vec::new();
                let tab = current(r)?;
                let sdk = open(r, &mut ops, &tab, BrowserBase::Second, false);
                recalled(r, &mut ops, sdk, &c.s(0), &c.s(1));
                Ok(ops)
            },
        ),
        row(
            "the browser's localStorage holds no {string} key",
            Kind::Host,
            |c, _| {
                only("key prefix", &c.s(0), KEY_PREFIX)?;
                Ok(vec![Op::BrowserExpect {
                    claim: BrowserClaim::NoStoredKey,
                }])
            },
        ),
    ]
}

/// Recalls the name remembered for `widget` through `sdk` and judges it.
fn recalled(r: &mut Regs, ops: &mut Vec<Op>, sdk: OpId, widget: &str, name: &str) {
    let id = r.fresh();
    ops.push(Op::BrowserRecall {
        id: id.clone(),
        sdk,
        widget: widget.to_owned(),
    });
    ops.push(answer_is(id, name));
}

fn session_rows() -> Vec<Row> {
    vec![
        row("the caller has opened a session", Kind::Sdk, open_session),
        row("the caller asks who they are", Kind::Sdk, |_, r| {
            let mut ops = Vec::new();
            let tab = current(r)?;
            asks(r, &mut ops, &tab)?;
            Ok(ops)
        }),
        row(
            "the caller asks who they are through an SDK opened at the public path of the page origin",
            Kind::Sdk,
            |_, r| {
                let mut ops = Vec::new();
                let tab = current(r)?;
                let sdk = open(r, &mut ops, &tab, BrowserBase::Public, false);
                let id = r.fresh();
                placed(r, &mut ops, Op::BrowserWhoAmI { id, sdk })?;
                Ok(ops)
            },
        ),
        row("the answer is {string}", Kind::Sdk, |c, r| {
            Ok(vec![answer_is(Regs::need(&r.value, "an answer")?, &c.s(0))])
        }),
        row(
            "the answer is the session that was opened",
            Kind::Host,
            |_, r| {
                Ok(vec![Op::BrowserExpect {
                    claim: BrowserClaim::SameSession {
                        of: Regs::need(&r.value, "an answer")?,
                        opened: Regs::need(&r.session, "an opened session")?,
                    },
                }])
            },
        ),
        row(
            "the second request carried the {string} cookie",
            Kind::Host,
            |c, _| {
                only("cookie", &c.s(0), SESSION_COOKIE)?;
                Ok(vec![Op::BrowserExpect {
                    claim: BrowserClaim::LatestHeader {
                        name: COOKIE_HEADER.to_owned(),
                        present: true,
                    },
                }])
            },
        ),
        row(
            "the second request carried no {string} header",
            Kind::Host,
            |c, _| {
                Ok(vec![Op::BrowserExpect {
                    claim: BrowserClaim::LatestHeader {
                        name: c.s(0),
                        present: false,
                    },
                }])
            },
        ),
        row(
            "the second request named an SDK running in the {string} runtime",
            Kind::Host,
            |c, _| {
                Ok(vec![Op::BrowserExpect {
                    claim: BrowserClaim::LatestHeaderEnds {
                        name: CLIENT_SDK_HEADER.to_owned(),
                        suffix: format!(";runtime={}", c.s(0)),
                    },
                }])
            },
        ),
        row(
            "the server saw no {string} header and no caller header",
            Kind::Host,
            |c, _| {
                only("header", &c.s(0), COOKIE_HEADER)?;
                Ok(vec![Op::BrowserExpect {
                    claim: BrowserClaim::LatestAnonymous,
                }])
            },
        ),
    ]
}

/// The tab `tab` asks who it is, through its own SDK.
fn asks(r: &mut Regs, ops: &mut Vec<Op>, tab: &str) -> Result<(), CompileError> {
    let sdk = held(r, ops, tab);
    let id = r.fresh();
    placed(r, ops, Op::BrowserWhoAmI { id, sdk })?;
    Ok(())
}

fn tab_and_signal_rows() -> Vec<Row> {
    vec![
        row("tab {word} is opened afterwards", Kind::Host, |c, _| {
            Ok(tab_action(c.s(0), TabAction::Open))
        }),
        row(
            "tab {word} remembers the draft {string}",
            Kind::Sdk,
            |c, r| {
                let mut ops = Vec::new();
                let tab = c.s(0);
                into_tab(r, &mut ops, &tab);
                let sdk = held(r, &mut ops, &tab);
                ops.push(Op::BrowserRememberDraft { sdk, text: c.s(1) });
                Ok(ops)
            },
        ),
        row("the draft of tab {word} is {string}", Kind::Sdk, |c, r| {
            let mut ops = Vec::new();
            let tab = c.s(0);
            into_tab(r, &mut ops, &tab);
            let sdk = held(r, &mut ops, &tab);
            let id = r.fresh();
            ops.push(Op::BrowserDraft {
                id: id.clone(),
                sdk,
            });
            ops.push(answer_is(id, &c.s(1)));
            Ok(ops)
        }),
        row("tab {word} reloads", Kind::Sdk, |c, r| {
            let mut ops = Vec::new();
            reload(r, &mut ops, &c.s(0), None);
            Ok(ops)
        }),
        row(
            "tabs A and B each hold an SDK on the same cookie session",
            Kind::Sdk,
            |_, r| {
                let mut ops = tab_action("B".to_owned(), TabAction::Open);
                into_tab(r, &mut ops, "A");
                let sdk = held(r, &mut ops, "A");
                let id = r.fresh();
                let id = placed(r, &mut ops, Op::BrowserOpenSession { id, sdk })?;
                r.session = Some(id);
                into_tab(r, &mut ops, "B");
                held(r, &mut ops, "B");
                Ok(ops)
            },
        ),
        row("the server revoked that session", Kind::Fixture, |_, _| {
            Ok(vec![bare("revoke_session")])
        }),
        row("tab {word} asks who it is", Kind::Sdk, |c, r| {
            let mut ops = Vec::new();
            let tab = c.s(0);
            into_tab(r, &mut ops, &tab);
            asks(r, &mut ops, &tab)?;
            Ok(ops)
        }),
        row(
            "the unauthenticated notice of tab {word} was called {int} time\\(s\\)",
            Kind::Host,
            |c, _| {
                Ok(vec![Op::BrowserExpect {
                    claim: BrowserClaim::Notices {
                        tab: c.s(0),
                        times: c.n(1)?,
                    },
                }])
            },
        ),
        row(
            "the next question of tab {word} sends no CSRF token of the old session",
            Kind::Sdk,
            |c, r| {
                let mut ops = Vec::new();
                let tab = c.s(0);
                into_tab(r, &mut ops, &tab);
                asks(r, &mut ops, &tab)?;
                ops.push(Op::BrowserExpect {
                    claim: BrowserClaim::NoOldCsrf { tab },
                });
                Ok(ops)
            },
        ),
    ]
}

fn freeze_rows() -> Vec<Row> {
    vec![
        row("tab {word} is frozen", Kind::Host, |c, _| {
            Ok(tab_action(c.s(0), TabAction::Freeze))
        }),
        row(
            "tab {word} asks who it is and tab {word} is then set active and made visible",
            Kind::Sdk,
            |c, r| {
                let mut ops = Vec::new();
                let tab = c.s(0);
                into_tab(r, &mut ops, &tab);
                asks(r, &mut ops, &tab)?;
                ops.extend(tab_action(c.s(1), TabAction::Activate));
                Ok(ops)
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::Base;
    use crate::table::Pattern;

    /// Every row of the module, in order.
    fn all() -> Vec<Row> {
        let mut rows = host_capability_rows();
        rows.extend(browser_rows());
        rows
    }

    fn lowering(regs: &mut Regs, text: &str) -> Result<Vec<Op>, CompileError> {
        let found: Vec<(Row, Captures)> = all()
            .into_iter()
            .filter_map(|row| {
                Pattern::new(row.pattern)
                    .expect("a cucumber expression")
                    .captures(text)
                    .map(|captures| (row, captures))
            })
            .collect();
        assert_eq!(found.len(), 1, "`{text}` matches exactly one row");
        let (row, captures) = &found[0];
        (row.build)(captures, regs)
    }

    fn lower(regs: &mut Regs, text: &str) -> Vec<Op> {
        lowering(regs, text).expect("the step lowers")
    }

    /// A scenario's registers after the browser context step.
    fn in_browser() -> Regs {
        let mut regs = Regs::default();
        lower(
            &mut regs,
            "the caller is anonymous in a new browser context",
        );
        regs
    }

    fn tab_in(tab: &str) -> Op {
        Op::BrowserIn { tab: tab.into() }
    }

    fn open_of(id: &str, tab: &str, base: BrowserBase, in_memory_store: bool) -> Op {
        Op::BrowserOpen {
            id: id.into(),
            tab: tab.into(),
            base,
            in_memory_store,
        }
    }

    fn claim(claim: BrowserClaim) -> Vec<Op> {
        vec![Op::BrowserExpect { claim }]
    }

    #[test]
    fn a_host_with_no_store_is_anonymous_and_bare() {
        let mut regs = Regs {
            caller: Some(crate::program::Identity {
                subject: "ada".into(),
                org: "acme".into(),
            }),
            ..Regs::default()
        };
        let ops = lower(&mut regs, "the caller is anonymous on a host with no store");
        assert_eq!(ops, vec![Op::HostAnonymous, Op::HostBare]);
        assert_eq!(regs.caller, None);
    }

    #[test]
    fn remembering_a_widget_outside_the_browser_opens_the_server_sdk_and_is_the_call() {
        let mut regs = Regs::default();
        let ops = lower(
            &mut regs,
            "the caller remembers the widget \"w1\" through the SDK",
        );
        assert_eq!(
            ops,
            vec![
                Op::Open {
                    id: "o1".into(),
                    base: Base::Server,
                    default_page_size: None,
                },
                Op::HostRemember {
                    id: "o2".into(),
                    sdk: "o1".into(),
                    widget: "w1".into(),
                },
            ]
        );
        assert_eq!(regs.value.as_deref(), Some("o2"));
        assert_eq!(regs.last.as_deref(), Some("o2"));
        assert_eq!(regs.sdk.as_deref(), Some("o1"));
    }

    #[test]
    fn remembering_a_widget_in_the_browser_goes_through_the_sdk_of_the_tab() {
        let mut regs = in_browser();
        let ops = lower(
            &mut regs,
            "the caller remembers the widget \"w1\" through the SDK",
        );
        assert_eq!(
            ops,
            vec![
                open_of("o1", "A", BrowserBase::Page, false),
                Op::HostRemember {
                    id: "o2".into(),
                    sdk: "o1".into(),
                    widget: "w1".into(),
                },
            ]
        );
        let again = lower(
            &mut regs,
            "the caller remembers the widget \"w2\" through the SDK",
        );
        assert!(matches!(
            again.as_slice(),
            [Op::HostRemember { sdk, widget, .. }] if sdk == "o1" && widget == "w2"
        ));
    }

    #[test]
    fn the_refusal_names_the_capability_of_the_call_that_was_refused() {
        let mut regs = Regs {
            last: Some("o2".into()),
            ..Regs::default()
        };
        let ops = lower(&mut regs, "the refusal names the capability \"storage\"");
        let [Op::ExpectError { of, check }] = ops.as_slice() else {
            panic!("one expect.error op, got {ops:?}");
        };
        assert_eq!(of, "o2");
        assert_eq!(check.capability.as_deref(), Some("storage"));
        assert_eq!(check.code, None);
        let error = lowering(
            &mut Regs::default(),
            "the refusal names the capability \"storage\"",
        )
        .expect_err("no call before");
        assert!(error.to_string().contains("no earlier step"));
    }

    #[test]
    fn the_refusal_renders_in_each_locale_it_names() {
        let mut regs = Regs {
            value: Some("o2".into()),
            ..Regs::default()
        };
        let ops = lower(
            &mut regs,
            "the refusal renders as \"Out of date\" in \"en\" and as \"Données obsolètes\" in \"fr\"",
        );
        let [
            Op::CatalogRender {
                id: en,
                of: first,
                locale: en_locale,
                time_zone: None,
            },
            Op::ExpectValue {
                of: en_of,
                fields: en_fields,
            },
            Op::CatalogRender {
                id: fr,
                of: second,
                locale: fr_locale,
                time_zone: None,
            },
            Op::ExpectValue {
                of: fr_of,
                fields: fr_fields,
            },
        ] = ops.as_slice()
        else {
            panic!("two renderings, each judged, got {ops:?}");
        };
        assert_eq!((first.as_str(), second.as_str()), ("o2", "o2"));
        assert_eq!((en_locale.as_str(), fr_locale.as_str()), ("en", "fr"));
        assert_ne!(en, fr);
        assert_eq!((en_of, fr_of), (en, fr));
        assert_eq!(en_fields, &json!({"text": "Out of date"}));
        assert_eq!(fr_fields, &json!({"text": "Données obsolètes"}));
        let error = lowering(
            &mut Regs::default(),
            "the refusal renders as \"a\" in \"en\" and as \"b\" in \"fr\"",
        )
        .expect_err("no call before");
        assert!(error.to_string().contains("no earlier step"));
    }

    #[test]
    fn a_new_browser_context_opens_the_first_tab_and_forgets_the_last_one() {
        let mut regs = Regs::default();
        regs.tab_sdks.insert(
            "A".into(),
            TabSdk {
                id: "old".into(),
                base: BrowserBase::Page,
                in_memory_store: false,
            },
        );
        let ops = lower(
            &mut regs,
            "the caller is anonymous in a new browser context",
        );
        assert_eq!(
            ops,
            vec![
                Op::HostAnonymous,
                Op::BrowserTab {
                    tab: "A".into(),
                    action: TabAction::Open,
                },
                tab_in("A"),
            ]
        );
        assert_eq!(regs.tab.as_deref(), Some("A"));
        assert!(regs.tab_sdks.is_empty(), "no tab SDK left");
    }

    #[test]
    fn a_step_outside_a_browser_context_is_refused() {
        for text in [
            "the page reloads",
            "the caller asks who they are",
            "the caller has opened a session",
            "the SDK is opened with an in-memory durable store",
            "the remembered name of the widget \"w1\" is \"x\"",
        ] {
            let error = lowering(&mut Regs::default(), text).expect_err(text);
            assert!(error.to_string().contains("no earlier step"), "{text}");
        }
    }

    #[test]
    fn the_origins_are_scripted_and_counted() {
        let mut regs = in_browser();
        let ops = lower(
            &mut regs,
            "the page origin has the widget \"w1\" named \"Anvil\" of kind \"tool\"",
        );
        let [Op::Fixture { json }] = ops.as_slice() else {
            panic!("one fixture op");
        };
        assert_eq!(
            json,
            &json!({"op": "widget", "id": "w1", "name": "Anvil", "kind": "tool"})
        );
        assert_eq!(
            lower(&mut regs, "the second origin serves no widget"),
            claim(BrowserClaim::Served {
                origin: BrowserOrigin::Second,
                count: 0
            })
        );
        assert_eq!(
            lower(&mut regs, "the page origin served 1 request(s)"),
            claim(BrowserClaim::Served {
                origin: BrowserOrigin::Page,
                count: 1
            })
        );
        assert_eq!(
            lower(&mut regs, "the second origin served 0 request(s)"),
            claim(BrowserClaim::Served {
                origin: BrowserOrigin::Second,
                count: 0
            })
        );
    }

    #[test]
    fn an_sdk_opened_with_no_base_address_gets_the_widget_and_is_the_tabs_own() {
        let mut regs = in_browser();
        let ops = lower(
            &mut regs,
            "the caller opens the SDK with no base address and gets the widget \"w1\"",
        );
        let [
            open,
            Op::Call {
                sdk, method, args, ..
            },
        ] = ops.as_slice()
        else {
            panic!("an open and a call, got {ops:?}");
        };
        assert_eq!(open, &open_of("o1", "A", BrowserBase::None, false));
        assert_eq!(sdk, "o1");
        assert_eq!(method, "get_widget");
        assert_eq!(args, &json!({"id": "w1"}));
        assert_eq!(regs.tab_sdks["A"].base, BrowserBase::None);
        assert_eq!(regs.value.as_deref(), Some("o2"));
        let named = lower(&mut regs, "the name of the widget is \"Anvil\"");
        assert!(matches!(
            named.as_slice(),
            [Op::ExpectValue { of, fields }] if of == "o2" && fields == &json!({"name": "Anvil"})
        ));
    }

    #[test]
    fn a_reload_drops_the_page_and_opens_the_sdk_the_tab_held_again() {
        let mut regs = in_browser();
        lower(
            &mut regs,
            "the SDK is opened with an in-memory durable store",
        );
        let ops = lower(&mut regs, "the page reloads");
        assert_eq!(
            ops,
            vec![
                Op::BrowserTab {
                    tab: "A".into(),
                    action: TabAction::Reload,
                },
                tab_in("A"),
                open_of("o2", "A", BrowserBase::Page, true),
            ]
        );
        assert_eq!(regs.tab_sdks["A"].id, "o2");
    }

    #[test]
    fn a_reload_of_a_tab_with_no_sdk_opens_none() {
        let mut regs = in_browser();
        let ops = lower(&mut regs, "the page reloads");
        assert_eq!(
            ops,
            vec![
                Op::BrowserTab {
                    tab: "A".into(),
                    action: TabAction::Reload,
                },
                tab_in("A"),
            ]
        );
    }

    #[test]
    fn a_reload_may_open_the_sdk_with_an_in_memory_store() {
        let mut regs = in_browser();
        let ops = lower(
            &mut regs,
            "the page reloads and the SDK is opened with an in-memory durable store",
        );
        assert_eq!(
            ops.last(),
            Some(&open_of("o1", "A", BrowserBase::Page, true))
        );
        assert!(regs.tab_sdks["A"].in_memory_store);
        let plain = lower(&mut regs, "the page reloads");
        assert_eq!(
            plain.last(),
            Some(&open_of("o2", "A", BrowserBase::Page, true)),
            "the store the SDK was opened with is kept"
        );
    }

    #[test]
    fn an_sdk_opened_with_an_in_memory_store_is_the_tabs_own() {
        let mut regs = in_browser();
        let ops = lower(
            &mut regs,
            "the SDK is opened with an in-memory durable store",
        );
        assert_eq!(ops, vec![open_of("o1", "A", BrowserBase::Page, true)]);
        assert_eq!(
            regs.tab_sdks["A"],
            TabSdk {
                id: "o1".into(),
                base: BrowserBase::Page,
                in_memory_store: true
            }
        );
    }

    #[test]
    fn a_remembered_name_is_recalled_through_the_tabs_sdk_and_judged() {
        let mut regs = in_browser();
        let ops = lower(
            &mut regs,
            "the remembered name of the widget \"w1\" is \"Anvil\"",
        );
        assert_eq!(
            ops,
            vec![
                open_of("o1", "A", BrowserBase::Page, false),
                Op::BrowserRecall {
                    id: "o2".into(),
                    sdk: "o1".into(),
                    widget: "w1".into(),
                },
                Op::ExpectStatic {
                    of: "o2".into(),
                    eq: json!("Anvil"),
                },
            ]
        );
    }

    #[test]
    fn two_origins_on_one_page_hold_two_sdks_and_the_page_origin_one_is_the_tabs_own() {
        let mut regs = in_browser();
        let remembered = lower(
            &mut regs,
            "the caller remembers the widget \"w1\" through an SDK for the page origin",
        );
        assert_eq!(
            remembered,
            vec![
                open_of("o1", "A", BrowserBase::Page, false),
                Op::HostRemember {
                    id: "o2".into(),
                    sdk: "o1".into(),
                    widget: "w1".into(),
                },
            ]
        );
        let recalled = lower(
            &mut regs,
            "the remembered name of the widget \"w1\" through an SDK for the second origin on the same page is \"\"",
        );
        assert_eq!(
            recalled,
            vec![
                open_of("o3", "A", BrowserBase::Second, false),
                Op::BrowserRecall {
                    id: "o4".into(),
                    sdk: "o3".into(),
                    widget: "w1".into(),
                },
                Op::ExpectStatic {
                    of: "o4".into(),
                    eq: json!(""),
                },
            ]
        );
        assert_eq!(regs.tab_sdks["A"].id, "o1");
    }

    #[test]
    fn the_local_storage_claim_holds_only_for_the_prefix_the_sdk_stores_under() {
        let mut regs = in_browser();
        assert_eq!(
            lower(
                &mut regs,
                "the browser's localStorage holds no \"brefwiz.api-bones/v1/\" key"
            ),
            claim(BrowserClaim::NoStoredKey)
        );
        let error = lowering(
            &mut regs,
            "the browser's localStorage holds no \"other/\" key",
        )
        .expect_err("another prefix");
        assert!(error.to_string().contains("other/"));
    }

    #[test]
    fn a_session_is_opened_and_asked_about_through_the_tabs_sdk() {
        let mut regs = in_browser();
        let opened = lower(&mut regs, "the caller has opened a session");
        assert_eq!(
            opened,
            vec![
                open_of("o1", "A", BrowserBase::Page, false),
                Op::BrowserOpenSession {
                    id: "o2".into(),
                    sdk: "o1".into(),
                },
            ]
        );
        assert_eq!(regs.session.as_deref(), Some("o2"));
        let asked = lower(&mut regs, "the caller asks who they are");
        assert_eq!(
            asked,
            vec![Op::BrowserWhoAmI {
                id: "o3".into(),
                sdk: "o1".into(),
            }]
        );
        assert_eq!(regs.value.as_deref(), Some("o3"));
        assert_eq!(regs.last.as_deref(), Some("o3"));
        assert_eq!(
            lower(&mut regs, "the answer is the session that was opened"),
            claim(BrowserClaim::SameSession {
                of: "o3".into(),
                opened: "o2".into()
            })
        );
        assert_eq!(
            lower(&mut regs, "the answer is \"\""),
            vec![Op::ExpectStatic {
                of: "o3".into(),
                eq: json!("")
            }]
        );
    }

    #[test]
    fn a_session_that_was_opened_before_is_the_same_step_as_opening_one() {
        let mut regs = in_browser();
        let ops = lower(&mut regs, "the caller has opened a session");
        assert!(matches!(ops.last(), Some(Op::BrowserOpenSession { .. })));
        assert_eq!(regs.session.as_deref(), Some("o2"));
    }

    #[test]
    fn the_backend_for_frontend_sdk_is_the_one_the_tab_asks_through() {
        let mut regs = in_browser();
        assert_eq!(
            lower(
                &mut regs,
                "the SDK is opened with a backend-for-frontend session"
            ),
            [Op::BrowserOpenBff {
                id: "o1".into(),
                tab: "A".into(),
            }]
        );
        assert_eq!(
            lower(&mut regs, "the caller asks who they are"),
            [Op::BrowserWhoAmI {
                id: "o2".into(),
                sdk: "o1".into(),
            }]
        );
    }

    #[test]
    fn a_session_naming_a_host_only_member_is_opened_by_no_tab_and_is_the_call() {
        for (text, member) in [
            (
                "the caller opens the SDK with a session naming a cookie jar",
                HostSessionMember::CookieJar,
            ),
            (
                "the caller opens the SDK with a session naming a client identity",
                HostSessionMember::ClientIdentity,
            ),
            (
                "the caller opens the SDK with a session naming a server trust",
                HostSessionMember::ServerTrust,
            ),
        ] {
            let mut regs = in_browser();
            assert_eq!(
                lower(&mut regs, text),
                [Op::BrowserOpenNaming {
                    id: "o1".into(),
                    tab: "A".into(),
                    member,
                }]
            );
            assert_eq!(regs.last.as_deref(), Some("o1"));
            assert!(regs.tab_sdks.is_empty(), "no tab SDK left");
        }
    }

    #[test]
    fn the_public_path_is_asked_through_an_sdk_of_its_own() {
        let mut regs = in_browser();
        lower(&mut regs, "the caller has opened a session");
        let ops = lower(
            &mut regs,
            "the caller asks who they are through an SDK opened at the public path of the page origin",
        );
        assert_eq!(
            ops,
            vec![
                open_of("o3", "A", BrowserBase::Public, false),
                Op::BrowserWhoAmI {
                    id: "o4".into(),
                    sdk: "o3".into(),
                },
            ]
        );
        assert_eq!(regs.tab_sdks["A"].id, "o1");
    }

    #[test]
    fn the_requests_of_the_page_origin_are_judged_by_their_headers() {
        let mut regs = in_browser();
        assert_eq!(
            lower(
                &mut regs,
                "the second request carried the \"bw_session\" cookie"
            ),
            claim(BrowserClaim::LatestHeader {
                name: "Cookie".into(),
                present: true
            })
        );
        assert_eq!(
            lower(
                &mut regs,
                "the second request carried no \"Authorization\" header"
            ),
            claim(BrowserClaim::LatestHeader {
                name: "Authorization".into(),
                present: false
            })
        );
        assert_eq!(
            lower(
                &mut regs,
                "the second request named an SDK running in the \"browser\" runtime"
            ),
            claim(BrowserClaim::LatestHeaderEnds {
                name: "x-client-sdk".into(),
                suffix: ";runtime=browser".into()
            })
        );
        assert_eq!(
            lower(
                &mut regs,
                "the server saw no \"Cookie\" header and no caller header"
            ),
            claim(BrowserClaim::LatestAnonymous)
        );
        for text in [
            "the second request carried the \"other\" cookie",
            "the server saw no \"Authorization\" header and no caller header",
        ] {
            assert!(lowering(&mut regs, text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_draft_is_remembered_and_read_in_the_tab_it_names() {
        let mut regs = in_browser();
        let remembered = lower(&mut regs, "tab A remembers the draft \"hello\"");
        assert_eq!(
            remembered,
            vec![
                tab_in("A"),
                open_of("o1", "A", BrowserBase::Page, false),
                Op::BrowserRememberDraft {
                    sdk: "o1".into(),
                    text: "hello".into(),
                },
            ]
        );
        assert_eq!(
            lower(&mut regs, "tab B is opened afterwards"),
            vec![Op::BrowserTab {
                tab: "B".into(),
                action: TabAction::Open
            }]
        );
        let read = lower(&mut regs, "the draft of tab B is \"\"");
        assert_eq!(
            read,
            vec![
                tab_in("B"),
                open_of("o2", "B", BrowserBase::Page, false),
                Op::BrowserDraft {
                    id: "o3".into(),
                    sdk: "o2".into(),
                },
                Op::ExpectStatic {
                    of: "o3".into(),
                    eq: json!("")
                },
            ]
        );
        assert_eq!(regs.tab.as_deref(), Some("B"));
    }

    #[test]
    fn a_tab_that_reloads_reads_its_draft_through_a_new_sdk() {
        let mut regs = in_browser();
        lower(&mut regs, "tab A remembers the draft \"hello\"");
        let reloaded = lower(&mut regs, "tab A reloads");
        assert_eq!(
            reloaded,
            vec![
                Op::BrowserTab {
                    tab: "A".into(),
                    action: TabAction::Reload,
                },
                tab_in("A"),
                open_of("o2", "A", BrowserBase::Page, false),
            ]
        );
        let read = lower(&mut regs, "the draft of tab A is \"hello\"");
        assert!(matches!(
            read.as_slice(),
            [_, Op::BrowserDraft { sdk, .. }, _] if sdk == "o2"
        ));
    }

    #[test]
    fn two_tabs_on_one_cookie_session_each_hold_an_sdk() {
        let mut regs = in_browser();
        let ops = lower(
            &mut regs,
            "tabs A and B each hold an SDK on the same cookie session",
        );
        assert_eq!(
            ops,
            vec![
                Op::BrowserTab {
                    tab: "B".into(),
                    action: TabAction::Open,
                },
                tab_in("A"),
                open_of("o1", "A", BrowserBase::Page, false),
                Op::BrowserOpenSession {
                    id: "o2".into(),
                    sdk: "o1".into(),
                },
                tab_in("B"),
                open_of("o3", "B", BrowserBase::Page, false),
            ]
        );
        assert_eq!(regs.session.as_deref(), Some("o2"));
        assert_eq!(regs.tab_sdks["B"].id, "o3");
    }

    #[test]
    fn a_revoked_session_is_the_fixtures_own_op() {
        let mut regs = in_browser();
        let ops = lower(&mut regs, "the server revoked that session");
        let [Op::Fixture { json }] = ops.as_slice() else {
            panic!("one fixture op");
        };
        assert_eq!(json, &json!({"op": "revoke_session"}));
    }

    #[test]
    fn a_tab_asks_who_it_is_through_its_own_sdk_and_is_the_latest_call() {
        let mut regs = in_browser();
        lower(
            &mut regs,
            "tabs A and B each hold an SDK on the same cookie session",
        );
        let ops = lower(&mut regs, "tab A asks who it is");
        assert_eq!(
            ops,
            vec![
                tab_in("A"),
                Op::BrowserWhoAmI {
                    id: "o4".into(),
                    sdk: "o1".into(),
                },
            ]
        );
        assert_eq!(regs.last.as_deref(), Some("o4"));
        assert_eq!(regs.tab.as_deref(), Some("A"));
    }

    #[test]
    fn the_notice_of_a_tab_is_counted_and_the_next_question_carries_no_old_token() {
        let mut regs = in_browser();
        lower(
            &mut regs,
            "tabs A and B each hold an SDK on the same cookie session",
        );
        assert_eq!(
            lower(
                &mut regs,
                "the unauthenticated notice of tab B was called 1 time(s)"
            ),
            claim(BrowserClaim::Notices {
                tab: "B".into(),
                times: 1
            })
        );
        let ops = lower(
            &mut regs,
            "the next question of tab B sends no CSRF token of the old session",
        );
        assert_eq!(
            ops,
            vec![
                tab_in("B"),
                Op::BrowserWhoAmI {
                    id: "o4".into(),
                    sdk: "o3".into(),
                },
                Op::BrowserExpect {
                    claim: BrowserClaim::NoOldCsrf { tab: "B".into() }
                },
            ]
        );
    }

    #[test]
    fn a_tab_is_frozen_and_then_set_active_and_visible() {
        let mut regs = in_browser();
        assert_eq!(
            lower(&mut regs, "tab B is frozen"),
            vec![Op::BrowserTab {
                tab: "B".into(),
                action: TabAction::Freeze
            }]
        );
        assert_eq!(
            lower(
                &mut regs,
                "tab A asks who it is and tab B is then set active and made visible"
            )
            .last(),
            Some(&Op::BrowserTab {
                tab: "B".into(),
                action: TabAction::Activate
            })
        );
    }

    #[test]
    fn a_count_that_is_not_a_number_is_a_compile_error() {
        let row = row("n", Kind::Host, |c, _| {
            Ok(served(BrowserOrigin::Page, c.n(0)?))
        });
        let captures = Pattern::new("{word}")
            .expect("an expression")
            .captures("x")
            .expect("a word");
        assert!((row.build)(&captures, &mut Regs::default()).is_err());
    }

    #[test]
    fn every_row_of_the_module_has_a_distinct_pattern_that_compiles() {
        let rows = all();
        let mut patterns: Vec<&str> = rows.iter().map(|row| row.pattern).collect();
        patterns.sort_unstable();
        patterns.dedup();
        assert_eq!(patterns.len(), rows.len());
        assert!(rows.iter().all(|row| Pattern::new(row.pattern).is_ok()));
    }
}

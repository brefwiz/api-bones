// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The compiler: Gherkin text and the step table in, a [`Program`] out.
//!
//! Compilation is pure. A step that matches no row, or more than one, is an
//! error; so is a row that builds an op its kind does not allow. [`Regs`] hold
//! what the steps of one scenario refer to by description ("the list", "the
//! pending read", "the opened SDK") and resolve it to op ids, so no emitter
//! ever sees a description.

use std::fmt;

use crate::program::{
    Base, Identity, Kind, Op, OpId, OpKind, PROGRAM_SCHEMA, Program, ScenarioProgram, StepProgram,
};
use crate::table::{Pattern, Row, rows};

/// The step keywords of Gherkin.
pub const KEYWORDS: [&str; 5] = ["Given", "When", "Then", "And", "But"];

/// The tag, without its `@`, of a feature that only the TypeScript SDK carries.
pub const TS_ONLY_TAG: &str = "ts-sdk-only";

/// The tags, without their `@`, that would skip a scenario or a feature. The
/// contract has no skip: a feature carrying one does not compile.
pub const SKIP_TAGS: [&str; 3] = ["wip", "skip", "ignore"];

/// Why a feature does not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// No row matches the step text.
    Unmatched(String),
    /// More than one row matches the step text.
    Ambiguous(String, Vec<&'static str>),
    /// A row cannot lower its step: the text names something no earlier step
    /// set up, or a capture is malformed.
    Build(String),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unmatched(text) => write!(f, "no row matches the step `{text}`"),
            Self::Ambiguous(text, patterns) => {
                write!(f, "the step `{text}` matches {patterns:?}")
            }
            Self::Build(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for CompileError {}

/// What the server does to the request it holds at the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    /// The caller is switched to another subject of the same organization.
    Switch(String),
    /// The credential source answers another `authorization`.
    Bearer(String),
}

/// A spawned read the steps call "the pending read".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// The `spawn` outcome.
    pub id: OpId,
    /// Whether the read is held at the gate, and so must be released.
    pub gated: bool,
}

/// The registers of one scenario.
#[derive(Debug, Default)]
pub struct Regs {
    counter: usize,
    /// The SDK the calls of the scenario go through, once opened.
    pub sdk: Option<OpId>,
    /// The SDK the scenario opened on purpose ("the opened SDK").
    pub opened: Option<OpId>,
    /// The SDK opened at another address of the server.
    pub alt: Option<OpId>,
    /// The page size the numbers client defaults to.
    pub default_page_size: Option<u32>,
    /// "The list".
    pub list: Option<OpId>,
    /// The span the list exposed when it was opened.
    pub list_span: Option<OpId>,
    /// Who the caller was when the list was opened.
    pub list_owner: Option<Identity>,
    /// "The first page".
    pub first_page: Option<OpId>,
    /// "The watch".
    pub watch: Option<OpId>,
    /// "The batch".
    pub batch: Option<OpId>,
    /// "The pending read".
    pub pending: Option<Pending>,
    /// The latest outcome that can be a refusal.
    pub last: Option<OpId>,
    /// The latest outcome that is a value, a batch or a list of them.
    pub value: Option<OpId>,
    /// How many ticks the events server streams.
    pub ticks: u32,
    /// The latest static answer.
    pub answer: Option<OpId>,
    /// The `traceparent` of the caller's trace.
    pub trace: Option<String>,
    /// The caller now.
    pub caller: Option<Identity>,
    /// Every caller whose walk filled the revision cache, in order.
    pub cache_owners: Vec<Identity>,
    /// What the server does to the request it holds.
    pub trigger: Option<Trigger>,
    /// Whether the step being lowered is a `When`.
    pub in_when: bool,
}

impl Regs {
    /// A fresh op id.
    pub fn fresh(&mut self) -> OpId {
        self.counter += 1;
        format!("o{}", self.counter)
    }

    /// The caller now.
    ///
    /// # Errors
    /// When no step named a caller.
    pub fn who(&self) -> Result<Identity, CompileError> {
        self.caller
            .clone()
            .ok_or_else(|| CompileError::Build("no step named the caller before this one".into()))
    }

    /// The SDK of the scenario, opened at the server when no step opened it.
    pub fn sdk(&mut self, ops: &mut Vec<Op>) -> OpId {
        if let Some(sdk) = &self.sdk {
            return sdk.clone();
        }
        let id = self.fresh();
        ops.push(Op::Open {
            id: id.clone(),
            base: Base::Server,
            default_page_size: self.default_page_size,
        });
        self.sdk = Some(id.clone());
        id
    }

    /// Pushes `op`, an op with an outcome that can be a refusal, and makes it
    /// "the latest". When the server holds a trigger, the op runs while the
    /// request is held: spawn, await the gate, act, release, join.
    ///
    /// # Errors
    /// When the trigger needs a caller no step named.
    pub fn place(&mut self, ops: &mut Vec<Op>, op: Op) -> Result<OpId, CompileError> {
        let trigger = if self.in_when {
            self.trigger.take()
        } else {
            None
        };
        let outcome = match trigger {
            None => op.id().map(str::to_owned).unwrap_or_default(),
            Some(trigger) => {
                let pending = self.fresh();
                let joined = self.fresh();
                let who = self.who()?;
                ops.push(Op::Spawn {
                    id: pending.clone(),
                    run: Box::new(op),
                });
                ops.push(Op::GateAwaitHeld);
                ops.push(match trigger {
                    Trigger::Switch(subject) => Op::HostCaller {
                        subject,
                        org: who.org,
                        bearer: None,
                    },
                    Trigger::Bearer(bearer) => Op::HostCaller {
                        subject: who.subject,
                        org: who.org,
                        bearer: Some(bearer),
                    },
                });
                ops.push(Op::GateRelease);
                ops.push(Op::Join {
                    id: joined.clone(),
                    of: pending,
                });
                self.last = Some(joined.clone());
                return Ok(joined);
            }
        };
        ops.push(op);
        self.last = Some(outcome.clone());
        Ok(outcome)
    }

    /// The register `of`, or the error naming what is missing.
    ///
    /// # Errors
    /// When the register is empty.
    pub fn need(register: &Option<OpId>, what: &str) -> Result<OpId, CompileError> {
        register
            .clone()
            .ok_or_else(|| CompileError::Build(format!("no earlier step set up {what}")))
    }
}

/// One scenario of a parsed feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The title.
    pub title: String,
    /// The line of the `Scenario:` keyword, one-based.
    pub line: usize,
    /// `(keyword, text)` of each step.
    pub steps: Vec<(String, String)>,
}

/// The scenarios of a feature file: its tags, comments and prose are skipped.
#[must_use]
pub fn parse_feature(text: &str) -> Vec<Parsed> {
    let mut scenarios: Vec<Parsed> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if let Some(title) = line.strip_prefix("Scenario:") {
            scenarios.push(Parsed {
                title: title.trim().to_owned(),
                line: index + 1,
                steps: Vec::new(),
            });
            continue;
        }
        let Some(current) = scenarios.last_mut() else {
            continue;
        };
        for keyword in KEYWORDS {
            if let Some(step) = line.strip_prefix(keyword).and_then(|r| r.strip_prefix(' ')) {
                current
                    .steps
                    .push((keyword.to_owned(), step.trim().to_owned()));
            }
        }
    }
    scenarios
}

/// Whether the feature `text` belongs to the TypeScript SDK alone, and so to no
/// other lane and no native suite.
///
/// # Errors
/// When a tag would skip a scenario or a feature, or `@ts-sdk-only` sits
/// anywhere but above the `Feature:` line.
pub fn ts_only(text: &str) -> Result<bool, CompileError> {
    let mut only = false;
    let mut in_header = true;
    for line in text.lines().map(str::trim) {
        if line.starts_with("Feature:") {
            in_header = false;
        }
        if !line.starts_with('@') {
            continue;
        }
        for tag in line
            .split_whitespace()
            .filter_map(|tag| tag.strip_prefix('@'))
        {
            if SKIP_TAGS.contains(&tag) {
                return Err(CompileError::Build(format!(
                    "`@{tag}` skips what it tags; nothing in the contract is skipped"
                )));
            }
            if tag == TS_ONLY_TAG {
                if !in_header {
                    return Err(CompileError::Build(format!(
                        "`@{tag}` tags a feature, not a scenario"
                    )));
                }
                only = true;
            }
        }
    }
    Ok(only)
}

/// A title as an identifier: lower case, one underscore between words.
#[must_use]
pub fn slug(title: &str) -> String {
    title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("_")
}

/// The result of compiling a feature.
#[derive(Debug)]
pub struct Compiled {
    /// The program.
    pub program: Program,
    /// Which row (index into [`rows`]) built each step, scenario by scenario.
    pub used: Vec<Vec<usize>>,
}

/// Compiles the feature `text` named `feature`.
///
/// # Errors
/// When a step matches no row or several, or a row cannot lower it.
pub fn compile_feature(feature: &str, text: &str) -> Result<Compiled, CompileError> {
    let table = rows();
    let patterns = table
        .iter()
        .map(|row| Pattern::new(row.pattern))
        .collect::<Result<Vec<_>, _>>()?;
    let mut scenarios = Vec::new();
    let mut used = Vec::new();
    for parsed in parse_feature(text) {
        let mut regs = Regs::default();
        let mut steps = Vec::new();
        let mut rows_used = Vec::new();
        for (keyword, step) in &parsed.steps {
            regs.in_when = keyword == "When";
            let found: Vec<(usize, crate::table::Captures)> = patterns
                .iter()
                .enumerate()
                .filter_map(|(index, pattern)| pattern.captures(step).map(|c| (index, c)))
                .collect();
            let (index, captures) = match found.as_slice() {
                [] => return Err(CompileError::Unmatched(step.clone())),
                [one] => one.clone(),
                many => {
                    return Err(CompileError::Ambiguous(
                        step.clone(),
                        many.iter().map(|(i, _)| table[*i].pattern).collect(),
                    ));
                }
            };
            let row: &Row = &table[index];
            let ops = (row.build)(&captures, &mut regs)?;
            steps.push(StepProgram {
                text: step.clone(),
                kind: row.kind,
                ops,
            });
            rows_used.push(index);
        }
        scenarios.push(ScenarioProgram {
            slug: slug(&parsed.title),
            title: parsed.title,
            line: parsed.line,
            steps,
        });
        used.push(rows_used);
    }
    Ok(Compiled {
        program: Program {
            schema: PROGRAM_SCHEMA.to_owned(),
            feature: feature.to_owned(),
            scenarios,
        },
        used,
    })
}

/// Whether `op` is a call into the SDK rather than a wait, a release or a
/// spawn of another op.
fn is_sdk_call(op: &Op) -> bool {
    op.kind() == OpKind::Sdk
        && !matches!(
            op,
            Op::Wait { .. } | Op::Release { .. } | Op::Spawn { .. } | Op::Join { .. }
        )
}

/// Whether a step of `kind` may build `op`. Gates are legal anywhere; an sdk
/// step may also forget what a cache-filling walk did (fixture and host) and
/// switch the caller while the server holds a request.
fn allowed(kind: Kind, op: &Op) -> bool {
    match (kind, op.kind()) {
        (_, OpKind::Gate)
        | (Kind::Fixture, OpKind::Fixture)
        | (Kind::Host, OpKind::Host)
        | (Kind::Sdk, OpKind::Sdk | OpKind::Expect) => true,
        (Kind::Host, OpKind::Expect) => {
            matches!(op, Op::ExpectHost { .. } | Op::ExpectTracer { .. })
        }
        (Kind::Sdk, OpKind::Fixture) => is_forget(op),
        (Kind::Sdk, OpKind::Host) => matches!(op, Op::HostForget | Op::HostCaller { .. }),
        _ => false,
    }
}

/// Whether a fixture op only forgets what the fixture saw.
fn is_forget(op: &Op) -> bool {
    matches!(op, Op::Fixture { json } if json["op"] == "forget")
}

/// The fixture ops that judge what the server saw.
const OBSERVATIONS: &[&str] = &[
    "count",
    "page_size",
    "budget",
    "no_budget",
    "budget_shrinks",
    "traceparent_valid",
    "traceparent_in",
    "credential",
    "credentials",
    "anonymous",
    "seen",
    "aborted",
];

/// Whether `op` observes what the fixture or the host counted.
fn observes(op: &Op) -> bool {
    match op {
        Op::Fixture { json } => json["op"]
            .as_str()
            .is_some_and(|name| OBSERVATIONS.contains(&name)),
        Op::ExpectHost { .. } | Op::ExpectTracer { .. } => true,
        _ => false,
    }
}

/// The ways `compiled` breaks the validator; empty when it is sound.
#[must_use]
pub fn validate(compiled: &Compiled) -> Vec<String> {
    let table = rows();
    let mut problems = Vec::new();
    let mut seen = vec![false; table.len()];
    for (scenario, rows_used) in compiled.program.scenarios.iter().zip(&compiled.used) {
        for index in rows_used {
            seen[*index] = true;
        }
        for step in &scenario.steps {
            for op in &step.ops {
                if !allowed(step.kind, op) {
                    problems.push(format!(
                        "{}: `{}` is a {:?} step that builds {:?}",
                        scenario.slug,
                        step.text,
                        step.kind,
                        op.kind()
                    ));
                }
            }
        }
        let ops: Vec<&Op> = scenario.steps.iter().flat_map(|s| s.ops.iter()).collect();
        if !ops.iter().any(|op| is_sdk_call(op)) {
            problems.push(format!("{}: no sdk op", scenario.slug));
        }
        if let Some(cache) = ops
            .iter()
            .position(|op| matches!(op, Op::ExpectCache { .. }))
        {
            if ops[cache..].iter().any(|op| observes(op)) {
                problems.push(format!(
                    "{}: an observation follows expect.cache, which sends requests",
                    scenario.slug
                ));
            }
        }
    }
    for (index, row) in table.iter().enumerate() {
        if !seen[index] {
            problems.push(format!("unused row `{}`", row.pattern));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    const SDK_CALL: &str = include_str!("../../tests/sdk-call/features/sdk_call.feature");

    #[test]
    fn a_feature_parses_into_scenarios_and_steps() {
        let parsed = parse_feature(
            "Feature: f\n  prose Given not a step\n  @tag\n  Scenario: A b-c\n    Given x\n    And y z\n    # Then no\n    When w\n",
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "A b-c");
        assert_eq!(parsed[0].line, 4);
        assert_eq!(
            parsed[0].steps,
            vec![
                ("Given".to_owned(), "x".to_owned()),
                ("And".to_owned(), "y z".to_owned()),
                ("When".to_owned(), "w".to_owned()),
            ]
        );
        assert_eq!(slug("A part-cursor, the 1st!"), "a_part_cursor_the_1st");
    }

    #[test]
    fn only_the_feature_can_be_tagged_for_one_language() {
        assert_eq!(ts_only("@library @ts-sdk-only\nFeature: F\n"), Ok(true));
        assert_eq!(ts_only("@library @sdk-call\nFeature: F\n"), Ok(false));
        let scenario = ts_only("@library\nFeature: F\n  @ts-sdk-only\n  Scenario: S\n");
        assert!(
            matches!(scenario, Err(CompileError::Build(why)) if why.contains("not a scenario"))
        );
    }

    #[test]
    fn a_skip_tag_on_a_feature_or_a_scenario_is_an_error() {
        for text in [
            "@wip\nFeature: F\n",
            "@library @skip\nFeature: F\n",
            "Feature: F\n  @ignore\n  Scenario: S\n",
            "Feature: F\n  @sdk-call @wip\n  Scenario: S\n",
        ] {
            let error = ts_only(text).unwrap_err();
            assert!(matches!(error, CompileError::Build(why) if why.contains("skips")));
        }
    }

    #[test]
    fn a_step_no_row_matches_is_refused() {
        let error = compile_feature("f", "Scenario: s\n  Given nothing like it\n").unwrap_err();
        assert_eq!(error, CompileError::Unmatched("nothing like it".into()));
    }

    #[test]
    fn a_step_that_needs_an_earlier_step_says_which() {
        let error = compile_feature(
            "f",
            "Scenario: s\n  Then every request the server saw carried the caller's credential\n",
        )
        .unwrap_err();
        assert!(matches!(error, CompileError::Build(why) if why.contains("caller")));
    }

    fn lowered(steps: &str) -> Vec<Op> {
        compile_feature("f", &format!("Scenario: s\n{steps}"))
            .expect("every step has a row")
            .program
            .scenarios
            .remove(0)
            .steps
            .into_iter()
            .flat_map(|step| step.ops)
            .collect()
    }

    #[test]
    fn leaving_a_list_is_proven_by_one_more_read() {
        let ops = lowered(
            "  Given the SDK caller is \"ada\" of organization \"acme\"\n  When the caller walks the numbers list by items and leaves after 2 items\n  Then the list gives nothing after the caller left\n",
        );
        assert!(matches!(
            &ops[ops.len() - 2..],
            [Op::ListNext { of: read, .. }, Op::ExpectOver { of: over }] if read == over
        ));
    }

    #[test]
    fn a_watch_is_proven_over_by_one_more_read() {
        for step in [
            "the watch gives nothing after the caller left",
            "the watch has ended",
        ] {
            let ops = lowered(&format!(
                "  Given the SDK caller is \"ada\" of organization \"acme\"\n  When the caller watches the events through the SDK and leaves after 1 ticks\n  Then {step}\n"
            ));
            assert!(
                matches!(
                    &ops[ops.len() - 2..],
                    [Op::WatchNext { of: read, .. }, Op::ExpectOver { of: over }] if read == over
                ),
                "{step}: {ops:?}"
            );
        }
    }

    #[test]
    fn the_callers_written_credential_is_sent_in_the_fixtures_grammar() {
        let ops = lowered(
            "  Given the SDK caller is \"ada\" of organization \"acme\"\n  Then the requests the server saw carried the credentials \"Bearer caller,Bearer refreshed\" in order\n",
        );
        assert!(matches!(
            ops.last(),
            Some(Op::Fixture { json }) if json["eq"]
                == serde_json::json!(["Bearer bones:ada:acme", "Bearer refreshed"])
        ));
    }

    #[test]
    fn a_filled_revision_cache_has_an_sdk_of_its_own_and_a_filled_session_keeps_it() {
        let opens = |step: &str| {
            lowered(&format!(
                "  Given the SDK caller is \"ada\" of organization \"acme\"\n  And {step}\n  And {step}\n"
            ))
            .iter()
            .filter(|op| matches!(op, Op::Open { .. }))
            .count()
        };
        assert_eq!(opens("the revision cache holds the numbers list"), 2);
        assert_eq!(
            opens("the revision cache holds the parts of the widget \"w1\""),
            2
        );
        assert_eq!(opens("the caller's session holds the numbers list"), 1);
    }

    #[test]
    fn the_sdk_call_feature_compiles_and_validates() {
        let compiled = compile_feature("sdk_call", SDK_CALL).expect("every step has a row");
        assert_eq!(compiled.program.scenarios.len(), 90);
        let problems = validate(&compiled);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn the_program_is_stable_across_compiles() {
        let a = compile_feature("sdk_call", SDK_CALL).unwrap().program;
        let b = compile_feature("sdk_call", SDK_CALL).unwrap().program;
        assert_eq!(a.sha256(), b.sha256());
    }

    #[test]
    fn the_validator_refuses_a_scenario_without_an_sdk_op_and_a_late_observation() {
        let mut compiled = compile_feature(
            "f",
            "Scenario: s\n  Given the SDK caller is \"ada\" of organization \"acme\"\n",
        )
        .unwrap();
        let problems = validate(&compiled);
        assert!(problems.iter().any(|p| p.contains("no sdk op")));
        compiled.program.scenarios[0].steps[0]
            .ops
            .push(Op::ExpectCache {
                client: crate::program::Client::Numbers,
                method: "list".into(),
                args: serde_json::json!({}),
                holds: false,
                who: None,
            });
        compiled.program.scenarios[0].steps[0]
            .ops
            .push(Op::ExpectHost {
                told: Some(0),
                refreshed: None,
            });
        let problems = validate(&compiled);
        assert!(problems.iter().any(|p| p.contains("follows expect.cache")));
    }

    #[test]
    fn a_compile_error_says_what_it_refused() {
        assert_eq!(
            CompileError::Unmatched("a step".into()).to_string(),
            "no row matches the step `a step`"
        );
        assert_eq!(
            CompileError::Ambiguous("a step".into(), vec!["x", "y"]).to_string(),
            "the step `a step` matches [\"x\", \"y\"]"
        );
        assert_eq!(CompileError::Build("why".into()).to_string(), "why");
    }

    fn caller(subject: &str) -> Identity {
        Identity {
            subject: subject.to_owned(),
            org: "acme".to_owned(),
        }
    }

    #[test]
    fn op_ids_are_fresh_and_the_registers_name_what_is_missing() {
        let mut regs = Regs::default();
        assert_eq!(regs.fresh(), "o1");
        assert_eq!(regs.fresh(), "o2");
        assert_eq!(
            regs.who(),
            Err(CompileError::Build(
                "no step named the caller before this one".into()
            ))
        );
        regs.caller = Some(caller("ada"));
        assert_eq!(regs.who(), Ok(caller("ada")));
        assert_eq!(
            Regs::need(&None, "the list"),
            Err(CompileError::Build(
                "no earlier step set up the list".into()
            ))
        );
        assert_eq!(
            Regs::need(&Some("l".into()), "the list"),
            Ok("l".to_owned())
        );
    }

    #[test]
    fn the_sdk_is_opened_once_with_the_default_page_size_and_then_reused() {
        let mut regs = Regs {
            default_page_size: Some(4),
            ..Regs::default()
        };
        let mut ops = Vec::new();
        let first = regs.sdk(&mut ops);
        let again = regs.sdk(&mut ops);
        assert_eq!(first, again);
        assert_eq!(
            ops,
            vec![Op::Open {
                id: first,
                base: Base::Server,
                default_page_size: Some(4),
            }]
        );
    }

    fn a_call() -> Op {
        Op::Wait { ms: 1 }
    }

    #[test]
    fn a_placed_op_is_the_latest_outcome_and_runs_in_place_without_a_trigger() {
        let mut regs = Regs::default();
        let mut ops = Vec::new();
        let op = Op::ListNext {
            id: "n".into(),
            of: "l".into(),
        };
        assert_eq!(regs.place(&mut ops, op.clone()), Ok("n".to_owned()));
        assert_eq!(ops, vec![op]);
        assert_eq!(regs.last.as_deref(), Some("n"));

        let mut ops = Vec::new();
        let unnamed = regs.place(&mut ops, a_call());
        assert_eq!(unnamed, Ok(String::new()));

        regs.in_when = false;
        regs.trigger = Some(Trigger::Bearer("tok".into()));
        regs.place(&mut ops, a_call()).expect("places");
        assert!(regs.trigger.is_some(), "a trigger waits for a When step");
    }

    #[test]
    fn a_trigger_makes_the_op_run_while_the_server_holds_its_request() {
        for (trigger, who) in [
            (Trigger::Bearer("tok".into()), ("ada", Some("tok"))),
            (Trigger::Switch("bob".into()), ("bob", None)),
        ] {
            let mut regs = Regs {
                in_when: true,
                caller: Some(caller("ada")),
                trigger: Some(trigger),
                ..Regs::default()
            };
            let mut ops = Vec::new();
            let op = Op::ListNext {
                id: "n".into(),
                of: "l".into(),
            };
            let joined = regs.place(&mut ops, op.clone()).expect("places");
            assert_eq!(joined, "o2");
            assert_eq!(regs.last.as_deref(), Some("o2"));
            assert!(regs.trigger.is_none());
            assert_eq!(
                ops,
                vec![
                    Op::Spawn {
                        id: "o1".into(),
                        run: Box::new(op),
                    },
                    Op::GateAwaitHeld,
                    Op::HostCaller {
                        subject: who.0.into(),
                        org: "acme".into(),
                        bearer: who.1.map(str::to_owned),
                    },
                    Op::GateRelease,
                    Op::Join {
                        id: "o2".into(),
                        of: "o1".into(),
                    },
                ]
            );
        }
    }

    #[test]
    fn a_trigger_without_a_caller_is_a_compile_error() {
        let mut regs = Regs {
            in_when: true,
            trigger: Some(Trigger::Switch("bob".into())),
            ..Regs::default()
        };
        assert_eq!(
            regs.place(&mut Vec::new(), a_call()),
            Err(CompileError::Build(
                "no step named the caller before this one".into()
            ))
        );
    }

    #[test]
    fn each_step_kind_may_build_only_its_own_ops() {
        let forget = Op::Fixture {
            json: serde_json::json!({"op": "forget"}),
        };
        let count = Op::Fixture {
            json: serde_json::json!({"op": "count"}),
        };
        let open = Op::Open {
            id: "o".into(),
            base: Base::Server,
            default_page_size: None,
        };
        let expect = Op::ExpectNoError { of: "o".into() };
        let host_expect = Op::ExpectHost {
            told: None,
            refreshed: None,
        };
        let tracer = Op::ExpectTracer {
            spans: vec![],
            all_ended: None,
            carried: None,
        };
        assert!(allowed(Kind::Fixture, &count));
        assert!(allowed(Kind::Fixture, &Op::GateRelease));
        assert!(allowed(Kind::Sdk, &Op::GateHold { nth: 1 }));
        assert!(allowed(Kind::Sdk, &open));
        assert!(allowed(Kind::Sdk, &expect));
        assert!(allowed(Kind::Sdk, &forget));
        assert!(!allowed(Kind::Sdk, &count));
        assert!(allowed(Kind::Sdk, &Op::HostForget));
        assert!(allowed(
            Kind::Sdk,
            &Op::HostCaller {
                subject: "a".into(),
                org: "b".into(),
                bearer: None,
            }
        ));
        assert!(!allowed(Kind::Sdk, &Op::HostAnonymous));
        assert!(allowed(Kind::Host, &Op::HostAnonymous));
        assert!(allowed(Kind::Host, &host_expect));
        assert!(allowed(Kind::Host, &tracer));
        assert!(!allowed(Kind::Host, &expect));
        assert!(!allowed(Kind::Host, &open));
        assert!(!allowed(Kind::Fixture, &open));
        assert!(!allowed(Kind::Fixture, &Op::HostAnonymous));
    }

    #[test]
    fn only_a_call_is_an_sdk_call_and_only_a_count_is_an_observation() {
        assert!(!is_sdk_call(&Op::HostForget));
        assert!(!is_sdk_call(&Op::Wait { ms: 1 }));
        assert!(!is_sdk_call(&Op::Release { gc: false }));
        assert!(is_sdk_call(&Op::ListCancel { of: "l".into() }));
        assert!(is_forget(&Op::Fixture {
            json: serde_json::json!({"op": "forget"})
        }));
        assert!(!is_forget(&Op::GateRelease));
        let seen = |name: &str| {
            observes(&Op::Fixture {
                json: serde_json::json!({"op": name}),
            })
        };
        assert!(seen("count"));
        assert!(seen("aborted"));
        assert!(!seen("forget"));
        assert!(!observes(&Op::Fixture {
            json: serde_json::json!({})
        }));
        assert!(observes(&Op::ExpectHost {
            told: None,
            refreshed: None
        }));
        assert!(!observes(&Op::GateRelease));
    }

    #[test]
    fn the_validator_names_a_step_that_builds_another_kinds_op() {
        let program = Program {
            schema: PROGRAM_SCHEMA.to_owned(),
            feature: "f".to_owned(),
            scenarios: vec![ScenarioProgram {
                slug: "s".to_owned(),
                title: "S".to_owned(),
                line: 1,
                steps: vec![StepProgram {
                    text: "the server is up".to_owned(),
                    kind: Kind::Fixture,
                    ops: vec![Op::Open {
                        id: "o1".into(),
                        base: Base::Server,
                        default_page_size: None,
                    }],
                }],
            }],
        };
        let problems = validate(&Compiled {
            program,
            used: vec![vec![]],
        });
        assert!(
            problems
                .contains(&"s: `the server is up` is a Fixture step that builds Sdk".to_owned()),
            "{problems:#?}"
        );
        assert!(problems.iter().any(|p| p.starts_with("unused row `")));
    }
}

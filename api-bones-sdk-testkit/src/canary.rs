// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The canaries: one per form of expectation, each proving that its form can
//! go red.
//!
//! A suite whose expectations accept whatever the SDK returns would pass
//! whatever the SDK did. Each form of expectation has one
//! canary: the steps of a contract scenario through the step that expects
//! that form, then the same form with one wrong literal. The canary passes
//! only when its last op fails by assertion; it fails when that op passes,
//! and again when it crashes or times out.
//!
//! A canary is no Gherkin. The corpus and the generator both build it here,
//! from the contract feature, so every lane runs the same program, and its
//! golden is its source golden cut to the canary's prefix.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::compile::{CompileError, Compiled, compile_feature, parse_feature};
use crate::golden::{Golden, GoldenStep};
use crate::program::{Op, ScenarioProgram};

/// The feature name of the canary program and of its goldens.
pub const FEATURE: &str = "canary";

/// The feature of the contract the canaries are cut from.
pub const SOURCE: &str = "sdk_call";

/// A form of expectation that can go red.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Form {
    /// `expect.value`.
    Value,
    /// `expect.values`.
    Values,
    /// `expect.static`.
    Static,
    /// `expect.pages`.
    Pages,
    /// `expect.items`.
    Items,
    /// `expect.page`.
    Page,
    /// `expect.from_cache`.
    FromCache,
    /// `expect.over`.
    Over,
    /// `expect.ticks`.
    Ticks,
    /// `expect.batch`.
    Batch,
    /// `expect.error`.
    Error,
    /// `expect.no_error`.
    NoError,
    /// `expect.span`.
    Span,
    /// `expect.host`.
    Host,
    /// `expect.tracer`.
    Tracer,
    /// `expect.spans_omit`.
    SpansOmit,
    /// `expect.cache`.
    Cache,
    /// `expect.surface`.
    Surface,
}

/// Every form, in the order of the canary program.
pub const ALL: [Form; 18] = [
    Form::Value,
    Form::Values,
    Form::Static,
    Form::Pages,
    Form::Items,
    Form::Page,
    Form::FromCache,
    Form::Over,
    Form::Ticks,
    Form::Batch,
    Form::Error,
    Form::NoError,
    Form::Span,
    Form::Host,
    Form::Tracer,
    Form::SpansOmit,
    Form::Cache,
    Form::Surface,
];

/// What a canary is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// The form it proves.
    pub form: Form,
    /// The slug of the contract scenario it starts from.
    pub source: &'static str,
    /// The op of the form, as the wire names it.
    pub op: &'static str,
    /// The last step of the source it keeps.
    pub after: &'static str,
    /// The step with the wrong literal; it must go red.
    pub wrong: &'static str,
    /// The title of the canary.
    pub title: &'static str,
}

const CALL_SPAN: &str = "a_call_opens_one_client_span_when_it_starts_and_ends_it_with_its_outcome";
const STATIC: &str = "a_static_function_of_the_sdk_answers_without_a_client_or_a_server";
const PAGE_ERROR: &str = "a_cursor_the_server_refuses_as_expired_ends_the_walk_with_a_pageerror";

impl Form {
    /// The op of the form, as the wire names it.
    #[must_use]
    pub const fn op(self) -> &'static str {
        match self {
            Self::Value => "expect.value",
            Self::Values => "expect.values",
            Self::Static => "expect.static",
            Self::Pages => "expect.pages",
            Self::Items => "expect.items",
            Self::Page => "expect.page",
            Self::FromCache => "expect.from_cache",
            Self::Over => "expect.over",
            Self::Ticks => "expect.ticks",
            Self::Batch => "expect.batch",
            Self::Error => "expect.error",
            Self::NoError => "expect.no_error",
            Self::Span => "expect.span",
            Self::Host => "expect.host",
            Self::Tracer => "expect.tracer",
            Self::SpansOmit => "expect.spans_omit",
            Self::Cache => "expect.cache",
            Self::Surface => "expect.surface",
        }
    }

    /// The title of the canary of the form.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Value => "The value of a response can be refuted",
            Self::Values => "The values of concurrent responses can be refuted",
            Self::Static => "The answer of a static function can be refuted",
            Self::Pages => "The pages of a list can be refuted",
            Self::Items => "The items of an abandoned walk can be refuted",
            Self::Page => "The content of the first page can be refuted",
            Self::FromCache => "The origin of a page can be refuted",
            Self::Over => "The end of a walk can be refuted",
            Self::Ticks => "The ticks of a stream can be refuted",
            Self::Batch => "The order of a batch can be refuted",
            Self::Error => "The kind of a page failure can be refuted",
            Self::NoError => "The absence of a refusal can be refuted",
            Self::Span => "The span of a list can be refuted",
            Self::Host => "What the host was told can be refuted",
            Self::Tracer => "The spans of a tracer can be refuted",
            Self::SpansOmit => "What the spans of a tracer omit can be refuted",
            Self::Cache => "What the revision cache holds can be refuted",
            Self::Surface => "The kind of a member of the surface can be refuted",
        }
    }

    /// The source scenario, the last step it keeps and the wrong step.
    const fn steps(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Value => (
                CALL_SPAN,
                r#"the response is the widget "w1" named "Anvil""#,
                r#"the response is the widget "w1" named "Bolt""#,
            ),
            Self::Values => (
                "concurrent_calls_refused_on_one_credential_renew_it_once",
                r#"every concurrent call answered its own widget out of "w1,w2,w3,w4" named "Anvil""#,
                r#"every concurrent call answered its own widget out of "w2,w1,w3,w4" named "Anvil""#,
            ),
            Self::Static => (STATIC, "the static answer is 5", "the static answer is 6"),
            Self::Pages => (
                "a_list_opens_one_client_span_per_page_under_the_span_of_the_walk",
                r#"the caller received the pages "1,2|3,4|5""#,
                r#"the caller received the pages "3,4|1,2|5""#,
            ),
            Self::Items => (
                "leaving_an_item_walk_early_releases_the_list",
                r#"the caller received the items "1,2,3""#,
                r#"the caller received the items "1,2,3,4""#,
            ),
            Self::Page => (
                "the_first_page_of_a_list_is_read_on_its_own",
                r#"the first page holds the numbers "1,2""#,
                r#"the first page holds the numbers "1,3""#,
            ),
            Self::FromCache => (
                "a_list_the_server_confirms_unchanged_is_not_replayed_to_a_client_of_another_server_address",
                "no page the caller received came from the revision cache",
                "every page the caller received came from the revision cache",
            ),
            Self::Over => (
                "the_first_page_of_an_opened_list_is_read_alone_and_ends_its_walk",
                "the first page says a next page follows",
                "the walk is over",
            ),
            Self::Ticks => (
                "a_stream_delivers_its_ticks_one_by_one",
                r#"the caller received the ticks "0,1,2""#,
                r#"the caller received the ticks "0,1""#,
            ),
            Self::Batch => (
                "a_batch_owns_one_call_budget_for_the_whole_call",
                r#"the batch delivered the widgets "w1=Anvil,w2=Bolt" in request order"#,
                r#"the batch delivered the widgets "w2=Bolt,w1=Anvil" in request order"#,
            ),
            Self::Error => (
                PAGE_ERROR,
                r#"the walk is refused with a PageError of kind "cursor_expired" after 2 pages and 4 items"#,
                r#"the walk is refused with a PageError of kind "cursor_invalid" after 2 pages and 4 items"#,
            ),
            Self::NoError => (
                PAGE_ERROR,
                r#"the walk is refused with a PageError of kind "cursor_expired" after 2 pages and 4 items"#,
                "the walk ended without refusal",
            ),
            Self::Span => (
                "a_list_exposes_no_span_when_the_tracer_does_not_record",
                "the numbers list exposes no span",
                "the numbers list exposes the span of its walk",
            ),
            Self::Host => (
                "a_server_that_refuses_the_refreshed_credential_as_unauthenticated_is_told_to_the_host_and_drops_the_revision_cache",
                "the host was told 1 time(s) that a server refused the caller as unauthenticated",
                "the host was told 0 time(s) that a server refused the caller as unauthenticated",
            ),
            Self::Tracer => (
                CALL_SPAN,
                r#"the tracer started 1 call span and 1 client span named "contract.v1.WidgetsService/GetWidget""#,
                r#"the tracer started 2 call spans and 1 client span named "contract.v1.WidgetsService/GetWidget""#,
            ),
            Self::SpansOmit => (
                "baggage_never_reaches_the_spans_the_tracer_records",
                r#"no span the tracer started names the baggage "tenant-secret-key=tenant-secret-value""#,
                r#"no span the tracer started names the baggage "contract.v1.WidgetsService/GetWidget""#,
            ),
            Self::Cache => (
                "a_credential_refused_as_unauthenticated_is_refreshed_once_and_the_call_replayed",
                "the revision cache still holds the numbers list",
                "the caller's revision cache is empty",
            ),
            Self::Surface => (
                STATIC,
                r#"the wrapper lists "clamp" as a "sync" method of the surface "sdk-call""#,
                r#"the wrapper lists "clamp" as a "stream" method of the surface "sdk-call""#,
            ),
        }
    }
}

/// The row of `form`.
#[must_use]
pub const fn row(form: Form) -> Row {
    let (source, after, wrong) = form.steps();
    Row {
        form,
        source,
        op: form.op(),
        after,
        wrong,
        title: form.title(),
    }
}

/// The canary feature built from the contract feature `source`: one scenario
/// per form, in the order of [`ALL`].
///
/// # Errors
/// When a row names a scenario or a step the source does not have.
pub fn text(source: &str) -> Result<String, CompileError> {
    let scenarios = parse_feature(source);
    let mut out = format!("Feature: {FEATURE}\n");
    for form in ALL {
        let row = row(form);
        let scenario = scenarios
            .iter()
            .find(|parsed| parsed.slug == row.source)
            .ok_or_else(|| {
                CompileError::Build(format!("{form:?}: no scenario `{}`", row.source))
            })?;
        let end = scenario
            .steps
            .iter()
            .position(|(_, step)| step == row.after)
            .ok_or_else(|| {
                CompileError::Build(format!(
                    "{form:?}: `{}` has no step `{}`",
                    row.source, row.after
                ))
            })?;
        let _ = writeln!(out, "  Scenario: {}", row.title);
        for (keyword, step) in &scenario.steps[..=end] {
            let _ = writeln!(out, "    {keyword} {step}");
        }
        let _ = writeln!(out, "    And {}", row.wrong);
    }
    Ok(out)
}

/// The canary program built from the contract feature `source`. The last op
/// of each scenario is the op that must go red.
///
/// # Errors
/// When [`text`] fails, a step does not compile, or a canary does not end
/// with the op of its form.
pub fn compile(source: &str) -> Result<Compiled, CompileError> {
    let compiled = compile_feature(FEATURE, &text(source)?)?;
    ends_with_its_form(&compiled)?;
    Ok(compiled)
}

/// Whether every canary of `compiled` ends with the op of its form.
fn ends_with_its_form(compiled: &Compiled) -> Result<(), CompileError> {
    for (form, scenario) in ALL.into_iter().zip(&compiled.program.scenarios) {
        let last = scenario.steps.last().and_then(|step| step.ops.last());
        if last.map(name).as_deref() != Some(form.op()) {
            return Err(CompileError::Build(format!(
                "{form:?}: `{}` does not end with `{}`",
                scenario.slug,
                form.op()
            )));
        }
    }
    Ok(())
}

/// The golden of `canary`: the golden `source` of its source scenario cut to
/// the canary's prefix, then the wrong step with no outcome. It carries the
/// sha of the canary program.
///
/// # Errors
/// When the source golden is shorter than the prefix or a step of the prefix
/// differs from the step the source golden recorded.
pub fn golden(
    canary: &ScenarioProgram,
    source: &Golden,
    program_sha256: &str,
) -> Result<Golden, String> {
    let (wrong, prefix) = canary
        .steps
        .split_last()
        .ok_or_else(|| format!("`{}` has no step", canary.slug))?;
    let recorded = source.steps.get(..prefix.len()).ok_or_else(|| {
        format!(
            "the golden of `{}` is shorter than the prefix of `{}`",
            source.title, canary.slug
        )
    })?;
    if let Some((step, _)) = prefix
        .iter()
        .zip(recorded)
        .find(|(step, kept)| step.text != kept.text || step.ops != kept.ops)
    {
        return Err(format!(
            "`{}`: the step `{}` differs from the golden of `{}`",
            canary.slug, step.text, source.title
        ));
    }
    let mut steps = recorded.to_vec();
    steps.push(GoldenStep {
        text: wrong.text.clone(),
        kind: wrong.kind,
        ops: wrong.ops.clone(),
        outcome: BTreeMap::new(),
    });
    Ok(Golden {
        schema: source.schema.clone(),
        recorded_by: source.recorded_by.clone(),
        program_sha256: program_sha256.to_owned(),
        fixture_sha256: source.fixture_sha256.clone(),
        feature: FEATURE.to_owned(),
        line: canary.line,
        title: canary.title.clone(),
        steps,
    })
}

/// The wire name of `op`.
fn name(op: &Op) -> String {
    serde_json::to_value(op).expect("an op serialises")["op"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const SDK_CALL: &str = include_str!("../../tests/sdk-call/features/sdk_call.feature");

    #[test]
    fn every_form_has_its_own_row() {
        let forms: BTreeSet<Form> = ALL.into_iter().collect();
        assert_eq!(forms.len(), ALL.len());
        for form in ALL {
            assert_eq!(row(form).form, form);
        }
        let ops: BTreeSet<&str> = ALL.into_iter().map(|form| row(form).op).collect();
        let titles: BTreeSet<&str> = ALL.into_iter().map(|form| row(form).title).collect();
        assert_eq!((ops.len(), titles.len()), (ALL.len(), ALL.len()));
    }

    #[test]
    fn every_expect_op_of_the_contract_has_a_form() {
        let program = compile_feature("sdk_call", SDK_CALL).unwrap().program;
        let used: BTreeSet<String> = program
            .scenarios
            .iter()
            .flat_map(|scenario| &scenario.steps)
            .flat_map(|step| &step.ops)
            .map(name)
            .filter(|op| op.starts_with("expect."))
            .collect();
        let forms: BTreeSet<String> = ALL
            .into_iter()
            .map(|form| row(form).op.to_owned())
            .collect();
        assert_eq!(used, forms);
    }

    #[test]
    fn every_canary_is_its_source_prefix_then_its_wrong_step() {
        let compiled = compile(SDK_CALL).unwrap();
        let source = compile_feature("sdk_call", SDK_CALL).unwrap().program;
        assert_eq!(compiled.program.feature, FEATURE);
        assert_eq!(compiled.program.scenarios.len(), ALL.len());
        for (form, canary) in ALL.into_iter().zip(&compiled.program.scenarios) {
            let row = row(form);
            let from = source
                .scenarios
                .iter()
                .find(|scenario| scenario.slug == row.source)
                .unwrap();
            let (wrong, prefix) = canary.steps.split_last().unwrap();
            assert_eq!(prefix, &from.steps[..prefix.len()], "{form:?}");
            assert_eq!(prefix.last().unwrap().text, row.after, "{form:?}");
            assert_eq!(wrong.text, row.wrong, "{form:?}");
            assert_eq!(canary.title, row.title);
        }
    }

    #[test]
    fn a_row_naming_what_the_source_lacks_is_refused() {
        let error = text("Feature: f\n  Scenario: other\n    Given x\n").unwrap_err();
        assert!(error.to_string().contains("no scenario"));
        let renamed = SDK_CALL.replace("the static answer is 5", "the static answer is 7");
        let error = text(&renamed).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("has no step `the static answer is 5`")
        );
    }

    #[test]
    fn a_canary_that_does_not_end_with_its_form_is_refused() {
        let mut compiled = compile(SDK_CALL).unwrap();
        let first = &mut compiled.program.scenarios[0];
        first.steps.last_mut().unwrap().ops.clear();
        let error = ends_with_its_form(&compiled).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not end with `expect.value`")
        );
    }

    fn recorded(scenario: &ScenarioProgram) -> Golden {
        Golden {
            schema: "s".into(),
            recorded_by: "direct".into(),
            program_sha256: "source".into(),
            fixture_sha256: "f".into(),
            feature: "sdk_call".into(),
            line: scenario.line,
            title: scenario.title.clone(),
            steps: scenario
                .steps
                .iter()
                .map(|step| GoldenStep {
                    text: step.text.clone(),
                    kind: step.kind,
                    ops: step.ops.clone(),
                    outcome: BTreeMap::from([("o".into(), serde_json::json!(1))]),
                })
                .collect(),
        }
    }

    #[test]
    fn the_golden_of_a_canary_is_its_source_golden_cut_to_its_prefix() {
        let compiled = compile(SDK_CALL).unwrap();
        let source = compile_feature("sdk_call", SDK_CALL).unwrap().program;
        let canary = &compiled.program.scenarios[0];
        let from = source
            .scenarios
            .iter()
            .find(|scenario| scenario.slug == row(Form::Value).source)
            .unwrap();
        let mut kept = recorded(from);
        let made = golden(canary, &kept, "canary").unwrap();
        assert_eq!(made.steps.len(), canary.steps.len());
        assert_eq!(
            made.steps[..canary.steps.len() - 1],
            kept.steps[..canary.steps.len() - 1]
        );
        let last = made.steps.last().unwrap();
        assert!(last.outcome.is_empty());
        assert_eq!(last.text, row(Form::Value).wrong);
        assert_eq!(
            (
                made.program_sha256.as_str(),
                made.feature.as_str(),
                made.line
            ),
            ("canary", FEATURE, canary.line)
        );
        kept.steps[0].text = "elsewhere".into();
        assert!(
            golden(canary, &kept, "canary")
                .unwrap_err()
                .contains("differs")
        );
        kept.steps.truncate(1);
        assert!(
            golden(canary, &kept, "canary")
                .unwrap_err()
                .contains("shorter")
        );
        let empty = ScenarioProgram {
            steps: Vec::new(),
            ..canary.clone()
        };
        assert!(
            golden(&empty, &kept, "canary")
                .unwrap_err()
                .contains("no step")
        );
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/task_handles.feature`.
//!
//! Every scenario compiles the release of one contract against the shipped
//! `bones/v1` files and reads the manifest header back.

use api_bones_automation::{CompileError, CompileInput, compile, read_header};
use cucumber::{given, then, when};

use super::compiled::compiled;
use super::orders_contract::ORDERS_CONTRACT;
use crate::world::TaskHandlesWorld;

const ON_ORDERS: &str = r#"handles: { subjects: { kind: "order" } start: TASK_START_AUTOMATIC }"#;
const TRIGGER: &str = r#"trigger: { event: "orders.v1.OrderPlaced" }"#;
const FROM_TASK: &str = r#"task_subject: { kind: "order" }"#;
const FROM_EVENT: &str = r#"trigger_field: "order_id""#;

/// The contract whose document starts as `starts` says and binds `source`.
fn contract(starts: &str, source: &str) -> String {
    ORDERS_CONTRACT
        .replacen(TRIGGER, starts, 1)
        .replacen(FROM_EVENT, source, 1)
}

#[given("a shipping automation that takes order tasks")]
fn given_tasks(world: &mut TaskHandlesWorld) {
    world.source = contract(ON_ORDERS, FROM_TASK);
}

#[given("a shipping automation that only reacts to an event")]
fn given_event(world: &mut TaskHandlesWorld) {
    world.source = contract(TRIGGER, FROM_EVENT);
}

#[given(regex = r"^a shipping automation with (.+)$")]
fn given_defect(world: &mut TaskHandlesWorld, defect: String) {
    let (starts, source) = match defect.as_str() {
        "neither a trigger nor a task match" => (String::new(), FROM_TASK),
        "a match that names nothing" => (
            "handles: { start: TASK_START_OFFERED }".to_owned(),
            FROM_EVENT,
        ),
        "a match without a start mode" => (
            ON_ORDERS.replace(" start: TASK_START_AUTOMATIC", ""),
            FROM_TASK,
        ),
        "a subject one match does not take" => (
            format!(r#"{ON_ORDERS} handles: {{ labels: "rush" start: TASK_START_OFFERED }}"#),
            FROM_TASK,
        ),
        other => panic!("the contract names a defect this step cannot build: {other}"),
    };
    world.source = contract(&starts, source);
}

#[when("the shipping release is compiled")]
fn when_compiled(world: &mut TaskHandlesWorld) {
    let (_, set, sources) = compiled(&world.source);
    world.outcome = Some(compile(&CompileInput {
        descriptor_set: &set,
        sources: &sources,
        product: "orders",
        version: "1.2.3",
        commit: "0123456789abcdef0123456789abcdef01234567",
    }));
}

#[then(expr = "the shipping manifest has format {int}")]
fn then_format(world: &mut TaskHandlesWorld, format: u32) {
    let outcome = world.outcome.as_ref().expect("release not compiled");
    let manifest = outcome
        .as_ref()
        .unwrap_or_else(|e| panic!("the release was refused: {e}"));
    let header = read_header(manifest).expect("the manifest reads back");
    assert_eq!(header.format, format);
}

#[then(expr = "the shipping release is refused under rule {string} because {string}")]
fn then_refused(world: &mut TaskHandlesWorld, rule: String, reason: String) {
    let outcome = world.outcome.as_ref().expect("release not compiled");
    let Err(CompileError::Refused(refusals)) = outcome else {
        panic!("the release must be refused: {outcome:?}");
    };
    assert!(
        refusals
            .iter()
            .any(|r| r.rule.as_str() == rule && r.detail.contains(&reason)),
        "no {rule} refusal says `{reason}`: {refusals:?}"
    );
}

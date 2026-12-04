// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_error_violations.feature`: the field
//! violations of a refusal of the widgets server, read from the error and
//! rendered from the platform catalogs.

use api_bones::connect::{ErrorArg, ErrorInfo, VALIDATION_FAILURE_TYPE, ValidationFailureDetail};
use api_bones::i18n::{LocalizeOptions, localize};
use connectrpc::{ErrorCode, ErrorDetail};
use cucumber::{given, then};

use super::{SdkCallWorld, lock, serve};

/// Scripts the widgets server to refuse `id` as invalid, with `details` in order.
async fn refuse(world: &mut SdkCallWorld, id: String, details: Vec<ErrorDetail>) {
    let info = ErrorInfo::from_code("VALIDATION_FAILED");
    lock(&world.shared.refused_widgets).insert(id, (ErrorCode::InvalidArgument, info, details));
    serve(world).await;
}

fn failure(field: String, rule: String) -> ValidationFailureDetail {
    ValidationFailureDetail {
        field,
        rule,
        ..ValidationFailureDetail::default()
    }
}

fn attached(failure: &ValidationFailureDetail) -> ErrorDetail {
    failure
        .to_detail()
        .unwrap_or_else(|error| panic!("the violation attaches: {error}"))
}

/// A detail of the violation type whose one byte is a truncated message.
fn unreadable() -> ErrorDetail {
    ErrorDetail {
        type_url: VALIDATION_FAILURE_TYPE.to_owned(),
        value: Some("Cg".to_owned()),
        debug: None,
    }
}

#[given(
    expr = "the widgets server refuses the widget {string} as invalid for {string} under {string} of {int} and for {string} under {string}"
)]
async fn given_two_violations(
    world: &mut SdkCallWorld,
    id: String,
    field: String,
    rule: String,
    bound: i64,
    other_field: String,
    other_rule: String,
) {
    let first = failure(field, rule.clone())
        .with_arg(rule, ErrorArg::Int64(bound))
        .unwrap_or_else(|error| panic!("the bound is an argument: {error}"));
    let second = failure(other_field, other_rule);
    refuse(world, id, vec![attached(&first), attached(&second)]).await;
}

#[given(
    expr = "the widgets server refuses the widget {string} as invalid with an unreadable violation before one for {string} under {string}"
)]
async fn given_an_unreadable_violation(
    world: &mut SdkCallWorld,
    id: String,
    field: String,
    rule: String,
) {
    let readable = attached(&failure(field, rule));
    refuse(world, id, vec![unreadable(), readable]).await;
}

fn violations(world: &SdkCallWorld) -> &[ValidationFailureDetail] {
    world
        .refusal
        .as_ref()
        .expect("the call was refused")
        .violations()
}

#[then(expr = "the refusal carries {int} violations")]
fn then_carries(world: &mut SdkCallWorld, count: usize) {
    let held = violations(world);
    assert_eq!(held.len(), count, "{held:?}");
}

#[then(
    expr = "violation {int} names the field {string} and the rule {string} with the argument {string} of {int}"
)]
fn then_names_with_argument(
    world: &mut SdkCallWorld,
    position: usize,
    field: String,
    rule: String,
    name: String,
    value: i64,
) {
    let held = &violations(world)[position - 1];
    assert_eq!((&held.field, &held.rule), (&field, &rule));
    assert_eq!(held.args.len(), 1, "{held:?}");
    assert_eq!(held.args.get(&name), Some(&ErrorArg::Int64(value)));
}

#[then(expr = "violation {int} names the field {string} and the rule {string} with no argument")]
fn then_names_without_argument(
    world: &mut SdkCallWorld,
    position: usize,
    field: String,
    rule: String,
) {
    let held = &violations(world)[position - 1];
    assert_eq!((&held.field, &held.rule), (&field, &rule));
    assert!(held.args.is_empty(), "{held:?}");
}

#[then(expr = "the violation of the field {string} renders in {string} as {string}")]
fn then_violation_renders(world: &mut SdkCallWorld, field: String, locale: String, text: String) {
    let held = violations(world)
        .iter()
        .find(|held| held.field == field)
        .unwrap_or_else(|| panic!("no violation of `{field}`"));
    assert_eq!(
        localize(held, &locale, &LocalizeOptions::default()).text,
        text
    );
}

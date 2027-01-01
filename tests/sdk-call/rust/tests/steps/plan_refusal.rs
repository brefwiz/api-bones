// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_plan_refusal.feature`: a refusal of the
//! widgets server for what the organization's plan is short of.

use api_bones::connect::{ErrorArg, ErrorInfo, PlanRequirement, with_error_info};
use connectrpc::{ConnectError, ErrorCode};
use cucumber::{given, then, when};

use super::{SdkCallWorld, base_url, call_env, lock, refusal, serve};

#[given(
    expr = "the widgets server refuses the widget {string} as over the limit of {string} of the product {string} with {int} used of {int} and a Retry-After of {int} seconds"
)]
async fn given_reached_limit(
    world: &mut SdkCallWorld,
    id: String,
    item: String,
    product: String,
    used: u64,
    allowed: u64,
    seconds: u64,
) {
    let requirement = PlanRequirement::limit_reached(product, item, used, allowed);
    let info = ErrorInfo::from_code("PLAN_LIMIT_REACHED");
    lock(&world.shared.refused_widgets).insert(
        id.clone(),
        (requirement.code(), info, vec![requirement.to_detail()]),
    );
    lock(&world.shared.refused_waits).insert(id, seconds);
    serve(world).await;
}

#[given(
    expr = "the widgets server refuses the widget {string} with a plan requirement of an unknown kind and a Retry-After of {int} seconds"
)]
async fn given_unknown_kind(world: &mut SdkCallWorld, id: String, seconds: u64) {
    let mut detail = PlanRequirement::not_included("scheduling", "seats").to_detail();
    // Field 3, the kind, holding 7.
    detail.value = Some("GAc".to_owned());
    let info = ErrorInfo::from_code("PLAN_LIMIT_REACHED");
    lock(&world.shared.refused_widgets).insert(
        id.clone(),
        (ErrorCode::ResourceExhausted, info, vec![detail]),
    );
    lock(&world.shared.refused_waits).insert(id, seconds);
    serve(world).await;
}

#[given(
    expr = "the widgets server refuses the widget {string} as over a limit, also naming {string} of {string} with {int} missing units"
)]
async fn given_two_infos(
    world: &mut SdkCallWorld,
    id: String,
    code: String,
    emitter: String,
    missing: i64,
) {
    let requirement = PlanRequirement::limit_reached("scheduling", "seats", 5, 5);
    let mut further = ErrorInfo::from_code(code);
    further.emitter = emitter;
    further
        .args
        .insert("missing_units".to_owned(), ErrorArg::Int64(missing));
    let mut details = vec![requirement.to_detail()];
    details.extend(
        with_error_info(ConnectError::new(requirement.code(), "further"), &further).details,
    );
    let info = ErrorInfo::from_code("PLAN_LIMIT_REACHED");
    lock(&world.shared.refused_widgets).insert(id, (requirement.code(), info, details));
    serve(world).await;
}

/// The widgets client of the lane: the real one, or the one the lane's wrapper
/// answers.
fn lane_widgets_client(world: &SdkCallWorld) -> api_bones_test_service_l2::WidgetsClientProxy {
    api_bones_test_service_l2::WidgetsClientProxy::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI")
}

#[when(expr = "the caller gets the widget {string} from the widgets client")]
async fn when_get_from_client(world: &mut SdkCallWorld, id: String) {
    let client = lane_widgets_client(world);
    match client.get_widget(id).await {
        Ok(widget) => world.widget = Some(widget),
        Err(error) => world.refusal = Some(error),
    }
}

#[then(expr = "the refusal carries {int} error infos")]
fn then_info_count(world: &mut SdkCallWorld, count: usize) {
    let error = refusal(world);
    assert_eq!(error.error_infos().len(), count, "refused with {error:?}");
}

#[then(expr = "error info {int} of the refusal is {string} of no emitter with no argument")]
fn then_bare_info(world: &mut SdkCallWorld, position: usize, code: String) {
    assert_eq!(
        refusal(world).error_infos().get(position - 1),
        Some(&ErrorInfo::from_code(code))
    );
}

#[then(expr = "error info {int} of the refusal is {string} of {string} with {int} as {string}")]
fn then_info(
    world: &mut SdkCallWorld,
    position: usize,
    code: String,
    emitter: String,
    value: i64,
    name: String,
) {
    let mut expected = ErrorInfo::from_code(code);
    expected.emitter = emitter;
    expected.args.insert(name, ErrorArg::Int64(value));
    assert_eq!(
        refusal(world).error_infos().get(position - 1),
        Some(&expected)
    );
}

#[then("the refusal names no plan requirement and no wait")]
fn then_names_nothing(world: &mut SdkCallWorld) {
    let error = refusal(world);
    assert_eq!(error.plan_requirement(), None, "refused with {error:?}");
    assert_eq!(error.retry_after(), None, "refused with {error:?}");
}

#[then("the refusal may not be retried")]
fn then_not_retried(world: &mut SdkCallWorld) {
    let error = refusal(world);
    assert!(!error.retryable(), "refused with {error:?}");
}

#[then(
    expr = "the refusal names the reached limit of {string} of the product {string} with {int} used of {int}"
)]
fn then_names_reached_limit(
    world: &mut SdkCallWorld,
    item: String,
    product: String,
    used: u64,
    allowed: u64,
) {
    assert_eq!(
        refusal(world).plan_requirement(),
        Some(&PlanRequirement::limit_reached(
            product, item, used, allowed
        ))
    );
}

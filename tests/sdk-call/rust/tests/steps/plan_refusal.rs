// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_plan_refusal.feature`: a refusal of the
//! widgets server for what the organization's plan is short of.

use api_bones::connect::{ErrorInfo, PlanRequirement};
use connectrpc::ErrorCode;
use cucumber::{given, then};

use super::{SdkCallWorld, lock, refusal, serve};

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

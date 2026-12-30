// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_plan_requirement.feature`.
//!
//! A real connectrpc server on loopback refuses the call with the shipped
//! `PlanRequirement::refusal`, and the generated client, over the shipped
//! transport, reads the refusal off the wire.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use api_bones::connect::{
    ErrorInfo, PLAN_REQUIREMENT_TYPE, PlanRequirement, PlanRequirementKind, ThrottleRetryTransport,
    plan_requirement_of,
};
use api_bones_contract_rust::{
    GetWidgetRequest, GetWidgetResponse, WidgetsService, WidgetsServiceClient, WidgetsServiceExt,
};
use api_bones_transport::HttpTransport;
use connectrpc::client::ClientConfig;
use connectrpc::{
    ConnectError, ErrorCode, ErrorDetail, RequestContext, Router, ServiceRequest, ServiceResult,
};
use cucumber::{given, then, when};
use http::header::RETRY_AFTER;
use http::{HeaderMap, HeaderValue};

use super::support::{serve_loopback, unserved_widget_methods};
use crate::world::PlanRequirementWorld;

/// A service that refuses every call with `refusal`, counting the calls.
#[derive(Clone)]
struct Refuser {
    refusal: ConnectError,
    calls: Arc<AtomicUsize>,
}

impl WidgetsService for Refuser {
    async fn get_widget<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetWidgetRequest>,
    ) -> ServiceResult<impl connectrpc::Encodable<GetWidgetResponse> + Send + use<'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        ServiceResult::<GetWidgetResponse>::Err(self.refusal.clone())
    }

    unserved_widget_methods!(@method batch_get_widgets, BatchGetWidgetsRequest, BatchGetWidgetsResponse, "unserved");
    unserved_widget_methods!("unserved");
}

fn amount(text: &str) -> Option<u64> {
    (text != "none").then(|| text.parse().expect("an amount"))
}

fn requirement(
    kind: &str,
    item: String,
    product: String,
    used: &str,
    allowed: &str,
) -> PlanRequirement {
    PlanRequirement {
        product_code: product,
        item,
        kind: match kind {
            "not_included" => PlanRequirementKind::NotIncluded,
            "limit_reached" => PlanRequirementKind::LimitReached,
            other => panic!("unknown kind {other}"),
        },
        used: amount(used),
        allowed: amount(allowed),
    }
}

#[given(
    regex = r#"^a refusal "([^"]*)" saying "([^"]*)" for item "([^"]*)" of product "([^"]*)" with "([^"]*)" used of "([^"]*)"$"#
)]
fn given_refusal(
    world: &mut PlanRequirementWorld,
    code: String,
    kind: String,
    item: String,
    product: String,
    used: String,
    allowed: String,
) {
    let requirement = requirement(&kind, item, product, &used, &allowed);
    let refusal = requirement
        .refusal("the plan lacks it", &ErrorInfo::from_code("PLAN_REFUSED"))
        .expect("no arguments to break a bound");
    let expected = match code.as_str() {
        "failed_precondition" => ErrorCode::FailedPrecondition,
        "resource_exhausted" => ErrorCode::ResourceExhausted,
        other => panic!("unknown code {other}"),
    };
    assert_eq!(refusal.code, expected);
    world.refusal = Some(refusal);
}

#[given(r#"a refusal "resource_exhausted" carrying a requirement of an unknown kind"#)]
fn given_unknown_kind(world: &mut PlanRequirementWorld) {
    let detail = ErrorDetail {
        type_url: PLAN_REQUIREMENT_TYPE.into(),
        // Field 3, the kind, set to 7.
        value: Some("GAc".into()),
        debug: None,
    };
    world.refusal = Some(
        ConnectError::new(ErrorCode::ResourceExhausted, "the plan lacks it").with_detail(detail),
    );
}

#[given("the refusal names a wait of 1 second")]
fn given_wait(world: &mut PlanRequirementWorld) {
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static("1"));
    let refusal = world.refusal.take().expect("a refusal");
    world.refusal = Some(refusal.with_headers(headers));
}

#[when("the refused call is made")]
async fn when_called(world: &mut PlanRequirementWorld) {
    let refuser = Refuser {
        refusal: world.refusal.clone().expect("a refusal"),
        calls: Arc::clone(&world.calls),
    };
    let router = WidgetsServiceExt::register(Arc::new(refuser), Router::new());
    let (server, address) = serve_loopback(router).await;
    world.server = Some(server);
    let config = ClientConfig::new(format!("http://{address}").parse().expect("a loopback uri"));
    let client =
        WidgetsServiceClient::new(ThrottleRetryTransport::new(HttpTransport::h2c()), config);
    world.failure = client
        .get_widget(GetWidgetRequest {
            id: "w".into(),
            ..Default::default()
        })
        .await
        .err();
}

#[then(
    regex = r#"^the requirement read is "([^"]*)" for item "([^"]*)" of product "([^"]*)" with "([^"]*)" used of "([^"]*)"$"#
)]
fn then_read(
    world: &mut PlanRequirementWorld,
    kind: String,
    item: String,
    product: String,
    used: String,
    allowed: String,
) {
    let failure = world.failure.as_ref().expect("the call was refused");
    let read = plan_requirement_of(failure);
    assert_eq!(
        read,
        Some(requirement(&kind, item, product, &used, &allowed))
    );
}

#[then("no requirement is read")]
fn then_none(world: &mut PlanRequirementWorld) {
    let failure = world.failure.as_ref().expect("the call was refused");
    let read = plan_requirement_of(failure);
    assert_eq!(read, None);
}

#[then(regex = r"^the service was called (\d+) time$")]
fn then_calls(world: &mut PlanRequirementWorld, expected: usize) {
    assert_eq!(world.calls.load(Ordering::SeqCst), expected);
}

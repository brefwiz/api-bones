// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_typed_errors.feature`: the arguments of a
//! refusal of the widgets server, read through the typed readers of the test
//! service's Layer 2 crate, of its own error enum and of its contract's.

use std::time::{Duration, SystemTime};

use api_bones::connect::ErrorInfo;
use api_bones_sdk::Error;
use api_bones_test_service_l2::{
    StockErrorCode, StockErrorOverloadedArgs, StockErrorShortArgs, WidgetErrorCode,
    WidgetErrorWidgetEmbargoedArgs, WidgetErrorWidgetLockedArgs,
};
use connectrpc::ErrorCode;
use cucumber::{given, then, when};

use super::{L2Widget, SdkCallWorld, base_url, call_env, lock, serve};

fn widgets(world: &SdkCallWorld) -> api_bones_test_service_l2::WidgetsClient {
    api_bones_test_service_l2::WidgetsClient::new(&base_url(world), call_env(world))
        .unwrap_or_else(|error| panic!("the widgets client opens: {error}"))
}

/// Scripts the widgets server to refuse `id` with `info`.
async fn refuse_stock(world: &mut SdkCallWorld, id: String, info: ErrorInfo) {
    lock(&world.shared.refused_widgets).insert(id, (ErrorCode::Aborted, info, Vec::new()));
    serve(world).await;
}

#[given(
    expr = "the widgets server refuses the widget {string} as {string} from the emitter {string} missing {int} units"
)]
async fn given_short(
    world: &mut SdkCallWorld,
    id: String,
    code: String,
    emitter: String,
    units: i64,
) {
    let info = ErrorInfo {
        emitter,
        ..ErrorInfo::from_code(code)
    }
    .with_arg("missing_units", units)
    .unwrap_or_else(|error| panic!("the units are an argument: {error}"));
    refuse_stock(world, id, info).await;
}

#[given(
    expr = "the widgets server refuses the widget {string} as {string} from the emitter {string} over by {float} kilos"
)]
async fn given_overloaded(
    world: &mut SdkCallWorld,
    id: String,
    code: String,
    emitter: String,
    kilos: f64,
) {
    let info = ErrorInfo {
        emitter,
        ..ErrorInfo::from_code(code)
    }
    .with_arg("excess_kilos", kilos)
    .unwrap_or_else(|error| panic!("the kilos are an argument: {error}"));
    refuse_stock(world, id, info).await;
}

#[when(expr = "the caller asks for the widget {string} to read the refusal's arguments")]
async fn when_asks(world: &mut SdkCallWorld, id: String) {
    let client = widgets(world);
    world.typed_answer = Some(client.get_widget(id).await);
}

fn typed_refusal(answer: Option<&Result<L2Widget, Error>>) -> &Error {
    answer
        .expect("the caller asked for a widget")
        .as_ref()
        .expect_err("the call was refused")
}

#[then(expr = "the locked arguments read the holder {string}")]
fn then_holder(world: &mut SdkCallWorld, holder: String) {
    let expected = Some(WidgetErrorWidgetLockedArgs { holder });
    assert_eq!(
        WidgetErrorWidgetLockedArgs::read(typed_refusal(world.typed_answer.as_ref())),
        expected
    );
}

#[then(expr = "the embargoed arguments read the instant {int} seconds after the epoch")]
fn then_instant(world: &mut SdkCallWorld, seconds: u64) {
    let until = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
    let expected = Some(WidgetErrorWidgetEmbargoedArgs { until });
    assert_eq!(
        WidgetErrorWidgetEmbargoedArgs::read(typed_refusal(world.typed_answer.as_ref())),
        expected
    );
}

#[then(expr = "the refusal {string} reads no typed arguments")]
fn then_none(world: &mut SdkCallWorld, code: String) {
    let expected = (code, None, None);
    assert_eq!(
        (
            typed_refusal(world.typed_answer.as_ref()).code.to_string(),
            WidgetErrorWidgetLockedArgs::read(typed_refusal(world.typed_answer.as_ref())),
            WidgetErrorWidgetEmbargoedArgs::read(typed_refusal(world.typed_answer.as_ref())),
        ),
        expected
    );
}

#[then(expr = "the short arguments read {int} missing units")]
fn then_short(world: &mut SdkCallWorld, missing_units: i64) {
    let expected = Some(StockErrorShortArgs { missing_units });
    assert_eq!(
        StockErrorShortArgs::read(typed_refusal(world.typed_answer.as_ref())),
        expected
    );
}

#[then(expr = "the overloaded arguments read {float} excess kilos")]
fn then_overloaded(world: &mut SdkCallWorld, excess_kilos: f64) {
    let expected = Some(StockErrorOverloadedArgs { excess_kilos });
    assert_eq!(
        StockErrorOverloadedArgs::read(typed_refusal(world.typed_answer.as_ref())),
        expected
    );
}

#[then(expr = "the refusal {string} reads no stock arguments")]
fn then_no_stock(world: &mut SdkCallWorld, code: String) {
    let expected = (code, None, None);
    assert_eq!(
        (
            typed_refusal(world.typed_answer.as_ref()).code.to_string(),
            StockErrorShortArgs::read(typed_refusal(world.typed_answer.as_ref())),
            StockErrorOverloadedArgs::read(typed_refusal(world.typed_answer.as_ref())),
        ),
        expected
    );
}

#[then(expr = "the refusal reads the widget code {string}")]
fn then_widget_code(world: &mut SdkCallWorld, code: String) {
    let refusal = typed_refusal(world.typed_answer.as_ref());
    assert_eq!(refusal.code.to_string(), code);
    assert_eq!(
        WidgetErrorCode::of(refusal),
        Some(WidgetErrorCode::WidgetLocked)
    );
}

#[then("the refusal reads no widget code")]
fn then_no_widget_code(world: &mut SdkCallWorld) {
    let refusal = typed_refusal(world.typed_answer.as_ref());
    assert_eq!(WidgetErrorCode::of(refusal), None);
}

#[then(expr = "the refusal reads the stock code {string}")]
fn then_stock_code(world: &mut SdkCallWorld, code: String) {
    let refusal = typed_refusal(world.typed_answer.as_ref());
    assert_eq!(refusal.code.to_string(), code);
    assert_eq!(StockErrorCode::of(refusal), Some(StockErrorCode::Short));
}

#[then("the refusal reads no stock code")]
fn then_no_stock_code(world: &mut SdkCallWorld) {
    let refusal = typed_refusal(world.typed_answer.as_ref());
    assert_eq!(StockErrorCode::of(refusal), None);
}

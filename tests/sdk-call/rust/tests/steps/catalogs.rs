// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_error_catalogs.feature`: a refusal of the
//! widgets server rendered through the formatter of the test service's Layer 2
//! crate, from the catalogs the crate registered.

use api_bones::connect::{ErrorInfo, parse_rfc3339};
use api_bones_sdk::__private::{decode_strict, encode_call_error};
use api_bones_sdk::Error;
use api_bones_sdk_testkit::wire::boundary::{FormatResult, format_result::Outcome};
use api_bones_test_service_l2::{ERROR_CATALOGS, format_error};
use connectrpc::ErrorCode;
use cucumber::{given, then};

use super::{SdkCallWorld, lock, serve};

/// The emitter of the test service's own catalogs.
const EMITTER: &str = "api-bones-test-service";

/// Scripts the widgets server to refuse `id` with the service code `code`,
/// carrying the arguments `with_args` puts on it.
async fn refuse(
    world: &mut SdkCallWorld,
    id: String,
    code: String,
    with_args: impl FnOnce(ErrorInfo) -> ErrorInfo,
) {
    let connect = match code.as_str() {
        "WIDGET_EMBARGOED" => ErrorCode::FailedPrecondition,
        _ => ErrorCode::Aborted,
    };
    let info = ErrorInfo {
        emitter: EMITTER.to_owned(),
        ..ErrorInfo::from_code(code)
    };
    lock(&world.shared.refused_widgets).insert(id, (connect, with_args(info), Vec::new()));
    serve(world).await;
}

#[given(expr = "the widgets server refuses the widget {string} as {string}")]
async fn given_refused(world: &mut SdkCallWorld, id: String, code: String) {
    refuse(world, id, code, |info| info).await;
}

#[given(
    expr = "the widgets server refuses the widget {string} as {string} with the holder {string}"
)]
async fn given_refused_with_holder(
    world: &mut SdkCallWorld,
    id: String,
    code: String,
    holder: String,
) {
    refuse(world, id, code, |info| {
        info.with_arg("holder", holder)
            .unwrap_or_else(|error| panic!("the holder is an argument: {error}"))
    })
    .await;
}

#[given(expr = "the widgets server refuses the widget {string} as {string} until {string}")]
async fn given_refused_until(world: &mut SdkCallWorld, id: String, code: String, until: String) {
    let until = parse_rfc3339(&until, "until")
        .unwrap_or_else(|error| panic!("the instant is RFC 3339: {error}"));
    refuse(world, id, code, |info| {
        info.with_arg("until", until)
            .unwrap_or_else(|error| panic!("the instant is an argument: {error}"))
    })
    .await;
}

/// The text and the hint `error` renders as in `locale`, and in `time_zone`
/// when one is named.
pub(super) fn rendered(
    error: &Error,
    locale: &str,
    time_zone: Option<&str>,
) -> (String, Option<String>) {
    let bytes = format_error(
        encode_call_error(error),
        locale.to_owned(),
        time_zone.map(str::to_owned),
    );
    let result: FormatResult = decode_strict(&bytes).expect("the formatter answers a FormatResult");
    match result.outcome {
        Some(Outcome::Formatted(formatted)) => (formatted.text.clone(), formatted.hint.clone()),
        other => panic!("the formatter refused: {other:?}"),
    }
}

/// The title the fixture catalog holds for `code` in `locale`, with the
/// holder in place of its placeholder.
fn catalog_title(locale: &str, code: &str, holder: &str) -> String {
    let (_, _, json) = ERROR_CATALOGS
        .iter()
        .find(|(emitter, row, _)| *emitter == EMITTER && *row == locale)
        .unwrap_or_else(|| panic!("the fixture catalog holds no locale `{locale}`"));
    let catalog: serde_json::Value = serde_json::from_str(json).expect("the catalog is JSON");
    catalog[format!("{EMITTER}.errors.{code}.title")]
        .as_str()
        .unwrap_or_else(|| panic!("the `{locale}` catalog holds no title of `{code}`"))
        .replace("''", "'")
        .replace("{holder}", holder)
}

#[then(
    expr = "the call is refused with the code {string} from the emitter {string} with the platform code {string} and the Connect code {string}"
)]
fn then_refused_by(
    world: &mut SdkCallWorld,
    code: String,
    emitter: String,
    platform: String,
    connect: String,
) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert_eq!(error.code, code, "refused with {error:?}");
    assert_eq!(error.emitter, emitter, "refused with {error:?}");
    assert_eq!(error.platform, platform, "refused with {error:?}");
    assert_eq!(
        error.connect_code.as_wire(),
        connect,
        "refused with {error:?}"
    );
}

#[then(expr = "the refusal renders in {string} as {string} with the hint {string}")]
fn then_renders_with_hint(world: &mut SdkCallWorld, locale: String, text: String, hint: String) {
    assert_eq!(
        rendered(
            world.refusal.as_ref().expect("the call was refused"),
            &locale,
            None
        ),
        (text, Some(hint))
    );
}

#[then(expr = "the refusal renders in {string} as {string} with no hint")]
fn then_renders_without_hint(world: &mut SdkCallWorld, locale: String, text: String) {
    assert_eq!(
        rendered(
            world.refusal.as_ref().expect("the call was refused"),
            &locale,
            None
        ),
        (text, None)
    );
}

#[then(expr = "the refusal renders in {string} in the time zone {string} as {string} with no hint")]
fn then_renders_in_zone(world: &mut SdkCallWorld, locale: String, zone: String, text: String) {
    assert_eq!(
        rendered(
            world.refusal.as_ref().expect("the call was refused"),
            &locale,
            Some(&zone)
        ),
        (text, None)
    );
}

#[then(
    expr = "the refusal renders in {string} as the catalog title of {string} with the holder {string}"
)]
fn then_renders_catalog_title(
    world: &mut SdkCallWorld,
    locale: String,
    code: String,
    holder: String,
) {
    assert_eq!(
        rendered(
            world.refusal.as_ref().expect("the call was refused"),
            &locale,
            None
        )
        .0,
        catalog_title(&locale, &code, &holder)
    );
}

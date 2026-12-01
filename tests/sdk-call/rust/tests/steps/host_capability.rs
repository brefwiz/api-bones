// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_host_capability.feature`: an export that
//! keeps a value across calls is refused before anything is sent when the
//! host supplies no store. The lane's call environment carries none.

use api_bones_sdk::Arg;
use api_bones_test_service_l2::WidgetsClient;
use cucumber::{given, then, when};

use super::catalogs::rendered;
use super::{SdkCallWorld, base_url, call_env, given_anonymous};

#[given("the caller is anonymous on a host with no store")]
fn given_anonymous_without_store(world: &mut SdkCallWorld) {
    given_anonymous(world);
}

#[when(expr = "the caller remembers the widget {string} through the SDK")]
async fn when_remembers(world: &mut SdkCallWorld, id: String) {
    let client = WidgetsClient::new(&base_url(world), call_env(world))
        .expect("the lane's server address is a URI");
    world.refusal = client.remember_widget(id).await.err();
}

#[then(expr = "the refusal names the capability {string}")]
fn then_names_capability(world: &mut SdkCallWorld, capability: String) {
    let error = world.refusal.as_ref().expect("the call was refused");
    assert!(
        matches!(error.args.get("capability"), Some(Arg::String(named)) if *named == capability),
        "refused with {error:?}"
    );
}

#[then(expr = "the refusal renders as {string} in {string} and as {string} in {string}")]
fn then_renders_in_two(
    world: &mut SdkCallWorld,
    first: String,
    first_locale: String,
    second: String,
    second_locale: String,
) {
    assert_eq!(
        rendered(
            world.refusal.as_ref().expect("the call was refused"),
            &first_locale,
            None
        )
        .0,
        first
    );
    assert_eq!(
        rendered(
            world.refusal.as_ref().expect("the call was refused"),
            &second_locale,
            None
        )
        .0,
        second
    );
}

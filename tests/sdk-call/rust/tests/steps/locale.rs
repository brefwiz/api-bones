// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The locale the caller's session names, as the server sees it.

use std::sync::Arc;

use api_bones_test_service_l2::WidgetsClient;
use cucumber::{given, then, when};

use super::{SdkCallWorld, base_url, call_env, get_widget_through, lock};

#[given(expr = "the session names the locale {string}")]
#[given(expr = "the viewer has switched to the locale {string}")]
fn names(world: &mut SdkCallWorld, locale: String) {
    *lock(&world.shared.locale) = Some(locale);
}

#[given("the session has stopped naming a locale")]
fn stops_naming(world: &mut SdkCallWorld) {
    *lock(&world.shared.locale) = None;
}

#[given(expr = "a client over a session naming the locale {string} got the widget {string}")]
async fn other_session_got(world: &mut SdkCallWorld, locale: String, id: String) {
    let env = call_env(world).with_locale(move || Some(locale.clone()));
    let client =
        WidgetsClient::new(&base_url(world), env).expect("the lane's server address is a URI");
    get_widget_through(world, &client, id).await;
    assert!(world.refusal.is_none(), "{:?}", world.refusal);
}

#[when("the caller gets a widget from the public lane")]
async fn public_read(world: &mut SdkCallWorld) {
    let shared = Arc::clone(&world.shared);
    let address = api_bones_sdk_call_fixture::public_lane::serve(move |head| {
        *lock(&shared.public_head) = Some(head);
    })
    .await
    .expect("the public lane binds");
    let client = WidgetsClient::new(&format!("http://{address}/public"), call_env(world))
        .expect("the public lane address is a URI");
    match client.get_widget("w1".to_owned()).await {
        Ok(widget) => world.widget = Some(widget),
        Err(error) => world.refusal = Some(error),
    }
}

fn languages(world: &SdkCallWorld) -> Vec<Option<String>> {
    world
        .seen()
        .into_iter()
        .map(|seen| seen.accept_language)
        .collect()
}

#[then(expr = "the last request the server saw asked for the language {string}")]
fn last_asked(world: &mut SdkCallWorld, language: String) {
    assert_eq!(languages(world).pop(), Some(Some(language)));
}

#[then("the last request the server saw set no language")]
fn last_set_none(world: &mut SdkCallWorld) {
    assert_eq!(languages(world).pop(), Some(None));
}

#[then(expr = "the requests the server saw asked for the languages {string}")]
fn all_asked(world: &mut SdkCallWorld, expected: String) {
    let asked: Vec<String> = languages(world)
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect();
    assert_eq!(asked.join(","), expected);
}

#[then(expr = "the public lane was asked for the language {string} without credentials")]
fn public_asked(world: &mut SdkCallWorld, language: String) {
    assert!(world.refusal.is_none(), "{:?}", world.refusal);
    let head = lock(&world.shared.public_head)
        .clone()
        .expect("the public lane received a request");
    assert!(head.contains(" /public/"), "{head}");
    assert!(
        head.contains(&format!("\r\naccept-language: {language}\r\n")),
        "{head}"
    );
    assert!(!head.contains("\r\nauthorization:"), "{head}");
    assert!(!head.contains("\r\ncookie:"), "{head}");
}

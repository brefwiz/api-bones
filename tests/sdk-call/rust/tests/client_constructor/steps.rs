// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../features/sdk_client_constructor.feature`. Every call goes
//! through the lane proxy: with no lane it is the real client, with one the
//! wasm wrapper's.

use api_bones_sdk::Error;
use api_bones_test_service_l2::{DeskClientProxy, LobbyClientProxy};
use brefwiz_cucumber_steps::Refusals;
use cucumber::{World, given, then, when};
use serde_json::Value;

use crate::jar::{JarServer, env_over_a_jar};

/// What one scenario holds: the lobby, the desk opened over it and what each
/// answered.
#[derive(Default, World)]
pub struct DeskWorld {
    jar: JarServer,
    lobby: Option<LobbyClientProxy>,
    desk: Option<DeskClientProxy>,
    entered: Option<String>,
    in_hand: Option<Result<String, Error>>,
    refusals: Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(DeskWorld, refusals);

impl std::fmt::Debug for DeskWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeskWorld")
            .field("jar", &self.jar)
            .finish_non_exhaustive()
    }
}

/// The origin of the server at `base_url`.
fn origin_of(base_url: &str) -> String {
    let uri: http::Uri = base_url.parse().expect("the address is a URI");
    format!(
        "{}://{}",
        uri.scheme_str().expect("a scheme"),
        uri.authority().expect("an authority")
    )
}

#[given("the caller holds a lobby of the SDK over a cookie jar of their own")]
async fn holds_a_lobby(world: &mut DeskWorld) {
    let base_url = world.jar.base_url().await;
    let env = env_over_a_jar(&origin_of(&base_url));
    world.lobby = Some(LobbyClientProxy::new(&base_url, env).expect("the client opens"));
}

#[given("the caller has entered the lobby through the SDK")]
async fn has_entered_the_lobby(world: &mut DeskWorld) {
    let lobby = world.lobby.as_ref().expect("a lobby");
    world.entered = Some(lobby.enter().await.expect("a session"));
}

#[given("the caller has opened a desk over the lobby through the SDK")]
fn has_opened_a_desk(world: &mut DeskWorld) {
    let lobby = world.lobby.as_ref().expect("a lobby");
    world.desk = Some(DeskClientProxy::over_lobby(lobby));
}

#[given("the caller has dropped the lobby the desk was opened over")]
fn has_dropped_the_lobby(world: &mut DeskWorld) {
    world.lobby = None;
}

#[when("the caller asks the desk for the session in hand through the SDK")]
async fn asks_the_desk(world: &mut DeskWorld) {
    let desk = world.desk.as_ref().expect("a desk");
    world.in_hand = Some(desk.session_in_hand().await);
}

#[then("the desk answers the session the lobby entered")]
fn answers_the_entered_session(world: &mut DeskWorld) {
    let entered = world.entered.as_ref().expect("the lobby entered a session");
    let answered = world.in_hand.as_ref().expect("the desk answered");
    assert_eq!(answered.as_ref().expect("a session"), entered);
}

#[then("the desk answers no session")]
fn answers_no_session(world: &mut DeskWorld) {
    let answered = world.in_hand.as_ref().expect("the desk answered");
    assert_eq!(answered.as_ref().expect("an answer"), "");
}

#[then("the server saw the last request carry the cookie of the session the lobby entered")]
async fn saw_the_cookie(world: &mut DeskWorld) {
    let entered = world.entered.clone().expect("the lobby entered a session");
    let seen = world.jar.seen().await;
    let last = seen.last().expect("the server saw a request");
    assert_eq!(
        last["cookie"],
        Value::String(format!("bw_session={entered}"))
    );
}

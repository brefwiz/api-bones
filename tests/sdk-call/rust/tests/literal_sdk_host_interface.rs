// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_host_interface.feature` through the literal Rust
//! steps: an export of the test service's widgets client asks claims the steps
//! implement. Nothing is sent, so no server runs.

use std::sync::Mutex;

use api_bones_sdk::call::CallEnv;
use api_bones_test_service_l2::{WidgetClaims, WidgetsClient};
use brefwiz_cucumber_steps::TwoPass;
use cucumber::{World, given, then, when};

/// Claims that give one answer and keep what they were asked.
#[derive(Debug)]
struct Claims {
    answer: bool,
    asked: Mutex<Vec<(String, i64)>>,
}

impl WidgetClaims for Claims {
    fn claim(&self, widget_id: &str, at_unix: i64) -> bool {
        self.asked
            .lock()
            .expect("no claim panicked")
            .push((widget_id.to_owned(), at_unix));
        self.answer
    }
}

#[derive(Debug, Default, World)]
struct ClaimWorld {
    claims: Option<Claims>,
    claimed: Option<bool>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(ClaimWorld, refusals);

impl ClaimWorld {
    fn claims(&self) -> &Claims {
        self.claims
            .as_ref()
            .expect("the caller keeps widget claims")
    }
}

#[given(expr = "the caller keeps widget claims that answer {word}")]
fn keeps_claims(world: &mut ClaimWorld, answer: String) {
    world.claims = Some(Claims {
        answer: answer.parse().expect("`true` or `false`"),
        asked: Mutex::default(),
    });
}

#[when(expr = "the caller claims the widget {string} through the SDK")]
fn claims_the_widget(world: &mut ClaimWorld, id: String) {
    let widgets = WidgetsClient::new("http://localhost:8080", CallEnv::anonymous())
        .expect("the client opens");
    let claimed = widgets.claim_widget(world.claims(), id).expect("an answer");
    world.claimed = Some(claimed);
}

#[then("the widget is claimed")]
fn is_claimed(world: &mut ClaimWorld) {
    assert_eq!(world.claimed, Some(true));
}

#[then("the widget is not claimed")]
fn is_not_claimed(world: &mut ClaimWorld) {
    assert_eq!(world.claimed, Some(false));
}

#[then(expr = "the claims were asked once, about the widget {string} at {int}")]
fn asked_once(world: &mut ClaimWorld, id: String, at_unix: i64) {
    let asked = world.claims().asked.lock().expect("no claim panicked");
    assert_eq!(*asked, [(id, at_unix)]);
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_host_interface.feature"
    );
    TwoPass {
        skip_tags: vec![],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<ClaimWorld>(features)
    .await;
}

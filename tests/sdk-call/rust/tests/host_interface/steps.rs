// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The literal Rust steps of `../features/sdk_host_interface.feature`: an
//! export of the test service's widgets client asks claims the steps
//! implement, and a watch retains labels they implement. Nothing is sent, so no
//! server runs. The calls go through the lane proxies; with no lane a proxy is
//! the real client.

use std::collections::hash_map::RandomState;
use std::error::Error as _;
use std::hash::{BuildHasher as _, Hasher as _};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones_sdk::call::CallEnv;
use api_bones_sdk::{
    Error, HostBytes, HostMessage, HostUnavailable, SpanEnd, SpanSink, SpanStart, SpanStarted,
    Tracer,
};
use api_bones_test_service_l2::{
    LabelWatchProxy, Widget, WidgetClaims, WidgetLabels, WidgetsClientProxy,
};
use brefwiz_cucumber_steps::{assert_refused_with, record_refusal};
use cucumber::{World, given, then, when};

/// The secret the process that only unclaims (`src/bin/unclaim_probe.rs`)
/// holds, so that everything that process writes can be read.
const UNCLAIM_PROBE: &str = "API_BONES_UNCLAIM_PROBE";

/// Claims that give one answer and keep what they were asked.
#[derive(Debug)]
struct Claims {
    answer: bool,
    /// What an unclaim answers; the error is the secret it fails with.
    released: Result<bool, String>,
    asked: Mutex<Vec<(String, i64)>>,
    unasked: Mutex<Vec<String>>,
}

impl Claims {
    fn new(answer: bool, released: Result<bool, String>) -> Self {
        Self {
            answer,
            released,
            asked: Mutex::default(),
            unasked: Mutex::default(),
        }
    }
}

impl WidgetClaims for Claims {
    fn claim(&self, widget_id: &str, at_unix: i64) -> bool {
        self.asked
            .lock()
            .expect("no claim panicked")
            .push((widget_id.to_owned(), at_unix));
        self.answer
    }

    fn unclaim(&self, widget_id: &str) -> Result<bool, HostUnavailable> {
        self.unasked
            .lock()
            .expect("no claim panicked")
            .push(widget_id.to_owned());
        self.released.clone().map_err(|_secret| HostUnavailable)
    }
}

/// Every span the core reported, as text.
#[derive(Debug, Default)]
struct Reported(Mutex<Vec<String>>);

impl SpanSink for Reported {
    fn start(&self, span: &SpanStart) -> SpanStarted {
        self.0
            .lock()
            .expect("no report panicked")
            .push(format!("{span:?}"));
        SpanStarted {
            traceparent: String::new(),
            recording: true,
        }
    }

    fn end(&self, span: &SpanEnd) {
        self.0
            .lock()
            .expect("no report panicked")
            .push(format!("{span:?}"));
    }
}

/// How labels answer.
#[derive(Debug, Clone)]
enum LabelAnswer {
    AtOnce(String),
    Later(String),
    Cannot,
    Pending,
}

/// Labels that answer as they are set to and keep what they were asked.
#[derive(Debug)]
struct Labels {
    answer: Arc<Mutex<LabelAnswer>>,
    asked: Mutex<Vec<String>>,
}

impl WidgetLabels for Labels {
    fn label(&self, widget_id: &str) -> HostBytes<'_> {
        self.asked
            .lock()
            .expect("no label panicked")
            .push(widget_id.to_owned());
        let answer = self.answer.lock().expect("no label panicked").clone();
        Box::pin(async move { given_by(answer).await.map(String::into_bytes) })
    }

    fn card(&self, widget_id: &str) -> HostMessage<'_, Widget> {
        let id = widget_id.to_owned();
        self.asked
            .lock()
            .expect("no label panicked")
            .push(id.clone());
        let answer = self.answer.lock().expect("no label panicked").clone();
        Box::pin(async move {
            given_by(answer).await.map(|name| Widget {
                id,
                name,
                ..Default::default()
            })
        })
    }
}

/// What labels set to `answer` give, asked once.
async fn given_by(answer: LabelAnswer) -> Result<String, HostUnavailable> {
    match answer {
        LabelAnswer::AtOnce(label) => Ok(label),
        LabelAnswer::Later(label) => {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Ok(label)
        }
        LabelAnswer::Cannot => Err(HostUnavailable),
        LabelAnswer::Pending => std::future::pending().await,
    }
}

/// The watch the SDK answered over the labels of one scenario.
struct Watched {
    labels: Arc<Labels>,
    watch: LabelWatchProxy,
}

impl std::fmt::Debug for Watched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watched")
            .field("labels", &self.labels)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default, World)]
pub(crate) struct ClaimWorld {
    watched: Option<Watched>,
    /// What the watched labels answer with, shared with the labels so that a
    /// step changes it without touching the watch.
    label_answer: Option<Arc<Mutex<LabelAnswer>>>,
    /// What the last read of the label answered.
    read: Option<Vec<u8>>,
    /// What the last read of the card answered.
    widget_read: Option<Widget>,
    claims: Option<Claims>,
    claimed: Option<bool>,
    released: Option<bool>,
    refused: Option<Error>,
    spans: Arc<Reported>,
    /// Refusals recorded by attempt steps and not yet asserted.
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(ClaimWorld, refusals);

impl ClaimWorld {
    fn watched(&self) -> &Watched {
        self.watched
            .as_ref()
            .expect("the caller watches widget labels")
    }

    fn claims(&self) -> &Claims {
        self.claims
            .as_ref()
            .expect("the caller keeps widget claims")
    }
}

#[given(expr = "the caller keeps widget claims that answer {word}")]
fn keeps_claims(world: &mut ClaimWorld, answer: String) {
    world.claims = Some(Claims::new(
        answer.parse().expect("`true` or `false`"),
        Ok(false),
    ));
}

#[given(expr = "the caller keeps widget claims that answer {word} to an unclaim")]
fn keeps_claims_to_unclaim(world: &mut ClaimWorld, answer: String) {
    world.claims = Some(Claims::new(
        false,
        Ok(answer.parse().expect("`true` or `false`")),
    ));
}

#[given("the caller keeps widget claims that cannot answer an unclaim, failing with a secret")]
fn keeps_failing_claims(world: &mut ClaimWorld) {
    let secret = format!(
        "claims-secret-{:016x}",
        RandomState::new().build_hasher().finish()
    );
    world.claims = Some(Claims::new(false, Err(secret)));
}

#[when(expr = "the caller claims the widget {string} through the SDK")]
fn claims_the_widget(world: &mut ClaimWorld, id: String) {
    let widgets = WidgetsClientProxy::new("http://localhost:8080", CallEnv::anonymous())
        .expect("the client opens");
    let claimed = widgets.claim_widget(world.claims(), id).expect("an answer");
    world.claimed = Some(claimed);
}

#[when(expr = "the caller unclaims the widget {string} through the SDK")]
fn unclaims_the_widget(world: &mut ClaimWorld, id: String) {
    let spans: Arc<Reported> = Arc::clone(&world.spans);
    let env = CallEnv::anonymous().with_tracer(Tracer::new(spans));
    let widgets = WidgetsClientProxy::new("http://localhost:8080", env).expect("the client opens");
    let unclaimed = widgets.unclaim_widget(world.claims(), id);
    if let Err(refusal) = &unclaimed {
        record_refusal(world, refusal.to_string());
    }
    match unclaimed {
        Ok(released) => world.released = Some(released),
        Err(error) => world.refused = Some(error),
    }
}

#[then("the claim is released")]
fn is_released(world: &mut ClaimWorld) {
    assert_eq!(world.released, Some(true));
}

#[then("the claim is not released")]
fn is_not_released(world: &mut ClaimWorld) {
    assert_eq!(world.released, Some(false));
}

#[then(expr = "the unclaim is refused SERVICE_UNAVAILABLE with {string}")]
fn is_refused(world: &mut ClaimWorld, message: String) {
    assert_eq!(world.released, None);
    let refused = world.refused.as_ref().expect("the unclaim was refused");
    assert_eq!(refused.code, "SERVICE_UNAVAILABLE");
    assert_eq!(refused.platform, "SERVICE_UNAVAILABLE");
    assert_eq!(refused.message, message);
    assert_refused_with(world, &message);
}

#[then(expr = "the claims were asked once to unclaim, about the widget {string}")]
fn asked_once_to_unclaim(world: &mut ClaimWorld, id: String) {
    let unasked = world.claims().unasked.lock().expect("no claim panicked");
    assert_eq!(*unasked, [id]);
}

#[then("the secret appears in no rendering of the refusal, no span and no process output")]
fn keeps_the_secret(world: &mut ClaimWorld) {
    let secret = world
        .claims()
        .released
        .as_ref()
        .expect_err("claims failing with a secret");
    let refused = world.refused.as_ref().expect("the unclaim was refused");
    let mut renderings = vec![
        refused.to_string(),
        format!("{refused:?}"),
        format!("{refused:#?}"),
    ];
    let mut source = refused.source();
    while let Some(cause) = source {
        renderings.push(format!("{cause} {cause:?}"));
        source = cause.source();
    }
    renderings.extend(
        world
            .spans
            .0
            .lock()
            .expect("no report panicked")
            .iter()
            .cloned(),
    );
    for rendering in renderings {
        assert!(!rendering.contains(secret.as_str()), "{rendering}");
    }
    let probe = Command::new(env!("CARGO_BIN_EXE_unclaim_probe"))
        .env(UNCLAIM_PROBE, secret)
        .output()
        .expect("the probe runs");
    assert!(probe.status.success(), "the probe survives the refusal");
    for written in [probe.stdout, probe.stderr] {
        let written = String::from_utf8_lossy(&written);
        assert!(!written.contains(secret.as_str()), "{written}");
    }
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

/// Opens a watch that retains labels answering `answer`.
fn watch_labels(world: &mut ClaimWorld, answer: LabelAnswer) {
    let answer = Arc::new(Mutex::new(answer));
    world.label_answer = Some(Arc::clone(&answer));
    let labels = Arc::new(Labels {
        answer,
        asked: Mutex::default(),
    });
    let widgets = WidgetsClientProxy::new("http://localhost:8080", CallEnv::anonymous())
        .expect("the client opens");
    let retained: Arc<Labels> = Arc::clone(&labels);
    world.watched = Some(Watched {
        labels,
        watch: widgets.watch_labels(retained),
    });
}

#[given(expr = "the caller watches widget labels that answer {string} at once")]
fn watches_labels_at_once(world: &mut ClaimWorld, label: String) {
    watch_labels(world, LabelAnswer::AtOnce(label));
}

#[given(expr = "the caller watches widget labels that answer {string} after a delay")]
fn watches_labels_later(world: &mut ClaimWorld, label: String) {
    watch_labels(world, LabelAnswer::Later(label));
}

#[given("the caller watches widget labels that cannot answer")]
fn watches_failing_labels(world: &mut ClaimWorld) {
    watch_labels(world, LabelAnswer::Cannot);
}

#[given("the caller watches widget labels that stay pending")]
fn watches_pending_labels(world: &mut ClaimWorld) {
    watch_labels(world, LabelAnswer::Pending);
}

#[when(expr = "the labels now keep {string}")]
fn labels_now_keep(world: &mut ClaimWorld, label: String) {
    let answer = world
        .label_answer
        .as_ref()
        .expect("the caller watches widget labels");
    *answer.lock().expect("no label panicked") = LabelAnswer::AtOnce(label);
}

#[when(expr = "the caller reads the label of the widget {string} through the SDK")]
async fn reads_the_label(world: &mut ClaimWorld, id: String) {
    world.read = None;
    let watched = world
        .watched
        .as_ref()
        .expect("the caller watches widget labels");
    let read = watched.watch.read(id).await;
    if let Err(refusal) = &read {
        record_refusal(world, refusal.to_string());
    }
    match read {
        Ok(bytes) => world.read = Some(bytes),
        Err(error) => world.refused = Some(error),
    }
}

#[when(
    expr = "the caller reads the label of the widget {string} within {int} milliseconds through the SDK"
)]
async fn reads_the_label_within(world: &mut ClaimWorld, id: String, millis: u32) {
    world.read = None;
    let watched = world
        .watched
        .as_ref()
        .expect("the caller watches widget labels");
    let read = watched.watch.read_within(id, millis).await;
    if let Err(refusal) = &read {
        record_refusal(world, refusal.to_string());
    }
    match read {
        Ok(bytes) => world.read = Some(bytes),
        Err(error) => world.refused = Some(error),
    }
}

#[when(expr = "the caller reads the card of the widget {string} through the SDK")]
async fn reads_the_card(world: &mut ClaimWorld, id: String) {
    world.widget_read = None;
    let watched = world
        .watched
        .as_ref()
        .expect("the caller watches widget labels");
    let read = watched.watch.read_card(id).await;
    if let Err(refusal) = &read {
        record_refusal(world, refusal.to_string());
    }
    match read {
        Ok(card) => world.widget_read = Some(card),
        Err(error) => world.refused = Some(error),
    }
}

#[then(expr = "the card read is of the widget {string}, named {string}")]
fn card_read_is(world: &mut ClaimWorld, id: String, name: String) {
    let card = world.widget_read.as_ref().expect("the card was read");
    assert_eq!((&card.id, &card.name), (&id, &name));
}

#[then(expr = "the label read is {string}")]
fn label_read_is(world: &mut ClaimWorld, label: String) {
    assert_eq!(world.read.as_deref(), Some(label.as_bytes()));
}

#[then(expr = "the labels were asked about the widget {string} {int} time\\(s\\)")]
fn labels_asked(world: &mut ClaimWorld, id: String, times: usize) {
    let asked = world
        .watched()
        .labels
        .asked
        .lock()
        .expect("no label panicked");
    assert_eq!(*asked, vec![id; times]);
}

#[then(expr = "the read is refused SERVICE_UNAVAILABLE with {string}")]
fn read_is_unavailable(world: &mut ClaimWorld, message: String) {
    assert_eq!(world.read, None);
    assert!(world.widget_read.is_none());
    let refused = world.refused.as_ref().expect("the read was refused");
    assert_eq!(refused.code, "SERVICE_UNAVAILABLE");
    assert_eq!(refused.platform, "SERVICE_UNAVAILABLE");
    assert_eq!(refused.message, message);
    assert_refused_with(world, &message);
}

#[then("the read is refused DEADLINE_EXCEEDED")]
fn read_is_past_its_bound(world: &mut ClaimWorld) {
    assert_eq!(world.read, None);
    let refused = world.refused.as_ref().expect("the read was refused");
    assert_eq!(refused.connect_code.as_wire(), "deadline_exceeded");
    assert_refused_with(world, "the labels did not answer in time");
}

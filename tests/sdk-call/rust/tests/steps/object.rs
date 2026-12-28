// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The object steps of `../../features/sdk_object.feature`: the views, labels
//! and exports of the test service's Layer 2 that return, take or belong to a
//! stateful object. `sdk_object_release.feature` has no Rust target: a Rust
//! caller cannot call an object it has dropped. Nor has
//! `sdk_object_hold.feature`: Rust has no handle and no hold. The calls go
//! through the lane proxies; with no lane a proxy is the real object.

use std::fmt;
use std::sync::atomic::Ordering;

use api_bones_sdk::Error;
use api_bones_test_service_l2::{LabelProxy, WidgetViewProxy, WidgetsClientProxy};
use cucumber::{given, then, when};

use super::{SdkCallWorld, base_url, call_env, in_caller_trace, lock, serve};

/// What the object scenarios hold between steps.
#[derive(Default)]
pub struct Objects {
    client: Option<WidgetsClientProxy>,
    /// The views the caller opened, in order; a view the caller let go of is
    /// removed.
    views: Vec<WidgetViewProxy>,
    label: Option<LabelProxy>,
    reloaded: Option<Result<WidgetViewProxy, Error>>,
}

impl fmt::Debug for Objects {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Objects")
            .field("views", &self.views.len())
            .finish_non_exhaustive()
    }
}

fn client(world: &mut SdkCallWorld) -> WidgetsClientProxy {
    if world.objects.client.is_none() {
        let client = WidgetsClientProxy::new(&base_url(world), call_env(world))
            .expect("the lane's server address is a URI");
        world.objects.client = Some(client);
    }
    world
        .objects
        .client
        .clone()
        .expect("the client was just set")
}

#[given(expr = "the widgets server has the widget {string} named {string} of kind {string}")]
async fn given_widget_of_kind(world: &mut SdkCallWorld, id: String, name: String, kind: String) {
    lock(&world.shared.widgets).insert(id.clone(), name);
    lock(&world.shared.kinds).insert(id, kind);
    serve(world).await;
}

#[given(expr = "the caller has opened the view of the widget {string} through the SDK")]
#[given(expr = "the caller has opened a second view of the widget {string} through the SDK")]
#[when(expr = "the caller opens the view of the widget {string} through the SDK")]
#[when(expr = "the caller opens a second view of the widget {string} through the SDK")]
#[when(expr = "the caller opens a third view of the widget {string} through the SDK")]
async fn open_view(world: &mut SdkCallWorld, id: String) {
    let widgets = client(world);
    let opened = widgets.open_view(id);
    match in_caller_trace(world, opened).await {
        Ok(view) => world.objects.views.push(view),
        Err(error) => world.refusal = Some(error),
    }
}

#[given(expr = "the live views are {int}")]
#[then(expr = "the live views are {int}")]
fn live_views(world: &mut SdkCallWorld, count: u32) {
    assert_eq!(client(world).live_views(), count);
}

#[given("the caller has read the label of the view")]
fn read_label(world: &mut SdkCallWorld) {
    let view = world
        .objects
        .views
        .first()
        .expect("a Given opened the view");
    world.objects.label = Some(view.label());
}

#[when("the caller lets go of the view")]
fn let_go(world: &mut SdkCallWorld) {
    world.objects.views.remove(0);
}

#[when("the caller drops the views without releasing them and the host collects its garbage")]
fn drop_views(world: &mut SdkCallWorld) {
    world.objects.views.clear();
}

#[when("the caller reloads the view")]
async fn reload(world: &mut SdkCallWorld) {
    let view = world
        .objects
        .views
        .first()
        .expect("a Given opened the view");
    let pending = view.reload();
    world.objects.reloaded = Some(in_caller_trace(world, pending).await);
}

#[given("the caller has opened a watch of the view through the SDK")]
async fn open_view_watch(world: &mut SdkCallWorld) {
    let count = world.shared.ticks.load(Ordering::SeqCst);
    let view = world
        .objects
        .views
        .first()
        .expect("a Given opened the view");
    world.watch = Some(view.watch(count).await);
}

/// The ticks of the watch the caller leaves are not among those it received:
/// the later steps judge the watch it opens next.
#[given(expr = "the caller has watched the view and left after {int} ticks")]
async fn watch_view_and_leave(world: &mut SdkCallWorld, count: usize) {
    let total = world.shared.ticks.load(Ordering::SeqCst);
    let view = world
        .objects
        .views
        .first()
        .expect("a Given opened the view");
    let ticks = view.watch(total).await;
    for _ in 0..count {
        ticks
            .next()
            .await
            .expect("a tick before the caller left")
            .expect("the watch had a tick to give");
    }
    ticks.cancel();
}

#[when("the caller closes the watches of the view")]
fn close_watches(world: &mut SdkCallWorld) {
    world
        .objects
        .views
        .first()
        .expect("a Given opened the view")
        .close_watches();
}

#[then(expr = "the server served {int} request\\(s\\) to GetWidget")]
fn served(world: &mut SdkCallWorld, count: usize) {
    assert_eq!(world.seen().len(), count);
}

#[then(expr = "the name of the view is {string}")]
fn view_name(world: &mut SdkCallWorld, name: String) {
    assert_eq!(world.objects.views[0].name(), name);
}

#[then(expr = "the label of the view reads {string}")]
fn view_label(world: &mut SdkCallWorld, text: String) {
    assert_eq!(world.objects.views[0].label().text(), text);
}

#[then(expr = "the label read before still reads {string}")]
fn label_read_before(world: &mut SdkCallWorld, text: String) {
    let label = world
        .objects
        .label
        .as_ref()
        .expect("a Given read the label");
    assert_eq!(label.text(), text);
}

#[then(expr = "the view is of the kind {string}")]
fn view_kind(world: &mut SdkCallWorld, kind: String) {
    assert!(world.objects.views[0].kind_is(kind));
}

#[then(expr = "the view is not of the kind {string}")]
fn view_not_kind(world: &mut SdkCallWorld, kind: String) {
    assert!(!world.objects.views[0].kind_is(kind));
}

#[then(expr = "the reloaded view is named {string}")]
fn reloaded_name(world: &mut SdkCallWorld, name: String) {
    let reloaded = world
        .objects
        .reloaded
        .as_ref()
        .expect("a When reloaded the view");
    assert_eq!(reloaded.as_ref().expect("the reload answered").name(), name);
}

#[then("the first and second views show the same widget")]
fn same(world: &mut SdkCallWorld) {
    assert!(client(world).same_widget(&world.objects.views[0], &world.objects.views[1]));
}

#[then("the first and third views do not show the same widget")]
fn not_same(world: &mut SdkCallWorld) {
    assert!(!client(world).same_widget(&world.objects.views[0], &world.objects.views[2]));
}

// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_object.feature`,
 * `sdk_object_hold.feature` and `sdk_object_release.feature`: the views and labels the test service's `WidgetsClient` hands out, through
 * the generated wrapper alone. A view is a handle into the wasm module's
 * table; releasing it is `free()`, and an object nobody releases is freed by
 * the wrapper's `FinalizationRegistry` once the host collects its garbage.
 *
 * The wrapper checks nothing here: a released handle, or one of another
 * module, is refused by Rust and arrives as the typed error.
 */

import assert from "node:assert/strict";
import v8 from "node:v8";
import vm from "node:vm";
import { setTimeout as pause } from "node:timers/promises";

import { After, Given, Then, When } from "@cucumber/cucumber";
import { context } from "@opentelemetry/api";

import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import { refusalOf, releaseHeld, serveWidgetOfKind, startReload } from "./object_support.ts";
import { sdkOf as openSdk } from "./lane_support.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

const sdkOf = (world: SdkCallWorld) => openSdk(world, apiBonesSdk);

// A view the scenario did not release must not stay alive into the next one,
// which counts the live views.
After({ tags: "@sdk-call" }, function (this: SdkCallWorld) {
  releaseHeld(this);
});

// --- the server and the caller ---

Given(
  "the widgets server has the widget {string} named {string} of kind {string}",
  async function (this: SdkCallWorld, id: string, name: string, kind: string) {
    await serveWidgetOfKind(this, id, name, kind);
  },
);

Given("the widgets server takes {int} ms to answer each widget", async function (this: SdkCallWorld, millis: number) {
  await this.provider.configure({ widgetDelayMs: millis });
});

// --- opening and reading views ---

/** Opens the view of widget `id` from the caller's SDK; a refusal is recorded on the world. */
async function openView(world: SdkCallWorld, id: string): Promise<void> {
  const sdk = world.opened ?? (await apiBonesSdk(world.session(), { baseUrl: world.provider.url, defaultPageSize: world.defaultPageSize }));
  world.opened = sdk;
  try {
    const view = world.trace === undefined ? await sdk.widgetsClient.openView(id) : await context.with(world.trace, () => sdk.widgetsClient.openView(id));
    world.views = [...world.views, view];
  } catch (error) {
    world.refusal = error;
  }
}

Given("the caller has opened the view of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  await openView(this, id);
});
Given("the caller has opened a second view of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  await openView(this, id);
});
When("the caller opens the view of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  await openView(this, id);
});
When("the caller opens a second view of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  await openView(this, id);
});
When("the caller opens a third view of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  await openView(this, id);
});

Then("the server served {int} request\\(s) to GetWidget", async function (this: SdkCallWorld, count: number) {
  assert.equal((await this.provider.seen()).length, count);
});

Then("the name of the view is {string}", function (this: SdkCallWorld, name: string) {
  assert.equal(this.views[0]!.name(), name);
});

Then("the label of the view reads {string}", function (this: SdkCallWorld, text: string) {
  assert.equal(this.views[0]!.label().text(), text);
});

Then("the view is of the kind {string}", function (this: SdkCallWorld, kind: string) {
  assert.equal(this.views[0]!.kindIs(kind), true);
});

Then("the view is not of the kind {string}", function (this: SdkCallWorld, kind: string) {
  assert.equal(this.views[0]!.kindIs(kind), false);
});

Given("the caller has read the label of the view", function (this: SdkCallWorld) {
  this.label = this.views[0]!.label();
});

Then("the label read before still reads {string}", function (this: SdkCallWorld, text: string) {
  assert.ok(this.label, "a Given read the label");
  assert.equal(this.label.text(), text);
});

// --- reloading ---

When("the caller reloads the view", async function (this: SdkCallWorld) {
  const view = this.views[0]!;
  const outcome = await startReload(view, this.trace);
  this.reloaded = outcome.ok ? outcome.value : undefined;
  this.refusal = outcome.ok ? undefined : outcome.error;
});

/** The reload is in flight when the view is released, and still answers. */
When("the caller reloads the view and lets go of it while the reload is pending", async function (this: SdkCallWorld) {
  const view = this.views[0]!;
  const pending = startReload(view, this.trace);
  view.free();
  const outcome = await pending;
  this.reloaded = outcome.ok ? outcome.value : undefined;
  this.refusal = outcome.ok ? undefined : outcome.error;
});

Then("the reloaded view is named {string}", function (this: SdkCallWorld, name: string) {
  assert.ok(this.reloaded, `the reload answered, refused with ${String(this.refusal)}`);
  assert.equal(this.reloaded.name(), name);
});

Then("the reload answers a view named {string}", function (this: SdkCallWorld, name: string) {
  assert.ok(this.reloaded, `the reload answered, refused with ${String(this.refusal)}`);
  assert.equal(this.reloaded.name(), name);
});

// --- watching a view ---

Given("the caller has opened a watch of the view through the SDK", function (this: SdkCallWorld) {
  this.watch = this.views[0]!.watch(this.tickCount)[Symbol.asyncIterator]();
});

Given("the caller has opened a watch that takes the view through the SDK", async function (this: SdkCallWorld) {
  const sdk = this.opened ?? (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize }));
  this.opened = sdk;
  this.watch = sdk.widgetsClient.watchView(this.views[0]!, this.tickCount)[Symbol.asyncIterator]();
});

// The ticks of the watch the caller leaves are not among those it received: the
// later steps judge the watch it opens next.
Given("the caller has watched the view and left after {int} ticks", async function (this: SdkCallWorld, count: number) {
  const watch = this.views[0]!.watch(this.tickCount)[Symbol.asyncIterator]();
  for (let read = 0; read < count; read += 1) {
    if ((await watch.next()).done === true) throw new Error(`the watch ended after ${read} ticks`);
  }
  await watch.return?.();
});

When("the caller closes the watches of the view", function (this: SdkCallWorld) {
  this.views[0]!.closeWatches();
});

// --- passing objects ---

Then("the first and second views show the same widget", async function (this: SdkCallWorld) {
  assert.equal((await sdkOf(this)).widgetsClient.sameWidget(this.views[0]!, this.views[1]!), true);
});

Then("the first and third views do not show the same widget", async function (this: SdkCallWorld) {
  assert.equal((await sdkOf(this)).widgetsClient.sameWidget(this.views[0]!, this.views[2]!), false);
});

// --- letting go ---

/** Releases the first view, which stays among the views the caller holds. */
When(/^the caller (?:has released|releases|lets go of) the view$/, function (this: SdkCallWorld) {
  const [released, ...others] = this.views;
  released!.free();
  this.views = [released!, ...others];
});

// A step is matched by its text alone, so one definition serves the Given and the Then.
Given("the live views are {int}", function (this: SdkCallWorld, count: number) {
  assert.ok(this.opened, "a Given opened the SDK");
  assert.equal(this.opened.widgetsClient.liveViews(), count);
});

/** The host's garbage collector, reachable without a process flag. */
function collector(): () => void {
  v8.setFlagsFromString("--expose-gc");
  return vm.runInNewContext("gc") as () => void;
}

When("the caller drops the views without releasing them and the host collects its garbage", async function (this: SdkCallWorld) {
  const sdk = await sdkOf(this);
  const gc = collector();
  this.views = [];
  this.label = undefined;
  this.reloaded = undefined;
  // Finalization callbacks run after the collection, on a later turn.
  for (let attempt = 0; attempt < 100 && sdk.widgetsClient.liveViews() > 0; attempt += 1) {
    gc();
    await pause(20);
  }
});

// --- refusals of a released object ---

When("the caller calls the name, the label and the kind check of the view", async function (this: SdkCallWorld) {
  const view = this.views[0]!;
  this.refusals = [await refusalOf(() => view.name()), await refusalOf(() => view.label()), await refusalOf(() => view.kindIs("tool"))];
});

Then("each of the three calls is refused with the code {string}", function (this: SdkCallWorld, code: string) {
  assert.equal(this.refusals.length, 3);
  for (const refusal of this.refusals) assert.equal((refusal as { code?: string } | undefined)?.code, code, `refused with ${String(refusal)}`);
});

When("the caller asks whether the first and second views show the same widget", async function (this: SdkCallWorld) {
  const sdk = this.opened ?? (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize }));
  this.opened = sdk;
  try {
    await sdk.widgetsClient.sameWidget(this.views[0]!, this.views[1]!);
  } catch (error) {
    this.refusal = error;
  }
});

Then("no call is refused", function (this: SdkCallWorld) {
  assert.equal(this.refusal, undefined, `refused with ${String(this.refusal)}`);
});

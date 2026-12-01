// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-wasm/features/sdk_object_wasm.feature`:
 * a handle belongs to the wasm module that issued it, and a second instance of
 * the package's wasm module refuses the first one's handle. What the contract
 * shares with `tests/sdk-call/features/sdk_object.feature` and needs no SDK call
 * of its own is in `object_support.ts`.
 */

import assert from "node:assert/strict";

import { After, Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import { refusalOf, releaseHeld, serveWidgetOfKind } from "../../../sdk-call/typescript/steps/object_support.ts";
import { importFreshInstance } from "../../../sdk-call/typescript/support/fresh-instance.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

After({ tags: "@sdk-call" }, function (this: SdkCallWorld) {
  releaseHeld(this);
});

Given(
  "the widgets server has the widget {string} named {string} of kind {string}",
  async function (this: SdkCallWorld, id: string, name: string, kind: string) {
    await serveWidgetOfKind(this, id, name, kind);
  },
);

Given("the caller has opened the view of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const sdk = this.opened ?? (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize }));
  this.opened = sdk;
  this.views = [...this.views, await sdk.widgetsClient.openView(id)];
});

const SECOND_MARK = "instance=second";

let secondModule: Promise<typeof import("@brefwiz/api-bones-test-service-sdk")> | undefined;

function secondInstanceOfPackage(): NonNullable<typeof secondModule> {
  secondModule ??= importFreshInstance<typeof import("@brefwiz/api-bones-test-service-sdk")>(SECOND_MARK);
  return secondModule;
}

Given("the caller has opened the SDK again as a second module instance", async function (this: SdkCallWorld) {
  const { apiBonesSdk } = await secondInstanceOfPackage();
  this.second = await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize });
});

When("the second module's client asks whether the view and itself show the same widget", async function (this: SdkCallWorld) {
  const second = this.second;
  assert.ok(second, "a Given opened the second module instance");
  this.refusal = await refusalOf(() => second.widgetsClient.sameWidget(this.views[0]!, this.views[0]!));
});

Then(
  "the refusal is from the emitter {string} with the Connect code {string}",
  function (this: SdkCallWorld, emitter: string, connectCode: string) {
    const refusal = this.refusal as { emitter?: string; connectCode?: string } | undefined;
    assert.ok(refusal, "the call was refused");
    assert.equal(refusal.emitter, emitter, `refused with ${String(refusal)}`);
    assert.equal(refusal.connectCode, connectCode, `refused with ${String(refusal)}`);
  },
);

Then("the view still answers its name {string} through the first module", function (this: SdkCallWorld, name: string) {
  assert.equal(this.views[0]!.name(), name);
});

// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-wasm/features/sdk_object_wasm.feature`:
 * a handle belongs to the wasm module that issued it, a second instance of the
 * package's wasm module refuses the first one's handle, and a credential object
 * authenticates a session through the Node host. What the contract shares with
 * the object contracts of `tests/sdk-call/features/` and registers no step is in
 * `object_support.ts` and `credential_support.ts`.
 */

import assert from "node:assert/strict";

import { After, Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";
import { freshInstance } from "@brefwiz/fresh-instance";

import { assertCarried, heldCredential, holdCredential, releaseCredential } from "../../../sdk-call/typescript/steps/credential_support.ts";
import { refusalOf, releaseHeld, serveWidgetOfKind } from "../../../sdk-call/typescript/steps/object_support.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

After({ tags: "@sdk-call" }, function (this: SdkCallWorld) {
  releaseHeld(this);
  releaseCredential(this);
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

Given("the caller has opened the SDK again as a second module instance", async function (this: SdkCallWorld) {
  this.secondModule = await freshInstance<typeof import("@brefwiz/api-bones-test-service-sdk")>("@brefwiz/api-bones-test-service-sdk");
  this.second = await this.secondModule.apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize });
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

Given("the caller holds the credential object of {string} in {string}", async function (this: SdkCallWorld, subject: string, org: string) {
  await holdCredential(this, apiBonesSdk, subject, org);
});

When("a session over the credential object asks who the caller is through the SDK", async function (this: SdkCallWorld) {
  const sdk = await apiBonesSdk({ credential: heldCredential(this), onUnauthenticated: () => {} }, { baseUrl: this.provider.url });
  this.answeredSession = await sdk.sessionClient.whoAmI();
});

Then("the session over the credential object is answered", function (this: SdkCallWorld) {
  assert.ok(this.answeredSession !== undefined, "the session over the credential object answered nothing");
});

Then(
  "the server saw the requests of the credential object carry {string} of {string} at the renewals {string}",
  async function (this: SdkCallWorld, subject: string, org: string, renewals: string) {
    await assertCarried(this, subject, org, renewals);
  },
);

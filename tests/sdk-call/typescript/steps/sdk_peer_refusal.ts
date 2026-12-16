// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_peer_refusal.feature`:
 * the typed refusal the opener fixture's package raises.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import { BonesError, init, openRefused } from "@brefwiz/api-bones-test-service-opener";

import type { SdkCallWorld } from "./sdk_call.ts";

Given("the opener package is ready", async function () {
  await init();
});

When("the caller asks the opener package to refuse an opening", function (this: SdkCallWorld) {
  try {
    openRefused();
  } catch (error) {
    this.refusal = error;
  }
});

Then("the opening is refused as {string} by the emitter {string}", function (this: SdkCallWorld, code: string, emitter: string) {
  assert.ok(this.refusal instanceof BonesError, `refused with ${String(this.refusal)}`);
  assert.deepEqual([this.refusal.code, this.refusal.emitter], [code, emitter]);
});

Then("the refused opening reads the Connect code {string} and the platform code {string}", function (this: SdkCallWorld, connectCode: string, platform: string) {
  assert.ok(this.refusal instanceof BonesError, `refused with ${String(this.refusal)}`);
  assert.deepEqual([this.refusal.connectCode, this.refusal.platform], [connectCode, platform]);
});

Then("the refused opening reads the message {string}", function (this: SdkCallWorld, message: string) {
  assert.ok(this.refusal instanceof BonesError, `refused with ${String(this.refusal)}`);
  assert.equal(this.refusal.message, message);
});

Then("the refused opening reads the argument {string} as {int}", function (this: SdkCallWorld, name: string, value: number) {
  assert.ok(this.refusal instanceof BonesError, `refused with ${String(this.refusal)}`);
  assert.equal(this.refusal.args[name], BigInt(value));
});

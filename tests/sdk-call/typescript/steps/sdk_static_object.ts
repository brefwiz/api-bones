// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_static_object.feature`:
 * the static the opener fixture's package exports.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import { emptyStore, init } from "@brefwiz/api-bones-test-service-opener";

import type { SdkCallWorld } from "./sdk_call.ts";

Given("the static empty store was given {string}", async function (this: SdkCallWorld, value: string) {
  await init();
  emptyStore.set({ value });
});

When("the caller reads the static empty store", function (this: SdkCallWorld) {
  this.storeHeld = emptyStore.get();
});

Then("the static empty store holds nothing", function (this: SdkCallWorld) {
  assert.equal(this.storeHeld, null, "the static store kept what it was given");
});

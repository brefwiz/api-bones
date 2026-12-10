// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_object_property.feature`:
 * the held store is a property of the exported rack.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import { init, storeRack } from "@brefwiz/api-bones-test-service-opener";

import type { SdkCallWorld } from "./sdk_call.ts";

Given("the empty store of the static rack was given {string}", async function (this: SdkCallWorld, value: string) {
  await init();
  storeRack.store.set({ value });
});

When("the caller reads the empty store of the static rack", function (this: SdkCallWorld) {
  this.storeHeld = storeRack.store.get();
});

Then("the empty store of the static rack holds nothing", function (this: SdkCallWorld) {
  assert.equal(this.storeHeld, null, "the rack's store kept what it was given");
});

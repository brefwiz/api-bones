// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_object_property.feature`:
 * the held store is a property of the exported rack.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";

import { Given, Then, When } from "@cucumber/cucumber";
import { init, storeRack } from "@brefwiz/api-bones-test-service-opener";

import type { SdkCallWorld } from "./sdk_call.ts";
import { install } from "./sdk_npm_bin.ts";

type RackWorld = SdkCallWorld & { rackEmpty?: boolean };

/** Run by Node as CommonJS, inside the project that holds the packed package. */
const REQUIRE_AND_ASK = `
const wrapper = require("@brefwiz/api-bones-test-service-opener");
wrapper.init().then(() => process.stdout.write(String(wrapper.storeRack.isEmpty())));
`;

When("the caller asks whether the static store rack is empty", async function (this: RackWorld) {
  await init();
  // Bound first: a call on an exported object assigned straight to a field reads as a client.
  const empty = storeRack.isEmpty();
  this.rackEmpty = empty;
});

Then("the static rack is empty", function (this: RackWorld) {
  assert.equal(this.rackEmpty, true);
});

Then(
  "a CommonJS caller that requires the packed package is answered the same",
  { timeout: 120_000 },
  function (this: RackWorld) {
    const answered = execFileSync(process.execPath, ["--input-type=commonjs", "-e", REQUIRE_AND_ASK], {
      cwd: install(),
      encoding: "utf8",
    });
    assert.equal(answered, String(this.rackEmpty));
  },
);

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

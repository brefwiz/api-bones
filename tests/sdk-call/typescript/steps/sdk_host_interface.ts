// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_host_interface.feature`
 * and `sdk_host_interface_fault.feature`: an export of the test service's
 * widgets client asks claims the steps implement, through the generated wrapper
 * alone. The faults are values the declared interface forbids, so every value
 * is handed over as the interface unchecked.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";
import type { WidgetClaims } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

/** The claims of one scenario and what they were asked. */
interface Kept {
  claims: unknown;
  asked: [string, bigint][];
}

const scenarios = new WeakMap<SdkCallWorld, Kept>();

function keptBy(world: SdkCallWorld): Kept {
  const kept = scenarios.get(world);
  assert.ok(kept, "the caller keeps widget claims");
  return kept;
}

/** Keeps claims whose `claim` records what it is asked and then does `answer`. */
function keep(world: SdkCallWorld, answer: () => unknown): void {
  const asked: [string, bigint][] = [];
  const claims = {
    claim(widgetId: string, atUnix: bigint): unknown {
      asked.push([widgetId, atUnix]);
      return answer();
    },
  };
  scenarios.set(world, { claims, asked });
}

const NOT_BOOLEANS: Record<string, () => unknown> = {
  "the string true": () => "true",
  "the number 1": () => 1,
  "a promise of true": () => Promise.resolve(true),
};

Given(/^the caller keeps widget claims that answer (true|false)$/, function (this: SdkCallWorld, answer: string) {
  keep(this, () => answer === "true");
});

Given(/^the caller keeps widget claims that answer with (the string true|the number 1|a promise of true)$/, function (this: SdkCallWorld, answer: string) {
  keep(this, NOT_BOOLEANS[answer]);
});

Given("the caller keeps widget claims that throw", function (this: SdkCallWorld) {
  keep(this, () => {
    throw new Error("the claims are broken");
  });
});

Given("the caller keeps widget claims that lack the claim member", function (this: SdkCallWorld) {
  scenarios.set(this, { claims: {}, asked: [] });
});

Given("the caller passes null in place of the widget claims", function (this: SdkCallWorld) {
  scenarios.set(this, { claims: null, asked: [] });
});

When("the caller claims the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const kept = keptBy(this);
  const sdk = await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize });
  this.claimed = sdk.widgetsClient.claimWidget(kept.claims as WidgetClaims, id);
});

Then("the widget is claimed", function (this: SdkCallWorld) {
  assert.equal(this.claimed, true);
});

Then("the widget is not claimed", function (this: SdkCallWorld) {
  assert.equal(this.claimed, false);
});

Then("the claims were asked once, about the widget {string} at {int}", function (this: SdkCallWorld, id: string, atUnix: number) {
  // The exact time arrives as a bigint: a number would not be strictly equal.
  assert.deepEqual(keptBy(this).asked, [[id, BigInt(atUnix)]]);
});

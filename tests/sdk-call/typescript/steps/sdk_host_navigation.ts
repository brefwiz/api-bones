// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_host_navigation.feature`:
 * the test service's export that moves the page, over a session whose
 * navigation records what the core hands it.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

interface NavigationWorld extends SdkCallWorld {
  movedTo?: string[];
}

Given("a host that records the addresses it is moved to", async function (this: NavigationWorld) {
  const movedTo: string[] = [];
  this.movedTo = movedTo;
  const session = { credential: "anonymous" as const, hostIo: { navigate: (href: string) => void movedTo.push(href) } };
  this.opened = await apiBonesSdk(session, { baseUrl: this.provider.url });
});

When("the caller moves the page to {string} through the SDK", function (this: NavigationWorld, href: string) {
  assert.ok(this.opened, "a Given opened the SDK");
  try {
    this.opened.widgetsClient.movePageTo(href);
  } catch (error) {
    this.refusal = error;
  }
});

Then("the host was moved to {string}", function (this: NavigationWorld, href: string) {
  assert.equal(this.refusal, undefined, `refused with ${String(this.refusal)}`);
  assert.deepEqual(this.movedTo, [href]);
});

Then("the move is refused with the platform code {string}", function (this: NavigationWorld, platform: string) {
  assert.equal((this.refusal as { platform?: string } | undefined)?.platform, platform, `refused with ${String(this.refusal)}`);
});

Then("the host was never moved", function (this: NavigationWorld) {
  assert.deepEqual(this.movedTo, []);
});

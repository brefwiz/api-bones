// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_fleet_identity.feature`:
 * a call to a host of the fleet over plain http, or from a host with no
 * workload identity, is refused by the core before anything is sent. The SDK is
 * the generated wrapper of the test service, opened at the address the
 * scenario names; the refusal is whatever the call raises.
 *
 * The steps of the call itself (`the caller gets the widget`, `the server
 * served 0 request(s)`) are the ones of `sdk_call.ts` and `sdk_object.ts`.
 */

import assert from "node:assert/strict";
import { lstatSync } from "node:fs";

import { Given, Then } from "@cucumber/cucumber";

import type { SdkCallWorld } from "./sdk_call.ts";

/** Names the address the SDK is opened at; the first call opens it there, so a refusal to open surfaces as that call's refusal. */
Given("the SDK is opened at {string}", function (this: SdkCallWorld, baseUrl: string) {
  this.openAt = baseUrl;
});

const PLATFORM_SOCKET = "/var/run/brefwiz/workload-api/default/socket/agent.sock";

// A Node host holds a workload identity only when a Workload API answers at the
// platform socket; this lane serves none.
Given("the host has no workload identity", function (this: SdkCallWorld) {
  assert.equal(this.opened, undefined, "the host's identity is fixed before the SDK is opened");
  assert.equal(lstatSync(PLATFORM_SOCKET, { throwIfNoEntry: false }), undefined, `a real Workload API is present at ${PLATFORM_SOCKET}`);
});

Then(
  "the call is refused by the emitter {string} as {string} with the platform code {string}",
  function (this: SdkCallWorld, emitter: string, connectCode: string, platform: string) {
    const refusal = this.refusal as { emitter?: string; connectCode?: string; platform?: string } | undefined;
    assert.ok(refusal, "the call was refused");
    assert.deepEqual(
      { emitter: refusal.emitter, connectCode: refusal.connectCode, platform: refusal.platform },
      { emitter, connectCode, platform },
      `refused with ${String(refusal)}`,
    );
  },
);

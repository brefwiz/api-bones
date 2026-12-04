// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_object_credential.feature`:
 * the credential object the test service's session client hands out is the
 * credential of another SDK's session, against the lane's server.
 */

import assert from "node:assert/strict";

import { After, Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import { assertCarried, heldCredential, holdCredential, releaseCredential, speaksFor } from "./credential_support.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

// A credential object the scenario holds is released before the next one runs.
After({ tags: "@sdk-call" }, function (this: SdkCallWorld) {
  releaseCredential(this);
});

Given("the caller holds the credential object of {string} in {string}", async function (this: SdkCallWorld, subject: string, org: string) {
  await holdCredential(this, apiBonesSdk, subject, org);
});

Given("the server refuses the next session request of the credential object as unauthenticated", async function (this: SdkCallWorld) {
  await this.provider.configure({ unauthenticated: 1 });
});

Given("the server refuses the next session request of the credential object and its renewed replay as unauthenticated", async function (this: SdkCallWorld) {
  await this.provider.configure({ unauthenticated: 2 });
});

Then("the credential object speaks for {string}", function (this: SdkCallWorld, subject: string) {
  speaksFor(this, subject);
});

When("a session over the credential object asks who the caller is through the SDK", async function (this: SdkCallWorld) {
  const sdk = await apiBonesSdk({ credential: heldCredential(this), onUnauthenticated: () => {} }, { baseUrl: this.provider.url });
  try {
    this.answeredSession = await sdk.sessionClient.whoAmI();
  } catch (error) {
    this.refusal = error;
  }
});

Then("the session over the credential object is answered", function (this: SdkCallWorld) {
  assert.ok(this.answeredSession !== undefined, `refused with ${String(this.refusal)}`);
});

Then("the session over the credential object is refused as unauthenticated", function (this: SdkCallWorld) {
  assert.equal((this.refusal as { platform?: string } | undefined)?.platform, "UNAUTHORIZED", `refused with ${String(this.refusal)}`);
});

Then(
  "the server saw the requests of the credential object carry {string} of {string} at the renewals {string}",
  async function (this: SdkCallWorld, subject: string, org: string, renewals: string) {
    await assertCarried(this, subject, org, renewals);
  },
);

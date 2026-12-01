// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_host_capability.feature`:
 * an export that keeps a value across calls needs the host's store, and a host
 * that supplies none is refused by the core before anything is sent. The
 * host here is a session that names no durable store, tab store, channel or
 * resume signal; the call is the generated `rememberWidget` of the test
 * service; the refusal renders through the package's own `formatError`.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import { renderedText } from "./sdk_error_catalogs.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

Given("the caller is anonymous on a host with no store", function (this: SdkCallWorld) {
  this.anonymous = true;
  this.hostBare = true;
});

When("the caller remembers the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  try {
    const sdk = this.opened ?? (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize }));
    this.opened = sdk;
    await sdk.widgetsClient.rememberWidget(id);
  } catch (error) {
    this.refusal = error;
  }
});

Then("the refusal names the capability {string}", function (this: SdkCallWorld, capability: string) {
  const refusal = this.refusal as { message?: string } | undefined;
  assert.ok(refusal, "the call was refused");
  assert.ok(refusal.message?.includes(capability), `refused with ${String(refusal.message)}`);
});

Then("the refusal renders as {string} in {string} and as {string} in {string}", async function (this: SdkCallWorld, first: string, firstLocale: string, second: string, secondLocale: string) {
  const inFirst = await renderedText(this, this.refusal, firstLocale);
  const inSecond = await renderedText(this, this.refusal, secondLocale);
  assert.equal(inFirst, first);
  assert.equal(inSecond, second);
});

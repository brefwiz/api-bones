// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_peer_opener.feature`:
 * the generated opener of the opener fixture answers the test service SDK.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { Given, Then, When } from "@cucumber/cucumber";
import { init, openSessionAs } from "@brefwiz/api-bones-test-service-opener";

import type { SdkCallWorld } from "./sdk_call.ts";
import { identityOfThisSdk } from "./sdk_client_header.ts";

/** What the Given steps of this feature hand the When that calls the SDK. */
interface PeerWorld extends SdkCallWorld {
  peerCredential?: Parameters<typeof openSessionAs>;
}

Given("a peer SDK caller {string} in {string}", async function (this: PeerWorld, subject: string, org: string) {
  await init();
  this.peerCredential = [this.provider.url, subject, org];
});

When("the caller asks the peer SDK who the caller is", async function (this: PeerWorld) {
  assert.ok(this.peerCredential, "a Given named the caller");
  const sdk = await openSessionAs(...this.peerCredential);
  this.answeredSession = await sdk.sessionClient.whoAmI();
});

Given("a peer credential of {string} in {string} at {string}", async function (this: PeerWorld, subject: string, org: string, baseUrl: string) {
  await init();
  this.peerCredential = [baseUrl, subject, org];
});

When("the caller opens the peer SDK on that credential", async function (this: PeerWorld) {
  assert.ok(this.peerCredential, "a Given named the credential");
  try {
    await openSessionAs(...this.peerCredential);
  } catch (error) {
    this.refusal = error;
  }
});

Then("the server read the bearer of {string} in {string} on {string}", async function (this: SdkCallWorld, subject: string, org: string, method: string) {
  // A bearer caller carries no session cookie, so the server answers none.
  assert.equal(this.answeredSession, "", `refused with ${String(this.refusal)}`);
  const last = (await this.provider.seen()).at(-1);
  assert.ok(last?.method.endsWith(`/${method}`), `the last request was ${String(last?.method)}`);
  // The header is compared without being rendered into the failure.
  assert.ok(last.authorization === `Bearer bones:${subject}:${org}:0`, `the request carried the bearer of "${subject}"`);
});

Then("the peer SDK named itself to the server as the SDK of this language", async function (this: SdkCallWorld) {
  assert.equal(this.answeredSession, "", `refused with ${String(this.refusal)}`);
  const named = (await this.provider.seen()).at(-1)?.clientSdk;
  assert.equal(named, identityOfThisSdk());
});

Then("the opener is refused with the platform code {string}", function (this: SdkCallWorld, platform: string) {
  assert.equal((this.refusal as { platform?: string } | undefined)?.platform, platform, `refused with ${String(this.refusal)}`);
});

Then("the opener package ships a module within 1 percent of the size it commits", function () {
  const opener = new URL("../../../../api-bones-test-service-opener-ts/", import.meta.url);
  const record = JSON.parse(readFileSync(new URL("sdk-size.json", opener), "utf8")) as { wasm: { raw: number } };
  const shipped = readFileSync(new URL("dist/generated-l2/api_bones_test_service_opener_bg.wasm", opener)).length;
  assert.ok(
    Math.abs(shipped - record.wasm.raw) * 100 <= record.wasm.raw,
    `the module ships ${shipped} bytes and sdk-size.json commits ${record.wasm.raw}`,
  );
});

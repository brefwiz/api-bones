// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_root_members.feature`:
 * the root module's function is a member of the entry's result. The outcome is
 * judged by the steps of `sdk_call.ts`.
 */

import { When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

When("the caller halves {int} through the SDK entry", async function (this: SdkCallWorld, value: number) {
  const sdk = await apiBonesSdk(this.session(), { baseUrl: "http://localhost" });
  this.staticAnswer = sdk.halved(value);
});

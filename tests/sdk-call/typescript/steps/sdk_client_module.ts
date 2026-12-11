// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_client_module.feature`:
 * the function of the test service's client module is a top-level export of its
 * package, and so is the class of a service client, which opens alone once the
 * SDK is initialised. The outcomes are judged by the steps of `sdk_call.ts`.
 */

import { Given, When } from "@cucumber/cucumber";
import { WidgetsClient, doubled, init } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

When("the caller doubles {int} through the SDK module", async function (this: SdkCallWorld, value: number) {
  await init();
  try {
    const answer = doubled(value);
    this.staticAnswer = answer;
  } catch (error) {
    this.refusal = error;
  }
});

Given("the caller has opened the widgets client alone", async function (this: SdkCallWorld) {
  await init();
  this.widgetsAlone = WidgetsClient.open(this.session(), { baseUrl: this.provider.url });
});

// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_call_env.feature`: the
 * caller passes no env. The outcome is judged by the steps of `sdk_call.ts`.
 */

import { When } from "@cucumber/cucumber";
import { envAnswer, init } from "@brefwiz/api-bones-test-service-opener";

import type { SdkCallWorld } from "./sdk_call.ts";

When("the caller asks the package a question that takes its env", async function (this: SdkCallWorld) {
  await init();
  const answer = envAnswer();
  this.staticAnswer = answer;
});

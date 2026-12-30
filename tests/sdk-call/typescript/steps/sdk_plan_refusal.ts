// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_plan_refusal.feature`:
 * a refusal of the widgets server for what the organization's plan is short of,
 * read from the error the SDK call raised.
 */

import assert from "node:assert/strict";

import { Given, Then } from "@cucumber/cucumber";
import type { BonesError } from "@brefwiz/api-bones-test-service-sdk";

import { refusalOf } from "./shared_steps.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

/** `bones.v1.PLAN_REQUIREMENT_KIND_LIMIT_REACHED`. */
const LIMIT_REACHED = 2;
/** A kind no reader of `bones.v1.PlanRequirement` knows. */
const UNKNOWN_KIND = 7;

Given(
  "the widgets server refuses the widget {string} as over the limit of {string} of the product {string} with {int} used of {int} and a Retry-After of {int} seconds",
  async function (this: SdkCallWorld, id: string, item: string, productCode: string, used: number, allowed: number, retryAfterSeconds: number) {
    await this.provider.configure({ widgets: { [id]: id }, refusedWidgets: { [id]: { code: "PLAN_LIMIT_REACHED", limit: { productCode, item, used, allowed, retryAfterSeconds } } } });
  },
);

Given(
  "the widgets server refuses the widget {string} with a plan requirement of an unknown kind and a Retry-After of {int} seconds",
  async function (this: SdkCallWorld, id: string, retryAfterSeconds: number) {
    const limit = { productCode: "scheduling", item: "seats", used: 5, allowed: 5, retryAfterSeconds, kind: UNKNOWN_KIND };
    await this.provider.configure({ widgets: { [id]: id }, refusedWidgets: { [id]: { code: "PLAN_LIMIT_REACHED", limit } } });
  },
);

const bonesErrorOf = (world: SdkCallWorld): BonesError => refusalOf(world) as unknown as BonesError;

Then("the refusal names no plan requirement and no wait", function (this: SdkCallWorld) {
  const error = bonesErrorOf(this);
  assert.equal(error.call.planRequirement, undefined, `refused with ${String(this.refusal)}`);
  assert.equal(error.retryAfterMs, null, `refused with ${String(this.refusal)}`);
});

Then("the refusal may not be retried", function (this: SdkCallWorld) {
  assert.equal(bonesErrorOf(this).retryable, false, `refused with ${String(this.refusal)}`);
});

Then(
  "the refusal names the reached limit of {string} of the product {string} with {int} used of {int}",
  function (this: SdkCallWorld, item: string, productCode: string, used: number, allowed: number) {
    const held = bonesErrorOf(this).call.planRequirement;
    assert.ok(held, `no plan requirement on ${String(this.refusal)}`);
    assert.deepEqual(
      { productCode: held.productCode, item: held.item, kind: held.kind, used: held.used, allowed: held.allowed },
      { productCode, item, kind: LIMIT_REACHED, used: BigInt(used), allowed: BigInt(allowed) },
    );
  },
);

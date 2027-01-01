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

Given(
  "the widgets server refuses the widget {string} as over a limit, also naming {string} of {string} with {int} missing units",
  async function (this: SdkCallWorld, id: string, code: string, emitter: string, missingUnits: number) {
    const limit = { productCode: "scheduling", item: "seats", used: 5, allowed: 5, retryAfterSeconds: 1 };
    await this.provider.configure({ widgets: { [id]: id }, refusedWidgets: { [id]: { code: "PLAN_LIMIT_REACHED", limit, further: { code, emitter, missingUnits } } } });
  },
);

const bonesErrorOf = (world: SdkCallWorld): BonesError => refusalOf(world) as unknown as BonesError;

/** The `position`th `ErrorInfo` of the refusal, each argument as its value alone. */
function infoOf(world: SdkCallWorld, position: number) {
  const info = bonesErrorOf(world).call.infos[position - 1];
  assert.ok(info, `no error info ${position} on ${String(world.refusal)}`);
  return { code: info.code, emitter: info.emitter, args: Object.fromEntries(Object.entries(info.args).map(([name, arg]) => [name, arg.value.value])) };
}

Then("the refusal carries {int} error infos", function (this: SdkCallWorld, count: number) {
  assert.equal(bonesErrorOf(this).call.infos.length, count, `refused with ${String(this.refusal)}`);
});

Then("error info {int} of the refusal is {string} of no emitter with no argument", function (this: SdkCallWorld, position: number, code: string) {
  assert.deepEqual(infoOf(this, position), { code, emitter: "", args: {} });
});

Then("error info {int} of the refusal is {string} of {string} with {int} as {string}", function (this: SdkCallWorld, position: number, code: string, emitter: string, value: number, name: string) {
  assert.deepEqual(infoOf(this, position), { code, emitter, args: { [name]: BigInt(value) } });
});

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

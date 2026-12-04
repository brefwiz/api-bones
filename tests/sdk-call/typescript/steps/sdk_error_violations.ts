// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_error_violations.feature`:
 * the field violations of a refusal of the widgets server, read from the error
 * the SDK call raised and rendered through the generated wrapper's
 * `formatError` and `loadErrorCatalog`.
 */

import assert from "node:assert/strict";

import { Given, Then } from "@cucumber/cucumber";
import { formatError, loadErrorCatalog } from "@brefwiz/api-bones-test-service-sdk";
import type { BonesError } from "@brefwiz/api-bones-test-service-sdk";

import { refusalOf } from "./shared_steps.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

type Detail = { field: string; rule: string; bound?: number } | { unreadable: true };

/** Scripts the widgets server to refuse `id` as invalid, with `violations` in order. */
async function refuse(world: SdkCallWorld, id: string, violations: Detail[]): Promise<void> {
  await world.provider.configure({ widgets: { [id]: id }, refusedWidgets: { [id]: { code: "VALIDATION_FAILED", violations } } });
}

Given(
  "the widgets server refuses the widget {string} as invalid for {string} under {string} of {int} and for {string} under {string}",
  async function (this: SdkCallWorld, id: string, field: string, rule: string, bound: number, otherField: string, otherRule: string) {
    await refuse(this, id, [
      { field, rule, bound },
      { field: otherField, rule: otherRule },
    ]);
  },
);

Given(
  "the widgets server refuses the widget {string} as invalid with an unreadable violation before one for {string} under {string}",
  async function (this: SdkCallWorld, id: string, field: string, rule: string) {
    await refuse(this, id, [{ unreadable: true }, { field, rule }]);
  },
);

const violationsOf = (world: SdkCallWorld): BonesError["violations"] => (refusalOf(world) as unknown as BonesError).violations;

Then("the refusal carries {int} violations", function (this: SdkCallWorld, count: number) {
  const held = violationsOf(this);
  assert.ok(Array.isArray(held), `the violations are no list: ${String(held)}`);
  assert.equal(held.length, count);
});

Then(
  "violation {int} names the field {string} and the rule {string} with the argument {string} of {int}",
  function (this: SdkCallWorld, position: number, field: string, rule: string, name: string, value: number) {
    const held = violationsOf(this)[position - 1];
    assert.ok(held, `no violation ${position}`);
    assert.deepEqual({ field: held.field, rule: held.rule, args: { ...held.args } }, { field, rule, args: { [name]: BigInt(value) } });
  },
);

Then("violation {int} names the field {string} and the rule {string} with no argument", function (this: SdkCallWorld, position: number, field: string, rule: string) {
  const held = violationsOf(this)[position - 1];
  assert.ok(held, `no violation ${position}`);
  assert.deepEqual({ field: held.field, rule: held.rule, args: { ...held.args } }, { field, rule, args: {} });
});

Then("the violation of the field {string} renders in {string} as {string}", async function (this: SdkCallWorld, field: string, locale: string, text: string) {
  const held = violationsOf(this).find((violation) => violation.field === field);
  assert.ok(held, `no violation of \`${field}\``);
  await loadErrorCatalog(locale);
  assert.equal(formatError(held, locale).text, text);
});

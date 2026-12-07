// SPDX-License-Identifier: MIT
import { Then, When } from "@cucumber/cucumber";
import assert from "node:assert/strict";

import type { SdkCallWorld } from "./sdk_call.ts";

const collected = new WeakMap<SdkCallWorld, number[]>();

When("the caller collects every item of the opened list", async function (this: SdkCallWorld) {
  assert.ok(this.list, "a Given opened the list");
  try {
    const numbers = await this.list.collectAll();
    collected.set(this, numbers.map((number) => number.value));
  } catch (error) {
    this.refusal = error;
  }
});

Then("the collected numbers are {string}", function (this: SdkCallWorld, expected: string) {
  assert.equal(collected.get(this)?.join(","), expected);
});

Then(
  "the collect is refused with a PageError of kind {string} after {int} pages and {int} items and answers no number",
  function (this: SdkCallWorld, kind: string, pages: number, items: number) {
    const refusal = this.refusal as { name?: string; kind?: string; deliveredPages?: number; deliveredItems?: number } | undefined;
    assert.deepEqual([refusal?.name, refusal?.kind, refusal?.deliveredPages, refusal?.deliveredItems], ["PageError", kind, pages, items]);
    assert.equal(collected.get(this), undefined);
  },
);

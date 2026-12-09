// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_typed_errors.feature`:
 * the arguments of a refusal of the widgets server, read through the typed
 * readers of the generated wrapper.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk, stockErrorCodeOf, stockErrorOverloadedArgs, stockErrorShortArgs, widgetErrorCodeOf, widgetErrorWidgetEmbargoedArgs, widgetErrorWidgetLockedArgs } from "@brefwiz/api-bones-test-service-sdk";

import { refusalOf } from "./shared_steps.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

Given(
  "the widgets server refuses the widget {string} as {string} from the emitter {string} missing {int} units",
  async function (this: SdkCallWorld, id: string, code: "SHORT", emitter: string, missingUnits: number) {
    await this.provider.configure({ widgets: { [id]: id }, refusedWidgets: { [id]: { code, emitter, missingUnits } } });
  },
);

Given(
  "the widgets server refuses the widget {string} as {string} from the emitter {string} over by {float} kilos",
  async function (this: SdkCallWorld, id: string, code: "OVERLOADED", emitter: string, excessKilos: number) {
    await this.provider.configure({ widgets: { [id]: id }, refusedWidgets: { [id]: { code, emitter, excessKilos } } });
  },
);

When("the caller asks for the widget {string} to read the refusal's arguments", async function (this: SdkCallWorld, id: string) {
  const sdk = await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize });
  try {
    this.widget = await sdk.widgetsClient.getWidget(id);
  } catch (error) {
    this.refusal = error;
  }
});

Then("the locked arguments read the holder {string}", function (this: SdkCallWorld, holder: string) {
  assert.deepEqual(widgetErrorWidgetLockedArgs(this.refusal), { holder });
});

Then("the embargoed arguments read the instant {int} seconds after the epoch", function (this: SdkCallWorld, seconds: number) {
  assert.deepEqual(widgetErrorWidgetEmbargoedArgs(this.refusal), { until: new Date(seconds * 1000) });
});

Then("the refusal {string} reads no typed arguments", function (this: SdkCallWorld, code: string) {
  assert.equal(refusalOf(this).code, code);
  assert.equal(widgetErrorWidgetLockedArgs(this.refusal), undefined);
  assert.equal(widgetErrorWidgetEmbargoedArgs(this.refusal), undefined);
});

Then("the short arguments read {int} missing units", function (this: SdkCallWorld, missingUnits: number) {
  assert.deepEqual(stockErrorShortArgs(this.refusal), { missingUnits: BigInt(missingUnits) });
});

Then("the overloaded arguments read {float} excess kilos", function (this: SdkCallWorld, excessKilos: number) {
  assert.deepEqual(stockErrorOverloadedArgs(this.refusal), { excessKilos });
});

Then("the refusal {string} reads no stock arguments", function (this: SdkCallWorld, code: string) {
  assert.equal(refusalOf(this).code, code);
  assert.equal(stockErrorShortArgs(this.refusal), undefined);
  assert.equal(stockErrorOverloadedArgs(this.refusal), undefined);
});

Then("the refusal reads the widget code {string}", function (this: SdkCallWorld, code: string) {
  assert.equal(widgetErrorCodeOf(this.refusal), code);
});

Then("the refusal reads no widget code", function (this: SdkCallWorld) {
  assert.equal(widgetErrorCodeOf(this.refusal), undefined);
});

Then("the refusal reads the stock code {string}", function (this: SdkCallWorld, code: string) {
  assert.equal(stockErrorCodeOf(this.refusal), code);
});

Then("the refusal reads no stock code", function (this: SdkCallWorld) {
  assert.equal(stockErrorCodeOf(this.refusal), undefined);
});

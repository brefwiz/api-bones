// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_error_catalogs.feature`
 * and `sdk_error_catalogs_loading.feature`: a refusal of the test service
 * rendered from the service's own catalogs through the generated wrapper's
 * `formatError` and `loadErrorCatalog`, and nothing else.
 *
 * Rendering and loading run on a module instance of the package that is
 * fresh for the scenario, so the locales it holds are the ones the scenario
 * loaded. A Node resolve hook (`module.register`) stamps that instance's
 * files and records every `error-catalogs/<emitter>/<locale>` chunk the
 * instance resolves; the loading contract judges the imports from that
 * record. No runtime member exists for observation.
 */

import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { MessageChannel, receiveMessageOnPort } from "node:worker_threads";
import type { MessagePort } from "node:worker_threads";
import { setImmediate as yieldToHook } from "node:timers/promises";

import { After, Before, Given, Then, When } from "@cucumber/cucumber";

import { importFreshInstance } from "../support/fresh-instance.ts";
import { settle } from "./sdk_call.ts";
import type { SdkCallWorld } from "./sdk_call.ts";
import type { CatalogPackage, CatalogsHeld, Rendered } from "./lane_support.ts";

Before({ tags: "@sdk-call" }, function (this: SdkCallWorld, { pickle }) {
  if (!pickle.uri.includes("sdk_error_catalogs")) return;
  this.catalogs.autoLoad = !pickle.uri.endsWith("sdk_error_catalogs_loading.feature");
});

After({ tags: "@sdk-call" }, function (this: SdkCallWorld) {
  this.catalogs.instance?.port.close();
  this.catalogs.instance = undefined;
});

// --- a fresh module instance of the package, and the record of its chunk imports ---

// The fresh instance comes from ../support/fresh-instance.ts; its hook posts each catalog chunk it resolves.

async function instanceOf(state: CatalogsHeld): Promise<NonNullable<CatalogsHeld["instance"]>> {
  if (state.instance === undefined) {
    const mark = `catalogs=${randomUUID()}`;
    const { port1, port2 } = new MessageChannel();
    port1.unref();
    const module = await importFreshInstance<CatalogPackage>(mark, port2);
    // A fresh instance holds its own wasm module; formatError is synchronous and needs it loaded.
    await module.init();
    state.instance = { module, port: port1, chunks: [] };
  }
  return state.instance;
}

/** The `<emitter>/<locale>` of each chunk the instance imported, counted. */
async function importedChunks(state: CatalogsHeld): Promise<Record<string, number>> {
  const instance = await instanceOf(state);
  await yieldToHook();
  for (let message = receiveMessageOnPort(instance.port); message !== undefined; message = receiveMessageOnPort(instance.port)) {
    instance.chunks.push(message.message as string);
  }
  const counts: Record<string, number> = {};
  for (const url of instance.chunks) {
    const named = /\/error-catalogs\/([^/]+)\/([^/]+?)\.generated\./.exec(url);
    if (named === null) continue;
    const key = `${named[1]}/${named[2]}`;
    counts[key] = (counts[key] ?? 0) + 1;
  }
  return counts;
}

// --- the fixture's own catalog, read at judgement ---

const CATALOGS = new URL("../../../l2/catalogs/errors/", import.meta.url);

/** The fixture catalog's title of `code` in `locale`, with the holder put in. */
function catalogTitle(code: string, locale: string, holder: string): string {
  const catalog = JSON.parse(readFileSync(new URL(`${locale}.json`, CATALOGS), "utf8")) as Record<string, string>;
  const pattern = catalog[`api-bones-test-service.errors.${code}.title`];
  assert.ok(pattern !== undefined, `the fixture catalog of ${locale} has no title for ${code}`);
  return pattern.replaceAll("{holder}", holder);
}

// --- scripting the refusals ---

async function refuseWidget(world: SdkCallWorld, id: string, refusal: { code: string; holder?: string; until?: string }): Promise<void> {
  await world.provider.configure({ widgets: { [id]: id }, refusedWidgets: { [id]: refusal } });
}

Given(
  "the widgets server refuses the widget {string} as {string} with the holder {string}",
  async function (this: SdkCallWorld, id: string, code: string, holder: string) {
    await refuseWidget(this, id, { code, holder });
  },
);

Given(
  "the widgets server refuses the widget {string} as {string} until {string}",
  async function (this: SdkCallWorld, id: string, code: string, until: string) {
    await refuseWidget(this, id, { code, until });
  },
);

Given("the widgets server refuses the widget {string} as {string}", async function (this: SdkCallWorld, id: string, code: string) {
  await refuseWidget(this, id, { code });
});

// --- the refusal ---

Then(
  "the call is refused with the code {string} from the emitter {string} with the platform code {string} and the Connect code {string}",
  function (this: SdkCallWorld, code: string, emitter: string, platform: string, connectCode: string) {
    const refusal = this.refusal as { code?: string; emitter?: string; platform?: string; connectCode?: string } | undefined;
    assert.ok(refusal, "the call was refused");
    assert.deepEqual(
      { code: refusal.code, emitter: refusal.emitter, platform: refusal.platform, connectCode: refusal.connectCode },
      { code, emitter, platform, connectCode },
    );
  },
);

// --- rendering ---

/**
 * Renders `refusal` in `locale` through the package's own `formatError`, on the
 * scenario's fresh instance. The refusal is the value the SDK call raised,
 * handed in by the step so the rendering is the answer to that call.
 */
async function render(world: SdkCallWorld, refusal: unknown, locale: string, timeZone?: string): Promise<CatalogsHeld["rendering"]> {
  assert.ok(refusal, "the call was refused");
  const state = world.catalogs;
  const { module } = await instanceOf(state);
  if (state.autoLoad) await module.loadErrorCatalog(locale);
  const answered = await settle(
    Promise.resolve().then(() =>
      timeZone === undefined ? module.formatError(refusal as never, locale) : module.formatError(refusal as never, locale, { timeZone }),
    ),
  );
  state.rendering = answered.ok ? { ok: true, value: answered.value as Rendered } : answered;
  return state.rendering;
}

/** The text `refusal` renders as in `locale`, through the package's own `formatError`. */
export async function renderedText(world: SdkCallWorld, refusal: unknown, locale: string): Promise<string> {
  const rendering = await render(world, refusal, locale);
  assert.ok(rendering?.ok, `the refusal rendered: ${String(rendering && !rendering.ok ? rendering.error : "no rendering")}`);
  return rendering.value.text;
}

Then("the refusal renders in {string} as {string} with the hint {string}", async function (this: SdkCallWorld, locale: string, text: string, hint: string) {
  const rendering = await render(this, this.refusal, locale);
  assert.ok(rendering?.ok, `the refusal rendered: ${String(rendering && !rendering.ok ? rendering.error : "no rendering")}`);
  assert.equal(rendering.value.text, text);
  assert.equal(rendering.value.hint, hint);
});

Then("the refusal renders in {string} as {string} with no hint", async function (this: SdkCallWorld, locale: string, text: string) {
  const rendering = await render(this, this.refusal, locale);
  assert.ok(rendering?.ok, `the refusal rendered: ${String(rendering && !rendering.ok ? rendering.error : "no rendering")}`);
  assert.equal(rendering.value.text, text);
  assert.equal(rendering.value.hint, undefined);
});

Then(
  "the refusal renders in {string} in the time zone {string} as {string} with no hint",
  async function (this: SdkCallWorld, locale: string, timeZone: string, text: string) {
    const rendering = await render(this, this.refusal, locale, timeZone);
    assert.ok(rendering?.ok, `the refusal rendered: ${String(rendering && !rendering.ok ? rendering.error : "no rendering")}`);
    assert.equal(rendering.value.text, text);
    assert.equal(rendering.value.hint, undefined);
  },
);

Then(
  "the refusal renders in {string} as the catalog title of {string} with the holder {string}",
  async function (this: SdkCallWorld, locale: string, code: string, holder: string) {
    const rendering = await render(this, this.refusal, locale);
    assert.ok(rendering?.ok, `the refusal rendered: ${String(rendering && !rendering.ok ? rendering.error : "no rendering")}`);
    assert.equal(rendering.value.text, catalogTitle(code, locale, holder));
  },
);

Then("rendering the refusal in {string} is refused with the rule {string}", async function (this: SdkCallWorld, locale: string, rule: string) {
  const rendering = await render(this, this.refusal, locale);
  assert.ok(rendering && !rendering.ok, "the rendering was refused");
  const refused = rendering.error as { name?: string; rule?: string };
  assert.equal(refused.name, "FormatErrorOptionError");
  assert.equal(refused.rule, rule);
});

// --- loading ---

When("the caller loads the error catalog {string}", async function (this: SdkCallWorld, locale: string) {
  const { module } = await instanceOf(this.catalogs);
  const answered = await settle(module.loadErrorCatalog(locale));
  this.catalogs.loaded = answered.ok ? { ok: true } : answered;
  assert.ok(answered.ok, `the load was refused: ${String(answered.ok ? "" : answered.error)}`);
});

When("the caller loads the error catalog {string} twice at once", async function (this: SdkCallWorld, locale: string) {
  const { module } = await instanceOf(this.catalogs);
  const answers = await Promise.all([settle(module.loadErrorCatalog(locale)), settle(module.loadErrorCatalog(locale))]);
  for (const answered of answers) assert.ok(answered.ok, `a load was refused: ${String(answered.ok ? "" : answered.error)}`);
  this.catalogs.loaded = { ok: true };
});

// --- the chunks imported ---

Then("no catalog chunk was imported", async function (this: SdkCallWorld) {
  assert.deepEqual(await importedChunks(this.catalogs), {});
});

Then(
  "the catalog chunks imported are the {string} and {string} chunks of {string} and nothing else",
  async function (this: SdkCallWorld, bones: string, service: string, locale: string) {
    assert.deepEqual(await importedChunks(this.catalogs), { [`${bones}/${locale}`]: 1, [`${service}/${locale}`]: 1 });
  },
);

Then("each catalog chunk of {string} was imported once", async function (this: SdkCallWorld, locale: string) {
  assert.deepEqual(await importedChunks(this.catalogs), { [`bones/${locale}`]: 1, [`api-bones-test-service/${locale}`]: 1 });
});

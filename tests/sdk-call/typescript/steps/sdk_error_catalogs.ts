// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_error_catalogs.feature`
 * and `sdk_error_catalogs_loading.feature`: a refusal of the test service
 * rendered from the service's own catalogs through the generated wrapper's
 * `formatError` and `loadErrorCatalog`, and nothing else.
 *
 * Rendering and loading run on a module instance of the package that is
 * fresh for the scenario, so the locales it holds are the ones the scenario
 * loaded. `freshInstance` reports every module the instance imports below its
 * entry; the loading contract judges the `error-catalogs/<emitter>/<locale>`
 * chunks among them. No runtime member exists for observation.
 *
 * A load that has to stay pending is held at its chunks: each held chunk
 * awaits the hold before it evaluates, so the load cannot settle until the
 * step releases it, however the event loop is scheduled.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";

import { After, Before, Given, Then, When } from "@cucumber/cucumber";

import { freshInstance } from "@brefwiz/fresh-instance";
import { settle } from "./sdk_call.ts";
import type { SdkCallWorld } from "./sdk_call.ts";
import type { CatalogPackage, CatalogsHeld, Rendered } from "./lane_support.ts";

Before({ tags: "@sdk-call" }, function (this: SdkCallWorld, { pickle }) {
  if (!pickle.uri.includes("sdk_error_catalogs")) return;
  this.catalogs.autoLoad = !pickle.uri.endsWith("sdk_error_catalogs_loading.feature");
});

// --- a fresh module instance of the package, and the record of its chunk imports ---

/** The URL of a locale chunk: its emitter, then its locale. */
const CHUNK = /\/error-catalogs\/([^/]+)\/([^/]+?)\.generated\./;

/** Held chunks: `chunks` counts them, `release` lets them evaluate. */
interface ChunkHold {
  readonly release: () => void;
  /** Releases the chunks and takes the hook out. */
  readonly end: () => void;
  chunks: number;
}

const HOLD = "api-bones.catalog-chunk-hold";
let chunkHold: ChunkHold | undefined;

/** Holds every chunk of `locale` loaded from now on. */
function holdChunksOf(locale: string): void {
  const { promise, resolve } = Promise.withResolvers<void>();
  (globalThis as Record<symbol, unknown>)[Symbol.for(HOLD)] = promise;
  const hooks = registerHooks({
    load(url, context, nextLoad) {
      const loaded = nextLoad(url, context);
      if (CHUNK.exec(url)?.[2] !== locale) return loaded;
      hold.chunks += 1;
      const source = typeof loaded.source === "string" ? loaded.source : new TextDecoder().decode(loaded.source as Uint8Array);
      return { ...loaded, source: `await globalThis[Symbol.for("${HOLD}")];\n${source}`, shortCircuit: true };
    },
  });
  const hold: ChunkHold = {
    release: resolve,
    end: () => {
      resolve();
      hooks.deregister();
    },
    chunks: 0,
  };
  chunkHold = hold;
}

After({ tags: "@sdk-call" }, function () {
  chunkHold?.end();
  chunkHold = undefined;
});

async function instanceOf(this: SdkCallWorld): Promise<CatalogPackage> {
  if (this.catalogModule === undefined) {
    this.catalogModule = await freshInstance<CatalogPackage>("@brefwiz/api-bones-test-service-sdk", {
      onImport: (url) => this.catalogImports.push(url),
    });
    // A fresh instance holds its own wasm module; formatError is synchronous and needs it loaded.
    await this.catalogModule.init();
  }
  return this.catalogModule;
}

/** The `<emitter>/<locale>` of each chunk the instance imported, counted. */
async function importedChunks(world: SdkCallWorld): Promise<Record<string, number>> {
  await instanceOf.call(world);
  const counts: Record<string, number> = {};
  for (const url of world.catalogImports) {
    const named = CHUNK.exec(url);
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
  const module = await instanceOf.call(world);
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
  const module = await instanceOf.call(this);
  const answered = await settle(module.loadErrorCatalog(locale));
  this.catalogs.loaded = answered.ok ? { ok: true } : answered;
  assert.ok(answered.ok, `the load was refused: ${String(answered.ok ? "" : answered.error)}`);
});

Given("the caller is loading the error catalog {string}", async function (this: SdkCallWorld, locale: string) {
  const module = await instanceOf.call(this);
  holdChunksOf(locale);
  this.catalogs.pending = settle(module.loadErrorCatalog(locale));
});

When("the caller loads the error catalog {string} while that load is pending", async function (this: SdkCallWorld, locale: string) {
  const module = await instanceOf.call(this);
  const first = this.catalogs.pending;
  const hold = chunkHold;
  assert.ok(first && hold, "a Given started a load held at its chunks");
  const second = settle(module.loadErrorCatalog(locale));
  const idle = Symbol("pending");
  for (const load of [first, second]) {
    assert.equal(await Promise.race([load, Promise.resolve(idle)]), idle, "both loads are pending at once");
  }
  hold.release();
  const answers = await Promise.all([first, second]);
  assert.ok(hold.chunks > 0, "the loads waited on held chunks");
  for (const answered of answers) assert.ok(answered.ok, `a load was refused: ${String(answered.ok ? "" : answered.error)}`);
  this.catalogs.loaded = { ok: true };
});

// --- the chunks imported ---

Then("no catalog chunk was imported", async function (this: SdkCallWorld) {
  assert.deepEqual(await importedChunks(this), {});
});

Then(
  "the catalog chunks imported are the {string} and {string} chunks of {string} and nothing else",
  async function (this: SdkCallWorld, bones: string, service: string, locale: string) {
    assert.deepEqual(await importedChunks(this), { [`${bones}/${locale}`]: 1, [`${service}/${locale}`]: 1 });
  },
);

Then("each catalog chunk of {string} was imported once", async function (this: SdkCallWorld, locale: string) {
  assert.deepEqual(await importedChunks(this), { [`bones/${locale}`]: 1, [`api-bones-test-service/${locale}`]: 1 });
});

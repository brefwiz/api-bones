// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/features/connect_tree_shaking.feature`.
 *
 * Bundles the built package the way a browser consumer's bundler does, with
 * the peer dependencies left to the consumer, and reads the result back.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { Given, Then, When, World } from "@cucumber/cucumber";
import { create } from "@bufbuild/protobuf";
import { ConnectError, Code } from "@connectrpc/connect";
import { rolldown } from "rolldown";

import {
  DEFAULT_LOCALE,
  FieldDefinitionSchema,
  UI_LOCALES,
  isReplayableTransportFailure,
  itemErrorToConnect,
  localize,
  validateDefinition,
} from "@brefwiz/api-bones-connect";
import { serverPushbackMs } from "@brefwiz/api-bones-connect/retry";
import { configureConnectTransport } from "@brefwiz/api-bones-connect/web";

import { policy } from "./csrf_fixtures.ts";

const ENTRY_SPECIFIER: Readonly<Record<string, string>> = {
  root: "@brefwiz/api-bones-connect",
  retry: "@brefwiz/api-bones-connect/retry",
  web: "@brefwiz/api-bones-connect/web",
};
const dist = dirname(fileURLToPath(import.meta.resolve(ENTRY_SPECIFIER.root!)));
const FIELD_VALIDATION_MODULES = ["currency-codes", "validator", "@fhir-toolkit/ucum", "dist/fields.js"];
const ERROR_DECODER_MODULES = ["dist/error-info.js", "dist/error-localization.js"];
const CATALOGS = resolve(dirname(fileURLToPath(import.meta.url)), "../../../api-bones-i18n/catalogs/errors");
// One title per locale that no other locale shares.
const DISTINCTIVE_KEY = "bones.errors.RATE_LIMITED.title";
const PEERS = [/^@connectrpc\//, /^@bufbuild\//, /^@opentelemetry\//, /^@brefwiz\/spiffe-client/];

interface TreeShakingWorld extends World {
  page?: string;
  bundle?: { code: string; modules: string[] };
}

Given(
  "a page that imports only {string} from the {string} entry",
  function (this: TreeShakingWorld, exported: string, entry: string) {
    const specifier = ENTRY_SPECIFIER[entry];
    assert.ok(specifier, `the contract names an entry this step cannot resolve: ${entry}`);
    const file = fileURLToPath(import.meta.resolve(specifier));
    this.page = `import { ${exported} } from ${JSON.stringify(file)}; globalThis.page = ${exported};`;
  },
);

When("the page is bundled for the browser", async function (this: TreeShakingWorld) {
  const id = "\0page";
  const source = this.page ?? "";
  const build = await rolldown({
    input: id,
    external: PEERS,
    platform: "browser",
    logLevel: "silent",
    plugins: [
      {
        name: "page",
        resolveId: (specifier: string) => (specifier === id ? id : null),
        load: (specifier: string) => (specifier === id ? source : null),
      },
    ],
  });
  const { output } = await build.generate({ format: "esm", minify: true });
  this.bundle = { code: output[0].code, modules: output[0].moduleIds };
});

Then("the bundle carries none of the field-validation data", function (this: TreeShakingWorld) {
  const modules = this.bundle?.modules ?? [];
  for (const name of FIELD_VALIDATION_MODULES) {
    assert.deepEqual(modules.filter((id) => id.includes(name)), [], `${name} leaked into the bundle`);
  }
});

Then("the bundle carries none of the error decoders", function (this: TreeShakingWorld) {
  const modules = this.bundle?.modules ?? [];
  for (const name of ERROR_DECODER_MODULES) {
    assert.deepEqual(modules.filter((id) => id.includes(name)), [], `${name} leaked into the bundle`);
  }
});

Then("the bundle imports nothing from Connect or protobuf", function (this: TreeShakingWorld) {
  assert.doesNotMatch(this.bundle?.code ?? "", /["']@(connectrpc|bufbuild)\//);
});

Then("the bundle is smaller than {int} bytes", function (this: TreeShakingWorld, ceiling: number) {
  const size = Buffer.byteLength(this.bundle?.code ?? "");
  process.stderr.write(`tree-shaking: bundle=${size} ceiling=${ceiling}\n`);
  assert.ok(size < ceiling, `the bundle is ${size} bytes, not under ${ceiling}`);
});

Then("the bundle carries the field-validation data", function (this: TreeShakingWorld) {
  const { code, modules } = this.bundle ?? { code: "", modules: [] };
  assert.ok(modules.some((id) => id.includes("currency-codes")), "currency-codes is missing from the bundle");
  const data = (createRequire(resolve(dist, "index.js"))("currency-codes") as { data: { currency: string }[] }).data;
  assert.ok(code.includes(data[0].currency), "the currency table is missing from the bundle");
});

Then("the replay check still treats an unavailable failure as replayable", function () {
  const replayable = isReplayableTransportFailure(new ConnectError("dropped", Code.Unavailable));
  assert.equal(replayable, true);
});

Then("the browser transport still builds a callable transport", function () {
  const transport = configureConnectTransport({ baseUrl: "https://app.example.com/itinerwiz", profile: "webapp", policy });
  assert.equal(typeof transport.unary, "function");
});

Then("the field-validation API still reports a malformed definition key", function () {
  const violations = validateDefinition(create(FieldDefinitionSchema, { key: "Not A Slug" }));
  assert.ok(violations.some((violation) => violation.field === "/key"));
});

const titleIn = (locale: string): string =>
  (JSON.parse(readFileSync(resolve(CATALOGS, `${locale}.json`), "utf8")) as Record<string, string>)[DISTINCTIVE_KEY]!;

Then("the bundle carries the English platform error strings", function (this: TreeShakingWorld) {
  const { code, modules } = this.bundle ?? { code: "", modules: [] };
  assert.ok(modules.some((id) => id.includes("error-catalogs/en.generated")), "the English catalog is missing from the bundle");
  assert.ok(code.includes(titleIn(DEFAULT_LOCALE)), "the English strings are missing from the bundle");
});

Then("the bundle carries no other UI locale's error strings", function (this: TreeShakingWorld) {
  const { code, modules } = this.bundle ?? { code: "", modules: [] };
  const others = UI_LOCALES.filter((locale) => locale !== DEFAULT_LOCALE);
  assert.equal(others.length, 29);
  for (const locale of others) {
    assert.deepEqual(
      modules.filter((id) => id.includes(`error-catalogs/${locale}.generated`)),
      [],
      `the ${locale} catalog module leaked into the bundle`,
    );
    assert.ok(!code.includes(titleIn(locale)), `the ${locale} strings leaked into the bundle`);
  }
});

Then("the bundle carries no catalog loader table", function (this: TreeShakingWorld) {
  const modules = this.bundle?.modules ?? [];
  assert.deepEqual(modules.filter((id) => id.includes("error-catalogs/loaders.generated")), [], "the catalog loader table leaked into the bundle");
});

Then("the retry helper still reads the server pushback", function () {
  const failure = new ConnectError("slow down", Code.ResourceExhausted, new Headers({ "retry-after": "2" }));
  assert.equal(serverPushbackMs(failure), 2000);
});

Then("the error renderer still renders English text", function () {
  const rendered = localize(new ConnectError("dropped", Code.NotFound), "en");
  assert.equal(rendered.text, "Not found");
});

Then("the batch primitives still turn an item error into a Connect error", function () {
  const failure = itemErrorToConnect({ code: "not_found", message: "gone", info: { code: "GRANT_MISSING", emitter: "itinerwiz" } });
  assert.equal(failure.code, Code.NotFound);
  assert.equal(failure.details.length, 1);
});

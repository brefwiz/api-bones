// SPDX-License-Identifier: MIT
// node scripts/sdk-bundle-probe.mjs <consumer-dir> <tool-dir>
//
// Bundles the installed test-service wrapper as a browser app would, once for
// one client alone and once for the whole SDK, and fails when the single-client
// bundle carries another class, or another class's schema, finalizer or
// wasm-bindgen glue class. The bundler comes from
// <tool-dir>'s locked install; the bundled modules resolve from <consumer-dir>.
//
// node scripts/sdk-bundle-probe.mjs --bundle <entry> <tool-dir> <exported>
//
// Prints the browser bundle of the export clause `<exported>` of the module at
// <entry>, resolving the bundled modules from the directory of <entry>, and
// checks nothing: the steps of the sdk-call lane read what a bundle carries
// from it.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";

import { bundleOf } from "./sdk-bundle.mjs";

const bundling = process.argv[2] === "--bundle";
const consumer = resolve(process.argv[bundling ? 3 : 2]);
const tools = resolve(process.argv[bundling ? 4 : 3]);
const { build } = createRequire(join(tools, "package.json"))("esbuild");

if (bundling) {
  const text = await bundleOf({ build }, consumer, dirname(consumer), process.argv[5]);
  await new Promise((done) => process.stdout.write(text, done));
  process.exit(0);
}

const entry = join(consumer, "node_modules/@brefwiz/api-bones-test-service-sdk/dist/generated-l2/index.js");

const bundle = (exported) => bundleOf({ build }, entry, consumer, exported);

// A bundled class is `var Name = class` or, when it names itself, `class _Name`.
const declared = (name) => new RegExp(`\\b(?:class _?|var )${name}\\b`);
const finalizers = (text) => [...new Set(text.match(/\b\w+Finalizer\b/g))].sort();

// The wasm-bindgen glue classes the bundle declares.
const glueClasses = (text) =>
  [...new Set([...text.matchAll(/\b(?:var (\w+) = class\b|class _?(\w+))/g)].map((m) => m[1] ?? m[2]))]
    .filter((name) => name.startsWith("api_bones__"))
    .sort();

// What the widgets client reaches: itself and the objects its methods answer.
const reached = ["WidgetsClient", "LabelWatch", "WidgetView", "Label"];
const others = [
  ...["NumbersClient", "EventsClient", "SessionClient", "LobbyClient", "DeskClient", "HeldCredential", "PinnedCredential", "SqlSession"].map(declared),
  ...[
    "ClampArgs",
    "ConnectSqlArgs",
    "DoubledArgs",
    "EightFields",
    "HoldCredentialArgs",
    "HoldPinnedCredentialArgs",
    "ListNumbersArgs",
    "NumbersOptions",
    "QuerySqlArgs",
    "RepinArgs",
    "SqlCells",
    "SqlOutcome",
  ].map((name) => new RegExp(`\\b${name}Schema\\b`)),
];

// The patterns must find what they look for, or the absence below proves nothing.
const whole = await bundle("*");
for (const pattern of others) assert.match(whole, pattern, `${pattern} is not in the bundle of the whole SDK`);
for (const name of reached) assert.match(whole, declared(name), `${name} is not in the bundle of the whole SDK`);

const alone = await bundle("{ WidgetsClient }");
assert.match(alone, declared("WidgetsClient"));
// Every kept name goes in one message; an assertion on the bundle would print the bundle instead.
const own = reached.slice(1).map((name) => `${name}Finalizer`).sort();
const kept = [
  ...others.flatMap((pattern) => alone.match(pattern) ?? []),
  ...finalizers(alone).filter((name) => !own.includes(name)),
];
assert.ok(kept.length === 0, `kept in the bundle of WidgetsClient alone: ${kept.join(", ")}`);

assert.ok(finalizers(whole).length > own.length, "the whole SDK has no finalizer the widgets client lacks");
assert.deepEqual(finalizers(alone), own, "WidgetsClient alone carries the finalizers of its own objects");

// Their classes, and the handle class of each of their list, stream and batch methods.
const handles = [
  "WidgetView__watch",
  "WidgetsClient__batch_get_widgets",
  "WidgetsClient__list_widget_parts",
  "WidgetsClient__watch_view",
].map((method) => `${method}__Handle`);
const ownGlue = [...reached, ...handles].map((name) => `api_bones__${name}`).sort();
for (const name of [...ownGlue, "api_bones__NumbersClient__list__Handle", "api_bones__EventsClient__watch__Handle"]) {
  assert.ok(glueClasses(whole).includes(name), `${name} is not a glue class of the whole SDK`);
}
assert.ok(glueClasses(whole).length > ownGlue.length, "the whole SDK has no glue class the widgets client lacks");
assert.deepEqual(glueClasses(alone), ownGlue, "WidgetsClient alone carries the glue classes of its own objects");

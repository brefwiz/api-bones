// SPDX-License-Identifier: MIT
// node scripts/sdk-bundle-probe.mjs <consumer-dir> <tool-dir>
//
// Bundles the installed test-service wrapper as a browser app would, once for
// one client alone and once for every client, and fails when the single-client
// bundle carries another client class or its schemas. The bundler comes from
// <tool-dir>'s locked install; the bundled modules resolve from <consumer-dir>.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";

const consumer = resolve(process.argv[2]);
const tools = resolve(process.argv[3]);
const { build } = createRequire(join(tools, "package.json"))("esbuild");
const entry = join(consumer, "node_modules/@brefwiz/api-bones-test-service-sdk/dist/generated-l2/index.js");

async function bundle(names) {
  const result = await build({
    stdin: { contents: `export { ${names.join(", ")} } from ${JSON.stringify(entry)};`, resolveDir: consumer },
    bundle: true,
    format: "esm",
    platform: "browser",
    target: "es2022",
    packages: "external",
    write: false,
  });
  return result.outputFiles[0].text;
}

const clients = ["WidgetsClient", "NumbersClient", "EventsClient", "SessionClient"];
const others = [...clients.slice(1).map((name) => new RegExp(`class _?${name}\\b`)), /\bNumbersOptionsSchema\b/];

// The patterns must find what they look for, or the absence below proves nothing.
const whole = await bundle(clients);
for (const pattern of others) assert.match(whole, pattern, `${pattern} is not in the bundle of every client`);

const alone = await bundle(["WidgetsClient"]);
assert.match(alone, /class _?WidgetsClient\b/);
for (const pattern of others) assert.doesNotMatch(alone, pattern, `${pattern} is in the bundle of WidgetsClient alone`);

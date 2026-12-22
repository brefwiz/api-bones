// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/features/generated_package_build.feature`.
 *
 * Builds a copy of the generated test-service package whose glue imports a
 * snippet, with the package's own `build` script, and calls the built copy.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { After, Given, Then, When, World } from "@cucumber/cucumber";

const GLUE = "api_bones_test_service_l2.js";
const DECLARATIONS = "api_bones_test_service_l2.d.ts";
const SNIPPET = join("snippets", "probe-0000", "inline0.js");
const PACKAGE = join(
  dirname(fileURLToPath(import.meta.resolve("@brefwiz/api-bones-test-service-sdk"))),
  "../..",
);

interface BuildWorld extends World {
  copy?: string;
  echo?: { name: string; note: string };
}

After(function (this: BuildWorld) {
  if (this.copy !== undefined) rmSync(this.copy, { recursive: true, force: true });
});

Given(
  "a generated SDK package whose module imports a JavaScript snippet, built with its own build script",
  { timeout: 120_000 },
  function (this: BuildWorld) {
    // Inside the package, so that the copy resolves the package's dependencies.
    this.copy = mkdtempSync(join(PACKAGE, ".snippet-copy-"));
    for (const entry of ["package.json", "tsconfig.json", "src"]) {
      cpSync(join(PACKAGE, entry), join(this.copy, entry), { recursive: true });
    }
    const generated = join(this.copy, "src/generated");
    mkdirSync(dirname(join(generated, SNIPPET)), { recursive: true });
    writeFileSync(join(generated, SNIPPET), "export function probe() {}\n");
    const glue = join(generated, GLUE);
    writeFileSync(glue, `import { probe } from "./${SNIPPET}";\nprobe();\n${readFileSync(glue, "utf8")}`);
    execFileSync("npm", ["run", "build"], { cwd: this.copy, stdio: "inherit" });
  },
);

When(
  "the built package echoes the name {string} with the note {string}",
  async function (this: BuildWorld, name: string, note: string) {
    const entry = pathToFileURL(join(this.copy!, "dist/generated-l2/index.js")).href;
    const sdk = await import(entry) as typeof import("@brefwiz/api-bones-test-service-sdk");
    await sdk.init();
    this.echo = sdk.echoFields(name, 7, true, 2.5, -42n, note, -3, 9007199254740993n);
  },
);

Then(
  "the echoed answer reads the name {string} and the note {string}",
  function (this: BuildWorld, name: string, note: string) {
    assert.equal(this.echo?.name, name);
    assert.equal(this.echo?.note, note);
  },
);

Then("the built package holds the snippet beside its module", function (this: BuildWorld) {
  const built = readFileSync(join(this.copy!, "dist/generated-l2", SNIPPET), "utf8");
  assert.equal(built, "export function probe() {}\n");
});

Then("the built package holds the glue declarations beside its module", function (this: BuildWorld) {
  const built = readFileSync(join(this.copy!, "dist/generated-l2", DECLARATIONS), "utf8");
  assert.equal(built, readFileSync(join(this.copy!, "src/generated", DECLARATIONS), "utf8"));
});

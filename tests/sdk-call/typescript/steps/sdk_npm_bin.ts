// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_npm_bin.feature`: the
 * opener fixture's package is packed, the tarball installed in a project of its
 * own, and its bin run by name.
 */

import assert from "node:assert/strict";
import { execFileSync, spawnSync, type SpawnSyncReturns } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { AfterAll, Then, When } from "@cucumber/cucumber";

import type { SdkCallWorld } from "./sdk_call.ts";

const LANE = fileURLToPath(new URL("..", import.meta.url));
const PACKAGE = fileURLToPath(new URL("../../../../api-bones-test-service-opener-ts", import.meta.url));

type BinWorld = SdkCallWorld & { ran?: SpawnSyncReturns<string> };

let installed: string | undefined;

/** A project holding the packed package. It sits under the lane, so the peer dependencies resolve to the lane's. */
export function install(): string {
  if (installed !== undefined) return installed;
  const project = mkdtempSync(join(LANE, ".packed-"));
  installed = project;
  writeFileSync(join(project, "package.json"), '{"private":true}\n');
  execFileSync("npm", ["pack", PACKAGE, "--pack-destination", project], { stdio: "pipe" });
  const tarball = readdirSync(project).find((file) => file.endsWith(".tgz"));
  assert.ok(tarball, "npm pack wrote a tarball");
  execFileSync("npm", ["install", "--no-audit", "--no-fund", "--no-package-lock", "--legacy-peer-deps", `./${tarball}`], {
    cwd: project,
    stdio: "pipe",
  });
  return project;
}

AfterAll(function () {
  if (installed !== undefined) rmSync(installed, { recursive: true, force: true });
});

When("the caller runs the echo bin with {string}", { timeout: 120_000 }, function (this: BinWorld, line: string) {
  const args = line.split(" ").filter((arg) => arg !== "");
  this.ran = spawnSync("npx", ["--no-install", "api-bones-test-echo", ...args], { cwd: install(), encoding: "utf8" });
});

Then("the bin exits with {int}", function (this: BinWorld, code: number) {
  assert.equal(this.ran?.status, code, this.ran?.stderr);
});

Then("the bin writes {string} to stdout", function (this: BinWorld, text: string) {
  assert.ok(this.ran?.stdout.split("\n").includes(text), this.ran?.stdout);
});

Then("the bin writes {string} to stderr", function (this: BinWorld, text: string) {
  assert.ok(this.ran?.stderr.includes(text), this.ran?.stderr);
});

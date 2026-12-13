// SPDX-License-Identifier: MIT
/** The SDK a call says it is, as the server sees it. */

import { Then } from "@cucumber/cucumber";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import type { SdkCallWorld } from "./sdk_call.ts";

async function lastNamed(world: SdkCallWorld): Promise<string | undefined> {
  return (await world.provider.seen()).at(-1)?.clientSdk;
}

const TESTS = new URL("../../../", import.meta.url);

/** The identity of the test service SDK: its package's version and its core crate's. */
export function identityOfThisSdk(): string {
  const manifest = new URL("../api-bones-test-service-sdk-ts/package.json", TESTS);
  const { version } = JSON.parse(readFileSync(manifest, "utf8")) as { version: string };
  const core = /^version = "([^"]+)"/m.exec(readFileSync(new URL("l2/Cargo.toml", TESTS), "utf8"))?.[1];
  assert.ok(core, "the core crate states its version");
  return `typescript/${version};core=${core};runtime=node`;
}

Then("the last request the server saw named the SDK of this language", async function (this: SdkCallWorld) {
  assert.equal(await lastNamed(this), identityOfThisSdk());
});

Then("the last request the server saw named its SDK {string}", async function (this: SdkCallWorld, value: string) {
  assert.equal(await lastNamed(this), value);
});

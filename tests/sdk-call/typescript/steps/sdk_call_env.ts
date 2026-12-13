// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_call_env.feature`: the
 * caller passes no env, at most the cookie jar of its options. An answer is judged by the steps of
 * `sdk_call.ts`.
 */

import assert from "node:assert/strict";

import { readFileSync } from "node:fs";

import { Then, When } from "@cucumber/cucumber";
import { envAnswer, init, openSessionOver } from "@brefwiz/api-bones-test-service-opener";
import { cookieJar } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

When("the caller asks the package a question that takes its env", async function (this: SdkCallWorld) {
  await init();
  const answer = envAnswer();
  this.staticAnswer = answer;
});

When(
  "the caller asks the package a question that takes its env over a cookie jar of the page origin {string}",
  async function (this: SdkCallWorld, origin: string) {
    await init();
    const answer = envAnswer({ cookieJar: cookieJar(origin) });
    this.staticAnswer = answer;
  },
);

When("{string} asks through the opener package to open a session over a jar of the page origin {string}", async function (this: SdkCallWorld, _name: string, origin: string) {
  this.refusal = await openSessionOver(this.provider.url, { cookieJar: cookieJar(origin) }).then(
    () => assert.fail("the session is refused"),
    (error: unknown) => error,
  );
});

/** What the When of an opened session hands its Then steps. */
interface OpenerSessionWorld extends SdkCallWorld {
  openerSession?: string;
}

const TESTS = new URL("../../../", import.meta.url);

/** The identity of the opener package: its own version and its core crate's. */
function identityOfTheOpener(): string {
  const manifest = new URL("../api-bones-test-service-opener-ts/package.json", TESTS);
  const { version } = JSON.parse(readFileSync(manifest, "utf8")) as { version: string };
  const core = /^version = "([^"]+)"/m.exec(readFileSync(new URL("l2-opener/Cargo.toml", TESTS), "utf8"))?.[1];
  assert.ok(core, "the core crate states its version");
  return `typescript/${version};core=${core};runtime=node`;
}

When("{string} asks through the opener package to open a session over a jar of the page origin of the server", async function (this: OpenerSessionWorld, _name: string) {
  await init();
  const session = await openSessionOver(this.provider.url, { cookieJar: cookieJar(new URL(this.provider.url).origin) });
  this.openerSession = session;
});

Then("{string} is answered the opener session", function (this: OpenerSessionWorld, _name: string) {
  // The first session the scenario's server opens.
  assert.equal(this.openerSession, "s1");
});

Then("the server behind the opener session was named the SDK of this language", async function (this: OpenerSessionWorld) {
  assert.ok(this.openerSession, "a session was opened");
  assert.equal((await this.provider.seen()).at(-1)?.clientSdk, identityOfTheOpener());
});

Then("{string} is refused the opener session as invalid_argument", function (this: SdkCallWorld, _name: string) {
  assert.equal((this.refusal as { connectCode?: string } | undefined)?.connectCode, "invalid_argument");
});

Then("the refused opener session of {string} names the page origin {string}", function (this: SdkCallWorld, _name: string, origin: string) {
  const message = (this.refusal as { message?: string } | undefined)?.message;
  assert.ok(message?.includes(origin), message);
});

Then("no request reached the server behind the refused opener session", async function (this: SdkCallWorld) {
  assert.deepEqual(await this.provider.seen(), []);
});

// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_client_constructor.feature`:
 * a desk the generated wrapper opens over a lobby calls over the lobby's
 * connection, against the lane's server.
 */

import assert from "node:assert/strict";
import { setTimeout as pause } from "node:timers/promises";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";

import { Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk, cookieJar, DeskClient } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

Given("the caller holds a lobby of the SDK over a cookie jar of their own", async function (this: SdkCallWorld) {
  const session = { credential: "anonymous" as const, onUnauthenticated: () => {}, cookieJar: cookieJar() };
  this.lobby = (await apiBonesSdk(session, { baseUrl: this.provider.url })).lobbyClient;
  this.lobbyRef = new WeakRef(this.lobby);
});

Given("the caller has entered the lobby through the SDK", async function (this: SdkCallWorld) {
  assert.ok(this.lobby, "the lobby is held");
  this.entered = await this.lobby.enter();
});

Given("the caller has opened a desk over the lobby through the SDK", function (this: SdkCallWorld) {
  assert.ok(this.lobby, "the lobby is held");
  this.desk = DeskClient.overLobby(this.lobby);
});

/** The host's garbage collector, reachable without a process flag. */
function collector(): () => void {
  setFlagsFromString("--expose-gc");
  return runInNewContext("gc") as () => void;
}

Given("the caller has dropped the lobby the desk was opened over", async function (this: SdkCallWorld) {
  const watch = this.lobbyRef;
  assert.ok(watch, "the lobby is held");
  this.lobby = undefined;
  const collect = collector();
  // The collection frees what no reference reaches; the lobby wrapper is gone
  // once the weak reference to it is empty, so the desk that answers next
  // holds the connection alone.
  // A `deref` keeps its target alive until the end of the job, so each round
  // collects first and checks only after the job boundary.
  for (let attempt = 0; attempt < 100; attempt += 1) {
    collect();
    await pause(20);
    if (watch.deref() === undefined) break;
  }
  assert.equal(watch.deref(), undefined, "the lobby wrapper was not collected: the drop took no effect");
});

When("the caller asks the desk for the session in hand through the SDK", async function (this: SdkCallWorld) {
  assert.ok(this.desk, "the desk is held");
  this.inHand = await this.desk.sessionInHand();
});

Then("the desk answers the session the lobby entered", function (this: SdkCallWorld) {
  assert.ok(this.entered, "the lobby entered a session");
  assert.equal(this.inHand, this.entered);
});

Then("the desk answers no session", function (this: SdkCallWorld) {
  assert.equal(this.inHand, "");
});

Then("the server saw the last request carry the cookie of the session the lobby entered", async function (this: SdkCallWorld) {
  const last = (await this.provider.seen()).at(-1);
  assert.deepEqual({ cookie: last?.cookie, origin: last?.origin }, { cookie: `bw_session=${this.entered}`, origin: new URL(this.provider.url).origin });
});

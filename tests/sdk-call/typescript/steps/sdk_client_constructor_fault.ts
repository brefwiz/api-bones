// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_client_constructor_fault.feature`:
 * what the generated wrapper's static refuses to open a desk over, and the
 * bundle of the lobby alone.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

import { Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk, BonesError, DeskClient, type LobbyClient } from "@brefwiz/api-bones-test-service-sdk";
import { freshInstance } from "@brefwiz/fresh-instance";

import type { SdkCallWorld } from "./sdk_call.ts";

type Package = typeof import("@brefwiz/api-bones-test-service-sdk");

const LANE = fileURLToPath(new URL("..", import.meta.url));
const PROBE = fileURLToPath(new URL("../../../../scripts/sdk-bundle-probe.mjs", import.meta.url));

const anonymous = () => ({ credential: "anonymous" as const, onUnauthenticated: () => {} });

When("the caller opens a desk over a plain object through the SDK", function (this: SdkCallWorld) {
  try {
    this.built = DeskClient.overLobby({} as unknown as LobbyClient);
  } catch (error) {
    this.refusal = error;
  }
});

Given("the caller holds a desk of the SDK", async function (this: SdkCallWorld) {
  const sdk = await apiBonesSdk(anonymous(), { baseUrl: this.provider.url });
  this.desk = sdk.deskClient;
});

When("the caller opens a desk over that desk through the SDK", function (this: SdkCallWorld) {
  try {
    this.built = DeskClient.overLobby(this.desk as unknown as LobbyClient);
  } catch (error) {
    this.refusal = error;
  }
});

Given("the caller holds a lobby of a second instance of the SDK module", async function (this: SdkCallWorld) {
  const second = await freshInstance<Package>("@brefwiz/api-bones-test-service-sdk");
  const sdk = await second.apiBonesSdk(anonymous(), { baseUrl: this.provider.url });
  this.lobby = sdk.lobbyClient;
});

When("the caller opens a desk over the lobby of the second instance through the SDK", function (this: SdkCallWorld) {
  try {
    this.built = DeskClient.overLobby(this.lobby as LobbyClient);
  } catch (error) {
    this.refusal = error;
  }
});

Then("the desk is refused with the code {string} as a typed error", function (this: SdkCallWorld, code: string) {
  assert.ok(this.refusal instanceof BonesError, `refused with ${String(this.refusal)}`);
  assert.equal(this.refusal.code, code);
});

Then("no desk is built", function (this: SdkCallWorld) {
  assert.equal(this.built, undefined);
});

Given("the caller holds a lobby of the SDK that has entered a session", async function (this: SdkCallWorld) {
  const sdk = await apiBonesSdk(anonymous(), { baseUrl: this.provider.url });
  this.entered = await sdk.lobbyClient.enter();
});

When("the caller bundles the lobby alone as a browser application would", function (this: SdkCallWorld) {
  const entry = fileURLToPath(import.meta.resolve("@brefwiz/api-bones-test-service-sdk"));
  this.bundle = execFileSync(process.execPath, [PROBE, "--bundle", entry, LANE, "{ LobbyClient }"], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
});

Then("the bundle declares the lobby and no desk", function (this: SdkCallWorld) {
  assert.ok(this.entered, "the lobby of the package enters a session");
  assert.ok(this.bundle, "the lobby was bundled");
  assert.match(this.bundle, /\b(?:class _?|var )LobbyClient\b/);
  // `api_bones__DeskClient` and `DeskClientFinalizer` are the glue class and the
  // finalizer of the desk, which no word boundary separates from the name.
  assert.doesNotMatch(this.bundle, /DeskClient/);
  assert.doesNotMatch(this.bundle, /overLobby/);
});

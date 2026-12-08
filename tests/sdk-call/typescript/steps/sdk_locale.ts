// SPDX-License-Identifier: MIT
/** The locale the caller's session names, as the server sees it. */

import { Given, Then, When } from "@cucumber/cucumber";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import type { IncomingHttpHeaders } from "node:http";
import type { AddressInfo } from "node:net";

import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

/** The request each scenario's public lane received. */
const received = new WeakMap<SdkCallWorld, { url: string; headers: IncomingHttpHeaders }>();

Given(/^(?:the session names|the viewer has switched to) the locale "([^"]*)"$/, function (this: SdkCallWorld, locale: string) {
  this.locale = () => locale;
});

Given("the session has stopped naming a locale", function (this: SdkCallWorld) {
  this.locale = () => undefined;
});

Given("the session's locale source throws", function (this: SdkCallWorld) {
  this.locale = () => {
    throw new Error("the locale source is down");
  };
});

Given("the session's locale source answers a number", function (this: SdkCallWorld) {
  this.locale = () => 7 as unknown as string;
});

Given("a client over a session naming the locale {string} got the widget {string}", async function (this: SdkCallWorld, locale: string, id: string) {
  const sdk = await apiBonesSdk({ ...this.session(), locale: () => locale }, { baseUrl: this.provider.url });
  await sdk.widgetsClient.getWidget(id);
});

When("the caller gets a widget from the public lane", async function (this: SdkCallWorld) {
  const server = createServer((request, response) => {
    received.set(this, { url: request.url ?? "", headers: request.headers });
    // A `GetWidgetResponse` holding the widget `w1` named `Anvil`.
    request.resume().on("end", () => {
      response.writeHead(200, { "content-type": "application/proto", connection: "close" }).end(Buffer.from("\n\x0b\n\x02w1\x12\x05Anvil"));
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}/public`;
    const sdk = await apiBonesSdk(this.session(), { baseUrl });
    this.widget = await sdk.widgetsClient.getWidget("w1");
  } finally {
    server.closeAllConnections();
    server.close();
  }
});

async function languages(world: SdkCallWorld): Promise<(string | undefined)[]> {
  return (await world.provider.seen()).map((seen) => seen.acceptLanguage);
}

Then("the last request the server saw asked for the language {string}", async function (this: SdkCallWorld, language: string) {
  assert.deepEqual((await languages(this)).slice(-1), [language]);
});

Then("the last request the server saw set no language", async function (this: SdkCallWorld) {
  assert.deepEqual((await languages(this)).slice(-1), [undefined]);
});

Then("the requests the server saw asked for the languages {string}", async function (this: SdkCallWorld, expected: string) {
  assert.equal((await languages(this)).map((language) => language ?? "").join(","), expected);
});

Then("the public lane was asked for the language {string} without credentials", function (this: SdkCallWorld, language: string) {
  const request = received.get(this);
  assert.ok(request, "the public lane received a request");
  assert.ok(request.url.startsWith("/public/"), request.url);
  assert.equal(request.headers["accept-language"], language);
  assert.equal(request.headers.authorization, undefined);
  assert.equal(request.headers.cookie, undefined);
});

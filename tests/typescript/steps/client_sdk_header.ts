// SPDX-License-Identifier: MIT
/**
 * The TypeScript half of `tests/features/connect_client_sdk_header.feature`.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";

import { configureNodeConnectTransport } from "@brefwiz/api-bones-connect/node";
import { EmptySchema, StringValueSchema } from "@bufbuild/protobuf/wkt";
import { After, Given, Then, When } from "@cucumber/cucumber";

import { descriptors, policy } from "./csrf_fixtures.ts";

/** What the Given of this feature hands the other steps. */
interface HeaderWorld {
  server?: Server;
  named?: string | null;
}

/** The response header the server echoes the named SDK in. */
const SEEN = "x-seen-client-sdk";

const { unary } = descriptors(StringValueSchema, EmptySchema);
const MANIFEST = new URL("../../../api-bones-connect-ts/package.json", import.meta.url);

Given("a server that records the SDK each request names", async function (this: HeaderWorld) {
  const server = createServer((request, response) => {
    const named = request.headers["x-client-sdk"];
    request.resume();
    request.on("end", () => response.writeHead(200, { "content-type": "application/proto", ...(named === undefined ? {} : { [SEEN]: named }) }).end());
  });
  await new Promise<void>((listening) => server.listen(0, "127.0.0.1", listening));
  this.server = server;
});

After(function (this: HeaderWorld) {
  this.server?.close();
});

function baseUrlOf(server: Server): string {
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
}

When("the caller sends a request through the shared client naming no SDK", async function (this: HeaderWorld) {
  assert.ok(this.server, "a Given started the server");
  const transport = await configureNodeConnectTransport({ baseUrl: baseUrlOf(this.server), httpVersion: "1.1", profile: "service", policy });
  try {
    const answer = await transport.unary(unary("Book"), undefined, undefined, undefined, { value: "x" });
    this.named = answer.header.get(SEEN);
  } finally {
    transport.close();
  }
});

When("the caller sends a request through the shared client naming the SDK {string}", async function (this: HeaderWorld, sdk: string) {
  assert.ok(this.server, "a Given started the server");
  const transport = await configureNodeConnectTransport({ baseUrl: baseUrlOf(this.server), httpVersion: "1.1", profile: "service", policy });
  try {
    const answer = await transport.unary(unary("Book"), undefined, undefined, { "x-client-sdk": sdk }, { value: "x" });
    this.named = answer.header.get(SEEN);
  } finally {
    transport.close();
  }
});

Then("the server read the SDK of the shared client package", function (this: HeaderWorld) {
  const { version } = JSON.parse(readFileSync(MANIFEST, "utf8")) as { version: string };
  assert.equal(this.named, `typescript/${version};core=${version};runtime=node`);
});

Then("the server read the SDK {string}", function (this: HeaderWorld, sdk: string) {
  assert.equal(this.named, sdk);
});

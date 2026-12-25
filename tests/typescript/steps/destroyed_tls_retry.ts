// SPDX-License-Identifier: MIT
/**
 * The scenarios of `tests/features/connect_destroyed_connection_retry.feature`,
 * which need a real socket: a write failure that destroys an established TLS connection.
 *
 * The call goes through the Node transport against a loopback TLS server. The
 * only injected fact is the failure itself: the pooled socket is destroyed with
 * `write EPIPE` as the transport's agent hands it to the next request.
 */

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import http, { type ClientRequest } from "node:http";
import https from "node:https";
import type { AddressInfo, Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { After, Given, Then, When, World } from "@cucumber/cucumber";

import { ConnectError, type UnaryResponse } from "@connectrpc/connect";
import { configureNodeConnectTransport, type ClosableTransport } from "@brefwiz/api-bones-connect/node";

import { authority, leaf } from "./pinned_peer_fixtures.ts";
import { unaryMethodFixture, unaryPolicyDoc } from "./support.ts";

const RPC_TYPE_NAME = "pkg.v1.DestroyedConnectionService";
const RPC_METHOD = "Method";
const DESTROYED_METHOD = unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD);
/** What the pooled connection's transport declares the method as. */
const POOLED_IDEMPOTENCY = "UNSPECIFIED";

interface Destroyed {
  dir?: string;
  server?: https.Server;
  requests: number;
  baseUrl: string;
  trust: string;
  /** Destroy the socket of the next request the transport's agent assigns. */
  breakNextWrite: boolean;
  restoreAgent?: () => void;
}

/** The World is shared by every step file, so this file's members carry its prefix. */
interface DestroyedWorld extends World {
  destroyed?: Destroyed;
  destroyedTransport?: ClosableTransport;
  destroyedFailure?: ConnectError;
  destroyedLater?: UnaryResponse;
  destroyedLaterFailure?: unknown;
}

type AgentPrototype = { addRequest(request: ClientRequest, options: unknown): void };

After(async function (this: DestroyedWorld) {
  const state = this.destroyed;
  if (state === undefined) return;
  state.restoreAgent?.();
  this.destroyedTransport?.close();
  if (state.server !== undefined) {
    state.server.closeAllConnections();
    await new Promise<void>((resolve) => state.server!.close(() => resolve()));
  }
  if (state.dir !== undefined) rmSync(state.dir, { recursive: true, force: true });
});

Given("a TLS peer that has answered one call on a pooled connection", async function (this: DestroyedWorld) {
  const state: Destroyed = { requests: 0, baseUrl: "", trust: "", breakNextWrite: false };
  this.destroyed = state;
  state.dir = mkdtempSync(join(tmpdir(), "destroyed-tls-"));
  const ca = authority(state.dir);
  const served = leaf(state.dir, ca, [], false, ["localhost"]);
  state.trust = readFileSync(ca.cert, "utf8");
  state.server = https.createServer({ cert: served.cert, key: served.key }, (request, response) => {
    state.requests += 1;
    request.resume();
    response.writeHead(200, { "content-type": "application/proto" });
    response.end();
  });
  await new Promise<void>((resolve) => state.server!.listen(0, "localhost", resolve));
  state.baseUrl = `https://localhost:${(state.server.address() as AddressInfo).port}`;

  // Installed before the transport is built: its agent binds `addRequest` then.
  const prototype = http.Agent.prototype as unknown as AgentPrototype;
  const addRequest = prototype.addRequest;
  const armed = (): boolean => state.breakNextWrite;
  const disarm = (): void => {
    state.breakNextWrite = false;
  };
  prototype.addRequest = function (request: ClientRequest, options: unknown): void {
    request.once("socket", (socket: Socket) => {
      if (!armed()) return;
      disarm();
      socket.destroy(Object.assign(new Error("write EPIPE"), { code: "EPIPE" }));
    });
    addRequest.call(this, request, options);
  };
  state.restoreAgent = () => {
    prototype.addRequest = addRequest;
  };

  this.destroyedTransport = await configureNodeConnectTransport({
    baseUrl: state.baseUrl,
    profile: "service",
    policy: unaryPolicyDoc(`/${RPC_TYPE_NAME}/${RPC_METHOD}`, POOLED_IDEMPOTENCY),
    httpVersion: "1.1",
    tls: { ca: state.trust },
    retry: { initialDelayMs: 0, maxDelayMs: 0 },
  });
  await this.destroyedTransport.unary(DESTROYED_METHOD, undefined, undefined, undefined, { value: "x" });
  assert.equal(state.requests, 1);
});

Given("the next write on that connection fails with EPIPE and destroys it", function (this: DestroyedWorld) {
  this.destroyed!.breakNextWrite = true;
});

When(
  "the next call is sent over the Node transport for a method declared {string}",
  async function (this: DestroyedWorld, idempotency: string) {
    assert.equal(idempotency, POOLED_IDEMPOTENCY, "the pooled transport declares another idempotency");
    try {
      await this.destroyedTransport!.unary(DESTROYED_METHOD, undefined, undefined, undefined, { value: "x" });
      this.destroyedFailure = undefined;
    } catch (error) {
      this.destroyedFailure = ConnectError.from(error);
    }
  },
);

Then("the call fails with {string}", function (this: DestroyedWorld, message: string) {
  assert.ok(this.destroyedFailure, "the call was replayed and succeeded");
  assert.ok(this.destroyedFailure.rawMessage.includes(message), this.destroyedFailure.rawMessage);
});

Given("the next call on that transport failed with {string}", async function (this: DestroyedWorld, message: string) {
  await assert.rejects(
    this.destroyedTransport!.unary(DESTROYED_METHOD, undefined, undefined, undefined, { value: "x" }),
    (error: unknown) => ConnectError.from(error).rawMessage.includes(message),
  );
});

When("a later call is sent over the same Node transport", async function (this: DestroyedWorld) {
  try {
    this.destroyedLater = await this.destroyedTransport!.unary(DESTROYED_METHOD, undefined, undefined, undefined, { value: "x" });
  } catch (error) {
    this.destroyedLaterFailure = error;
  }
});

Then("the later call is answered", function (this: DestroyedWorld) {
  const failure = `the later call failed: ${String(this.destroyedLaterFailure)}`;
  assert.equal(this.destroyedLater?.method.name, RPC_METHOD, failure);
});

Then("the peer has received {int} request(s)", function (this: DestroyedWorld, requests: number) {
  assert.equal(this.destroyed!.requests, requests);
});

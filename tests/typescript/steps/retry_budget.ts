// SPDX-License-Identifier: MIT
/**
 * The TypeScript half of `tests/features/connect_retry_budget.feature`: calls
 * through the package's transport and retry interceptor against HTTP servers on
 * loopback. The interceptor holds the retry state Rust's throttle retry
 * transport holds, so transports built over one interceptor share it.
 */

import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";

import type { Transport, UnaryResponse } from "@connectrpc/connect";
import { After, Given, Then, When } from "@cucumber/cucumber";

import { Code, ConnectError } from "@brefwiz/api-bones-connect";
import { configureConnectTransport } from "@brefwiz/api-bones-connect/web";

import { RetryWorld, throttleTransport } from "./retry_budget_world.ts";
import { unaryMethodFixture, unaryPolicyDoc } from "./support.ts";

const RPC_TYPE_NAME = "pkg.v1.RetryBudgetService";
const RPC_METHOD = "Method";
const RETRY_AFTER_SECONDS = 2;

interface Origin {
  server: Server;
  url: string;
  arrivals: number[];
}

interface Refusal {
  status: number;
  code: string;
  headers?: Record<string, string>;
}

interface RetryBudgetWorld extends RetryWorld {
  origins: Origin[];
  first: Origin;
  second: Origin;
  clients: Transport[];
  waiting: Promise<unknown>;
  laterResponse?: UnaryResponse;
  outcomes: PromiseSettledResult<unknown>[];
  earlierSends: number;
}

/** Starts a server that records when each call arrived; `refuses` is told how many came before. */
async function serve(world: RetryBudgetWorld, refuses: (earlier: number) => Refusal | undefined): Promise<Origin> {
  const arrivals: number[] = [];
  const server = createServer((request, response) => {
    const refusal = refuses(arrivals.length);
    arrivals.push(Date.now());
    request.resume();
    request.on("end", () => {
      if (refusal === undefined) {
        response.writeHead(200, { "content-type": "application/proto" }).end();
        return;
      }
      response
        .writeHead(refusal.status, { "content-type": "application/json", ...refusal.headers })
        .end(JSON.stringify({ code: refusal.code, message: "refused" }));
    });
  });
  await new Promise<void>((listening) => server.listen(0, "127.0.0.1", listening));
  const origin = { server, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, arrivals };
  (world.origins ??= []).push(origin);
  return origin;
}

After(function (this: RetryBudgetWorld) {
  for (const origin of this.origins ?? []) origin.server.close();
});

function call(client: Transport): Promise<unknown> {
  return client.unary(unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD), undefined, undefined, undefined, { value: "x" });
}

Given("a server that answers every budgeted call unavailable", async function (this: RetryBudgetWorld) {
  this.first = await serve(this, () => ({ status: 503, code: "unavailable" }));
});

Given(
  "two earlier calls of one client spent its retry budget in {int} sends",
  async function (this: RetryBudgetWorld, expected: number) {
    const client = configureConnectTransport({
      baseUrl: this.first.url,
      profile: "service",
      policy: unaryPolicyDoc(`/${RPC_TYPE_NAME}/${RPC_METHOD}`, "IDEMPOTENT"),
      retry: { initialDelayMs: 0, maxDelayMs: 0 },
    });
    this.clients = [client];
    for (let made = 0; made < 2; made++) await assert.rejects(call(client));
    assert.equal(this.first.arrivals.length, expected);
  },
);

When("the client makes a later budgeted call", async function (this: RetryBudgetWorld) {
  this.earlierSends = this.first.arrivals.length;
  this.outcomes = await Promise.allSettled([call(this.clients[0]!)]);
});

Then("the later budgeted call fails as unavailable", function (this: RetryBudgetWorld) {
  const [outcome] = this.outcomes;
  assert.equal(outcome?.status, "rejected");
  assert.equal(ConnectError.from((outcome as PromiseRejectedResult).reason).code, Code.Unavailable);
});

Then(
  "the later budgeted call reached the server {int} time(s)",
  function (this: RetryBudgetWorld, expected: number) {
    assert.equal(this.first.arrivals.length - this.earlierSends, expected);
  },
);

Given("an origin that refuses one call with a Retry-After of 2 seconds", async function (this: RetryBudgetWorld) {
  this.first = await serve(this, (earlier) =>
    earlier === 0
      ? { status: 429, code: "resource_exhausted", headers: { "retry-after": String(RETRY_AFTER_SECONDS) } }
      : undefined,
  );
});

Given("a second origin that refuses nothing", async function (this: RetryBudgetWorld) {
  this.second = await serve(this, () => undefined);
});

/**
 * Sends a first call to the refusing origin and returns once it waits out the
 * refusal, over a transport whose retry state later calls can share.
 */
async function waitingOut(world: RetryBudgetWorld, origin: Origin): Promise<void> {
  let held!: () => void;
  const refused = new Promise<void>((resolve) => (held = resolve));
  // The observer is told once the state holds the pause.
  world.throttle(origin.url, () => held());
  world.waiting = call(world.throttled.transport);
  await Promise.race([refused, world.waiting]);
}

Given(
  "a client whose first call to the refusing origin is waiting out that refusal",
  async function (this: RetryBudgetWorld) {
    await waitingOut(this, this.first);
  },
);

Given(
  "a throttle retry transport whose first call to the refusing origin is waiting out that refusal",
  async function (this: RetryBudgetWorld) {
    await waitingOut(this, this.first);
  },
);

When("the client makes a later call to the refusing origin", async function (this: RetryBudgetWorld & RetryWorld) {
  this.laterResponse = await this.throttled.transport.unary(unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD), undefined, undefined, undefined, { value: "x" });
  this.outcomes = await Promise.allSettled([this.waiting]);
});

When("the client makes a later call to the second origin", async function (this: RetryBudgetWorld & RetryWorld) {
  const sharing = throttleTransport(this.second.url, undefined, this.throttled.retry);
  this.laterResponse = await sharing.transport.unary(unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD), undefined, undefined, undefined, { value: "x" });
  this.outcomes = await Promise.allSettled([this.waiting]);
});

When("a later call is made through the same throttle retry transport", async function (this: RetryBudgetWorld & RetryWorld) {
  this.laterResponse = await this.throttled.transport.unary(unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD), undefined, undefined, undefined, { value: "x" });
  this.outcomes = await Promise.allSettled([this.waiting]);
});

When("a later call is made through a second throttle retry transport sharing its retry state", async function (this: RetryBudgetWorld & RetryWorld) {
  const sharing = throttleTransport(this.first.url, undefined, this.throttled.retry);
  this.laterResponse = await sharing.transport.unary(unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD), undefined, undefined, undefined, { value: "x" });
  this.outcomes = await Promise.allSettled([this.waiting]);
});

Then("both calls succeed", function (this: RetryBudgetWorld) {
  assert.deepEqual(
    this.outcomes.map((outcome) => outcome.status),
    ["fulfilled"],
  );
  assert.equal(this.laterResponse?.method.name, RPC_METHOD);
});

Then("the second origin was called while the refusal's wait was running", function (this: RetryBudgetWorld) {
  const after = this.second.arrivals[0]! - this.first.arrivals[0]!;
  assert.ok(after < RETRY_AFTER_SECONDS * 1000, `${after} ms`);
});

Then(
  "the refusing origin was next called no sooner than {int} ms after the refusal",
  function (this: RetryBudgetWorld, millis: number) {
    const [refused, ...later] = this.first.arrivals;
    // The replay of the first call and the later one.
    assert.equal(later.length, 2);
    for (const at of later) assert.ok(at - refused! >= millis, `${at - refused!} ms`);
  },
);

// SPDX-License-Identifier: MIT
/**
 * The TypeScript half of `tests/features/connect_rate_limit_retry.feature`,
 * answered through the real `configureConnectTransport` entry point with a
 * server that refuses calls as the platform limiter does: HTTP 429 carrying
 * `Retry-After`. The Rust lane answers the same file over an in-process
 * connectrpc server.
 */

import assert from "node:assert/strict";

import { createClient } from "@connectrpc/connect";
import { Given, Then, When, World } from "@cucumber/cucumber";

import {
  Code,
  ConnectError,
  encodeErrorInfo,
  errorInfoOf,
  MAX_THROTTLE_WAIT_MS,
  RateLimitedError,
} from "@brefwiz/api-bones-connect";
import { configureConnectTransport } from "@brefwiz/api-bones-connect/web";

import { unaryMethodFixture, unaryPolicyDoc } from "./support.ts";

const RPC_TYPE_NAME = "pkg.v1.RateLimitRetryService";
const RPC_METHOD = "Method";

/** How long a step waits for the first refusal to arrive before it gives up. */
const FIRST_ATTEMPT_TIMEOUT_MS = 5000;
/** The pause after the first refusal that puts the call inside its wait. */
const INTO_THE_WAIT_MS = 100;

interface RateLimitWorld extends World {
  idempotency: string;
  baseUrl?: string;
  deadlineMs?: number;
  refusals: number;
  retryAfter?: string;
  retryAfterInTrailers?: boolean;
  errorCode?: string;
  refusalEncoding?: string;
  arrivals: number[];
  served: boolean;
  elapsedMs: number;
  error?: unknown;
}

Given("a throttled method declared {string}", function (this: RateLimitWorld, idempotency: string) {
  this.idempotency = idempotency;
});

Given("the transport base URL is {string}", function (this: RateLimitWorld, baseUrl: string) {
  this.baseUrl = baseUrl;
});

Given("the throttled call has a deadline of {int} ms", function (this: RateLimitWorld, deadlineMs: number) {
  this.deadlineMs = deadlineMs;
});

Given(
  "the server refuses it {int} times with Retry-After {string}",
  function (this: RateLimitWorld, refusals: number, retryAfter: string) {
    this.refusals = refusals;
    this.retryAfter = retryAfter;
  },
);

Given(
  "the server refuses it {int} times with a Retry-After 1 second past the published longest wait",
  function (this: RateLimitWorld, refusals: number) {
    this.refusals = refusals;
    this.retryAfter = String(MAX_THROTTLE_WAIT_MS / 1000 + 1);
  },
);

Given(
  "the server refuses it {int} times with a Retry-After date {int} seconds ahead",
  function (this: RateLimitWorld, refusals: number, ahead: number) {
    this.refusals = refusals;
    this.retryAfter = new Date(Date.now() + ahead * 1000).toUTCString();
  },
);

Given(
  "the server refuses it {int} times with Retry-After {string} in the trailers",
  function (this: RateLimitWorld, refusals: number, retryAfter: string) {
    this.refusals = refusals;
    this.retryAfter = retryAfter;
    this.retryAfterInTrailers = true;
  },
);

Given(
  "the server refuses it {int} times without Retry-After",
  function (this: RateLimitWorld, refusals: number) {
    this.refusals = refusals;
    this.retryAfter = undefined;
  },
);

Given("the refusal carries the error code {string}", function (this: RateLimitWorld, code: string) {
  this.errorCode = code;
});

Given("the server compresses its refusals with {string}", function (this: RateLimitWorld, encoding: string) {
  this.refusalEncoding = encoding;
});

/** The `details` member of the refusal body, when the scenario names an error code. */
function refusalDetails(code: string | undefined) {
  if (code === undefined) return {};
  const value = Buffer.from(encodeErrorInfo({ code, emitter: "limiter" })).toString("base64");
  return { details: [{ type: "bones.v1.ErrorInfo", value }] };
}

/** The generated client of the one throttled method: its member is `method`. */
interface ThrottledClient {
  method(input: { value: string }, options: { signal?: AbortSignal | undefined; timeoutMs?: number | undefined }): Promise<unknown>;
}

/** The one-method service a generated client is built from, its method bound to it. */
function throttledService(): Parameters<typeof createClient>[0] {
  const method = unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD);
  const described = { kind: "service", typeName: RPC_TYPE_NAME, methods: [method], method: { [method.localName]: method } };
  Object.assign(method, { parent: described });
  return described as unknown as Parameters<typeof createClient>[0];
}

/** A transport over this scenario's throttling server, which records every arrival. */
function throttledTransport(world: RateLimitWorld) {
  world.arrivals = [];
  const fetchImpl: typeof fetch = async () => {
    world.arrivals.push(Date.now());
    if (world.arrivals.length <= world.refusals) {
      const body = { code: "resource_exhausted", message: "slow down", ...refusalDetails(world.errorCode) };
      return new Response(JSON.stringify(body), {
        status: 429,
        headers: {
          "content-type": "application/json",
          // `fetch` hands on a decompressed body and keeps the header naming how it travelled.
          ...(world.refusalEncoding === undefined ? {} : { "content-encoding": world.refusalEncoding }),
          ...(world.retryAfter === undefined
            ? {}
            : { [world.retryAfterInTrailers ? "trailer-retry-after" : "retry-after"]: world.retryAfter }),
        },
      });
    }
    return new Response(new Uint8Array(), {
      status: 200,
      headers: { "content-type": "application/proto" },
    });
  };
  return configureConnectTransport({
    baseUrl: world.baseUrl ?? "https://svc",
    profile: "service",
    policy: unaryPolicyDoc(`/${RPC_TYPE_NAME}/${RPC_METHOD}`, world.idempotency),
    fetch: fetchImpl,
  });
}

/** One unary call of the throttled method. */
function callThrottled(
  transport: ReturnType<typeof throttledTransport>,
  signal?: AbortSignal,
  deadlineMs?: number,
): Promise<unknown> {
  return transport.unary(
    unaryMethodFixture(RPC_TYPE_NAME, RPC_METHOD),
    signal,
    deadlineMs,
    undefined,
    { value: "x" },
  );
}

/** Sends the one throttled call and records how it ended and how long it took. */
async function sendThrottledCall(
  world: RateLimitWorld,
  signal?: AbortSignal,
  bareClient = false,
  transport = throttledTransport(world),
): Promise<void> {
  const started = Date.now();
  try {
    if (bareClient) {
      const client = createClient(throttledService(), transport) as unknown as ThrottledClient;
      await client.method({ value: "x" }, { signal, timeoutMs: world.deadlineMs });
    } else {
      await callThrottled(transport, signal, world.deadlineMs);
    }
    world.served = true;
  } catch (err) {
    world.served = false;
    world.error = err;
  } finally {
    world.elapsedMs = Date.now() - started;
  }
}

When("the throttled call is sent", async function (this: RateLimitWorld) {
  await sendThrottledCall(this);
});

When("the throttled call is sent through a generated client straight over the throttle retry transport", async function (this: RateLimitWorld) {
  await sendThrottledCall(this, undefined, true);
});

/** Resolves once the first refusal is in and its wait is running. */
async function intoTheWait(world: RateLimitWorld): Promise<void> {
  const giveUpAt = Date.now() + FIRST_ATTEMPT_TIMEOUT_MS;
  while ((world.arrivals?.length ?? 0) < 1) {
    assert.ok(Date.now() < giveUpAt, "the server never saw the first attempt");
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  await new Promise((resolve) => setTimeout(resolve, INTO_THE_WAIT_MS));
}

When(
  "a call with a deadline of {int} ms is sent while another call waits the refusal out",
  async function (this: RateLimitWorld, deadlineMs: number) {
    const transport = throttledTransport(this);
    const controller = new AbortController();
    const first = callThrottled(transport, controller.signal).catch(() => undefined);
    await intoTheWait(this);
    this.deadlineMs = deadlineMs;
    await sendThrottledCall(this, undefined, false, transport);
    controller.abort();
    await first;
  },
);

Then(
  "the call with the deadline is rejected as a rate limit naming a wait between {int} and {int} ms without waiting it out",
  function (this: RateLimitWorld, leastMs: number, mostMs: number) {
    assert.equal(this.served, false);
    assert.ok(this.error instanceof RateLimitedError, String(this.error));
    assert.ok(
      this.error.retryAfterMs >= leastMs && this.error.retryAfterMs <= mostMs,
      `the wait of ${this.error.retryAfterMs} ms is outside ${leastMs}..${mostMs} ms`,
    );
    assert.equal(ConnectError.from(this.error).code, Code.ResourceExhausted);
    assert.ok(this.elapsedMs < leastMs, `the call ran ${this.elapsedMs} ms, which waited the refusal out`);
  },
);

When("the throttled call is sent and abandoned during the wait", async function (this: RateLimitWorld) {
  const controller = new AbortController();
  const settled = sendThrottledCall(this, controller.signal);
  await intoTheWait(this);
  controller.abort();
  await settled;
});

/** The wait the server asked for, in milliseconds. */
function retryAfterMs(world: RateLimitWorld): number {
  assert.notEqual(world.retryAfter, undefined, "the scenario names no Retry-After");
  return Number(world.retryAfter) * 1000;
}

Then("the throttled call succeeds on attempt {int}", function (this: RateLimitWorld, attempt: number) {
  assert.equal(this.served, true);
  assert.equal(this.arrivals.length, attempt);
});

Then(
  "the replay arrived at least {int} ms after the refusal",
  function (this: RateLimitWorld, minimumMs: number) {
    assert.ok(this.arrivals.length >= 2, "the call was never replayed");
    const gap = this.arrivals[1] - this.arrivals[0];
    assert.ok(gap >= minimumMs, `the replay came ${gap} ms after the refusal, expected at least ${minimumMs}`);
  },
);

Then(
  "the throttled call is rejected as a rate limit after {int} ms on attempt {int}",
  function (this: RateLimitWorld, waitMs: number, attempt: number) {
    assert.equal(this.served, false);
    assert.ok(this.error instanceof RateLimitedError);
    assert.equal(this.error.retryAfterMs, waitMs);
    assert.equal(ConnectError.from(this.error).code, Code.ResourceExhausted);
    assert.equal(this.arrivals.length, attempt);
  },
);

Then(
  "the throttled call is rejected as a rate limit after the published longest wait plus {int} ms on attempt {int}",
  function (this: RateLimitWorld, extraMs: number, attempt: number) {
    assert.equal(this.served, false);
    assert.ok(this.error instanceof RateLimitedError);
    assert.equal(this.error.retryAfterMs, MAX_THROTTLE_WAIT_MS + extraMs);
    assert.equal(ConnectError.from(this.error).code, Code.ResourceExhausted);
    assert.equal(this.arrivals.length, attempt);
  },
);

Then("the rejection carries the error code {string}", function (this: RateLimitWorld, code: string) {
  assert.equal(errorInfoOf(ConnectError.from(this.error))?.code, code);
});

Then(
  "the throttled call is rejected as a rate limit naming a wait between {int} and {int} ms on attempt {int}",
  function (this: RateLimitWorld, leastMs: number, mostMs: number, attempt: number) {
    assert.equal(this.served, false);
    assert.ok(this.error instanceof RateLimitedError);
    assert.ok(
      this.error.retryAfterMs >= leastMs && this.error.retryAfterMs <= mostMs,
      `the wait of ${this.error.retryAfterMs} ms is outside ${leastMs}..${mostMs} ms`,
    );
    assert.equal(ConnectError.from(this.error).code, Code.ResourceExhausted);
    assert.equal(this.arrivals.length, attempt);
  },
);

Then(
  "the throttled call is rejected as a plain refusal on attempt {int}",
  function (this: RateLimitWorld, attempt: number) {
    assert.equal(this.served, false);
    assert.ok(!(this.error instanceof RateLimitedError));
    assert.equal(ConnectError.from(this.error).code, Code.ResourceExhausted);
    assert.equal(this.arrivals.length, attempt);
  },
);

Then("the throttled call did not wait its Retry-After out", function (this: RateLimitWorld) {
  assert.ok(
    this.elapsedMs < retryAfterMs(this),
    `the call ran ${this.elapsedMs} ms, which waited the Retry-After out`,
  );
});

Then(
  "the throttled call ends as canceled before its Retry-After on attempt {int}",
  function (this: RateLimitWorld, attempt: number) {
    assert.equal(this.served, false);
    assert.equal(ConnectError.from(this.error).code, Code.Canceled);
    assert.equal(this.arrivals.length, attempt);
    assert.ok(
      this.elapsedMs < retryAfterMs(this),
      `the call ran ${this.elapsedMs} ms, which waited the Retry-After out`,
    );
  },
);

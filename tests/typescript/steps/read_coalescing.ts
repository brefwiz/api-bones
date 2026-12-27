// SPDX-License-Identifier: MIT
/**
 * `tests/features/connect_read_coalescing.feature`, answered through the
 * browser entry of `@brefwiz/api-bones-connect`: a platform client of the test
 * contract's generated `WidgetsService`, over the transport
 * `configureConnectTransport` builds from the contract's generated policy.
 *
 * World fields carry a `coalesce` prefix: hooks of other step files run on
 * every scenario and read their own `server` and `transport` fields.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { create, toBinary } from "@bufbuild/protobuf";
import { Code, ConnectError, type Transport } from "@connectrpc/connect";
import { After, Before, Given, Then, When, World } from "@cucumber/cucumber";

import { configureConnectTransport, createPlatformClient, retireReads } from "@brefwiz/api-bones-connect/web";
import { RateLimitedError } from "@brefwiz/api-bones-connect/retry";
import { contractRegistry } from "@brefwiz/api-bones-test-service";

import { abortSoon, heldServer, settle } from "./coalesce_fixtures.ts";

const registry = contractRegistry();
const widgetsService = registry.getService("contract.v1.WidgetsService")!;
const readAnswer = registry.getMessage("contract.v1.GetWidgetResponse")!;
const writeAnswer = registry.getMessage("contract.v1.UpdateWidgetPartsResponse")!;
const policy = JSON.parse(readFileSync(new URL("../connect-method-policy.json", import.meta.url), "utf8"));

type CallOptions = { signal?: AbortSignal };
type ReadAnswer = { widget?: { name: string } };
type WriteAnswer = { items: string[] };

/** The generated `WidgetsService` client: `GetWidget` is a read, `UpdateWidgetParts` a write. */
interface Widgets {
  getWidget(request: { id: string }, options?: CallOptions): Promise<ReadAnswer>;
  updateWidgetParts(request: { widgetId: string }, options?: CallOptions): Promise<WriteAnswer>;
}

type Outcome = { ok: true; value: string | undefined; message: object } | { ok: false; code: Code; error: ConnectError };

interface CoalesceWorld extends World {
  coalesceServer: ReturnType<typeof heldServer>;
  coalesceTransport: Transport;
  coalesceWho: string;
  /** The readers of the calls a Given left on the wire, and their outcomes. */
  coalesceReaders: AbortController[];
  coalesceOnWire: Array<Promise<Outcome>>;
  /** What the one call of the scenario's When came back with. */
  coalesceAnswer: Outcome | undefined;
}

let scenarios = 0;

Before(function (this: CoalesceWorld) {
  this.coalesceReaders = [];
  this.coalesceOnWire = [];
  this.coalesceWho = "ada";
  this.coalesceAnswer = undefined;
});

After(async function (this: CoalesceWorld) {
  this.coalesceServer?.release();
  await Promise.allSettled(this.coalesceOnWire);
});

/** The body the server answers `method` with: the generated response carrying `answer`. */
function answerBody(method: string, answer: string): Uint8Array {
  return method === "GetWidget"
    ? toBinary(readAnswer, create(readAnswer, { widget: { name: answer } }))
    : toBinary(writeAnswer, create(writeAnswer, { items: [answer] }));
}

/** The outcome of a call that failed: the code it failed with. */
function refused(error: unknown): Outcome {
  const failure = ConnectError.from(error);
  return { ok: false, code: failure.code, error: failure };
}

/** The outcome of a call left on the wire: what `value` reads from its answer, or the code it failed with. */
async function settled<M extends object>(call: Promise<M>, value: (message: M) => string | undefined): Promise<Outcome> {
  try {
    const message = await call;
    return { ok: true, value: value(message), message };
  } catch (error) {
    return refused(error);
  }
}

async function reachedServer(world: CoalesceWorld): Promise<void> {
  for (let i = 0; i < 50 && world.coalesceServer.received.length === 0; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  assert.ok(world.coalesceServer.received.length > 0, "no request reached the server");
}

// Each When builds the caller's client over the scenario's transport and awaits
// its one generated call in its own body: that call is the scenario's subject.

Given("a client whose server holds its answers", function (this: CoalesceWorld) {
  this.coalesceServer = heldServer("answer", answerBody);
  this.coalesceTransport = configureConnectTransport({
    baseUrl: `https://coalesce${++scenarios}.example.com/app`,
    profile: "webapp",
    policy,
    session: { snapshot: () => ({ identityKey: this.coalesceWho }) },
    fetch: this.coalesceServer.fetch,
  });
});

// No session and no CSRF token: nothing says who the caller is.
Given("a client that knows no caller, whose server holds its answers", function (this: CoalesceWorld) {
  this.coalesceServer = heldServer("answer", answerBody);
  this.coalesceTransport = configureConnectTransport({
    baseUrl: `https://coalesce${++scenarios}.example.com/app`,
    profile: "webapp",
    policy,
    fetch: this.coalesceServer.fetch,
  });
});

Given("the server will refuse the widget {string} as not found", function (this: CoalesceWorld, _id: string) {
  this.coalesceServer.refuse();
});

Given(
  "the server will refuse the widget {string} as rate limited for {int} seconds",
  function (this: CoalesceWorld, _id: string, seconds: number) {
    this.coalesceServer.throttle(seconds);
  },
);

Given(
  /^(?:the caller|"([^"]*)") has a (read|write) of the widget "([^"]*)" on the wire$/,
  async function (this: CoalesceWorld, who: string | null | undefined, kind: string, id: string) {
    this.coalesceWho = who || "ada";
    const reader = new AbortController();
    this.coalesceReaders.push(reader);
    const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
    const options = { signal: reader.signal };
    this.coalesceOnWire.push(
      kind === "read"
        ? settled(widgets.getWidget({ id }, options), (m) => m.widget?.name)
        : settled(widgets.updateWidgetParts({ widgetId: id }, options), (m) => m.items[0]),
    );
    await reachedServer(this);
  },
);

Given("the caller has read the widget {string} and got the answer", async function (this: CoalesceWorld, id: string) {
  this.coalesceServer.release();
  const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
  const response = await widgets.getWidget({ id });
  assert.equal(response.widget?.name, "answer");
});

Given("the reads on the wire were retired", function () {
  retireReads();
});

Given("the caller has written the widget {string} and got the answer", async function (this: CoalesceWorld, id: string) {
  this.coalesceServer.answerAtOnce("UpdateWidgetParts");
  const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
  const response = await widgets.updateWidgetParts({ widgetId: id });
  assert.equal(response.items[0], "answer");
});

Given("the caller has written the widget {string} and been refused", async function (this: CoalesceWorld, id: string) {
  this.coalesceServer.refuseAtOnce("UpdateWidgetParts");
  const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
  await assert.rejects(widgets.updateWidgetParts({ widgetId: id }));
});

Given("the caller has given up on a write of the widget {string}", async function (this: CoalesceWorld, id: string) {
  const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
  const writer = new AbortController();
  const sent = this.coalesceServer.received.length;
  const write = settled(widgets.updateWidgetParts({ widgetId: id }, { signal: writer.signal }), (m) => m.items[0]);
  for (let i = 0; i < 50 && this.coalesceServer.received.length === sent; i++) await settle();
  assert.equal(this.coalesceServer.received.length, sent + 1, "the write did not reach the server");
  writer.abort();
  const outcome = await write;
  assert.ok(!outcome.ok, "the write succeeded");
  assert.equal(outcome.code, Code.Canceled);
});

When(
  /^(?:the caller|"([^"]*)") reads the widget "([^"]*)"(?: again)?$/,
  async function (this: CoalesceWorld, who: string | null | undefined, id: string) {
    if (who) this.coalesceWho = who;
    const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
    this.coalesceServer.releaseSoon();
    try {
      const response = await widgets.getWidget({ id });
      this.coalesceAnswer = { ok: true, value: response.widget?.name, message: response };
    } catch (error) {
      this.coalesceAnswer = refused(error);
    }
  },
);

When("the caller writes the widget {string} again", async function (this: CoalesceWorld, id: string) {
  const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
  this.coalesceServer.releaseSoon();
  try {
    const response = await widgets.updateWidgetParts({ widgetId: id });
    this.coalesceAnswer = { ok: true, value: response.items[0], message: response };
  } catch (error) {
    this.coalesceAnswer = refused(error);
  }
});

When(
  /^the caller reads the widget "([^"]*)" again and (gives|every reader gives) up before the answer$/,
  async function (this: CoalesceWorld, id: string, givingUp: string) {
    const widgets = createPlatformClient(widgetsService, this.coalesceTransport) as unknown as Widgets;
    const reader = new AbortController();
    abortSoon(givingUp === "gives" ? [reader] : [...this.coalesceReaders, reader]);
    try {
      const response = await widgets.getWidget({ id }, { signal: reader.signal });
      this.coalesceAnswer = { ok: true, value: response.widget?.name, message: response };
    } catch (error) {
      this.coalesceAnswer = refused(error);
    }
  },
);

Then(/^the server was sent (\d+) requests?$/, function (this: CoalesceWorld, count: string) {
  assert.equal(this.coalesceServer.received.length, Number(count));
});

Then(/^the (?:read|write) got the answer$/, function (this: CoalesceWorld) {
  const answer = this.coalesceAnswer;
  assert.ok(answer?.ok, "the call failed");
  assert.equal(answer.value, "answer");
});

Then("both reads got the answer, each its own copy", async function (this: CoalesceWorld) {
  const first = await this.coalesceOnWire[0];
  const second = this.coalesceAnswer;
  assert.ok(first.ok && second?.ok, "a read failed");
  assert.equal(first.value, "answer");
  assert.equal(second.value, "answer");
  assert.notEqual(first.message, second.message, "both readers hold the same message object");
  const mine = first.message as ReadAnswer;
  assert.ok(mine.widget, "the first read's answer holds no widget");
  mine.widget.name = "changed";
  assert.equal((second.message as ReadAnswer).widget?.name, "answer");
});

Then("both reads failed as not found, each with its own copy of the error", async function (this: CoalesceWorld) {
  const first = await this.coalesceOnWire[0];
  const second = this.coalesceAnswer;
  assert.ok(!first.ok && second !== undefined && !second.ok, "a read succeeded");
  assert.equal(first.code, Code.NotFound);
  assert.equal(second.code, Code.NotFound);
  assert.notEqual(first.error, second.error, "both readers hold the same error object");
});

Then(
  "both reads failed as rate limited for {int} ms, each with its own copy of the error",
  async function (this: CoalesceWorld, waitMs: number) {
    const first = await this.coalesceOnWire[0];
    const second = this.coalesceAnswer;
    assert.ok(!first.ok && second !== undefined && !second.ok, "a read succeeded");
    for (const { error } of [first, second]) {
      assert.ok(error instanceof RateLimitedError, `not a rate limit: ${error.message}`);
      assert.equal(error.retryAfterMs, waitMs);
      assert.equal(error.code, Code.ResourceExhausted);
    }
    assert.notEqual(first.error, second.error, "both readers hold the same error object");
  },
);

Then("that read was cancelled", function (this: CoalesceWorld) {
  const answer = this.coalesceAnswer;
  assert.ok(answer !== undefined && !answer.ok, "the read was not cancelled");
  assert.equal(answer.code, Code.Canceled);
});

Then("the first read was cancelled", async function (this: CoalesceWorld) {
  const outcome = await this.coalesceOnWire[0];
  assert.ok(!outcome.ok, "the first read succeeded");
  assert.equal(outcome.code, Code.Canceled);
});

Then("once the server answers, the first read gets the answer", async function (this: CoalesceWorld) {
  this.coalesceServer.release();
  const outcome = await this.coalesceOnWire[0];
  assert.ok(outcome.ok, "the first read failed");
  assert.equal(outcome.value, "answer");
});

Then("the request the server was sent was cancelled", function (this: CoalesceWorld) {
  assert.equal(this.coalesceServer.received.length, 1);
  assert.equal(this.coalesceServer.received[0].signal?.aborted, true);
});

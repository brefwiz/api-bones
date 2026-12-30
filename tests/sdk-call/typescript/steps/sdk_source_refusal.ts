// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_source_refusal.feature`.
 *
 * Every call goes through the generated test-service SDK to the loopback server
 * of the lane (`./provider_process.ts`), whose control endpoint scripts its
 * refusals and reads back the requests it received.
 */

import assert from "node:assert/strict";

import { Given, Then, When } from "@cucumber/cucumber";
import type { Credential, CredentialAsk } from "@brefwiz/api-bones-sdk-runtime";
import { apiBonesSdk, BonesError, sourceRefusal, type SdkSession } from "@brefwiz/api-bones-test-service-sdk";

import type { Provider } from "./provider_process.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

const CALLER: Credential = { subject: "ada", org: "acme", headers: { authorization: "Bearer source-refusal" } };

/** A call that has not finished by now never will. */
const STEP = { timeout: 30_000 };

type RefusalCode = "permission_denied" | "unauthenticated" | "resource_exhausted";

const EMITTED: Record<RefusalCode, { code: string; platform: string }> = {
  permission_denied: { code: "FORBIDDEN", platform: "FORBIDDEN" },
  unauthenticated: { code: "UNAUTHORIZED", platform: "UNAUTHORIZED" },
  resource_exhausted: { code: "RATE_LIMITED", platform: "RATE_LIMITED" },
};

interface State {
  sdk?: ReturnType<typeof apiBonesSdk>;
  source?: (ask: CredentialAsk) => Promise<Credential>;
  renewals: number;
  refusedReads: number;
  told: number;
  /** Whether a source that waits to be switched on refuses yet. */
  armed: boolean;
  /** The session the list cache was filled through. */
  session?: SdkSession;
}

async function received(provider: Provider): Promise<number> {
  return (await provider.seen()).length;
}

const states = new WeakMap<SdkCallWorld, State>();

function stateOf(world: SdkCallWorld): State {
  const state = states.get(world) ?? { renewals: 0, refusedReads: 0, told: 0, armed: false };
  states.set(world, state);
  return state;
}

function refusal(connectCode: RefusalCode, message: string, retryAfterMs?: number): BonesError {
  return new BonesError({ ...EMITTED[connectCode], emitter: "host", connectCode, message, ...(retryAfterMs === undefined ? {} : { retryAfterMs }) });
}

/** The Connect code and words of the refusal a call ended with. */
function refusedAs(refusal: unknown) {
  assert.ok(refusal instanceof BonesError, String(refusal ?? "the call did not fail"));
  return { code: refusal.connectCode, message: refusal.message };
}

/** A source that reads as {@link CALLER} until `refuses` names what to throw for a read. */
function sourceOf(state: State, refuses: (ask: CredentialAsk) => Promise<unknown>): void {
  state.source = async (ask) => {
    if (ask.refresh) state.renewals += 1;
    const thrown = await refuses(ask);
    if (thrown === undefined) return CALLER;
    state.refusedReads += 1;
    throw thrown;
  };
}

Given("a server that counts the requests of a caller", STEP, async function (this: SdkCallWorld) {
  await this.provider.reset();
});

Given("the server refuses the next request of that caller as unauthenticated", async function (this: SdkCallWorld) {
  await this.provider.configure({ unauthenticated: 1 });
});

Given("the server is unavailable for the next request of that caller", async function (this: SdkCallWorld) {
  await this.provider.configure({ unavailable: 1 });
});

Given(
  "a credential source that marks its refusal of every read as {string} saying {string}",
  function (this: SdkCallWorld, code: RefusalCode, message: string) {
    sourceOf(stateOf(this), async () => sourceRefusal(refusal(code, message)));
  },
);

Given("a credential source that fails every read saying {string}", function (this: SdkCallWorld, message: string) {
  sourceOf(stateOf(this), async () => new Error(message));
});

Given(
  "a credential source that marks its refusal to renew as {string} saying {string}",
  function (this: SdkCallWorld, code: RefusalCode, message: string) {
    sourceOf(stateOf(this), async (ask) => (ask.refresh ? sourceRefusal(refusal(code, message)) : undefined));
  },
);

Given("a credential source that passes on the marked refusal of another source saying {string}", STEP, async function (this: SdkCallWorld, message: string) {
  const marked: SdkSession = { credential: () => Promise.reject(sourceRefusal(refusal("permission_denied", message))) };
  const sdk = await apiBonesSdk(marked, { baseUrl: this.provider.url });
  await assert.rejects(sdk.widgetsClient.getWidget("w1"), (error: unknown) => {
    assert.ok(error instanceof BonesError, String(error));
    assert.equal(error.connectCode, "permission_denied", error.message);
    assert.equal(error.message, message);
    sourceOf(stateOf(this), async () => error);
    return true;
  });
});

Given(
  "a credential source that marks its refusal, once a request was sent, as {string} saying {string} with a wait of {int} second(s)",
  function (this: SdkCallWorld, code: RefusalCode, message: string, seconds: number) {
    const { provider } = this;
    sourceOf(stateOf(this), async () => ((await received(provider)) === 0 ? undefined : sourceRefusal(refusal(code, message, seconds * 1000))));
  },
);

When("the caller reads through the refusing source", STEP, async function (this: SdkCallWorld) {
  const state = stateOf(this);
  assert.ok(state.source, "no credential source given");
  const session: SdkSession = {
    credential: state.source,
    onUnauthenticated: () => {
      state.told += 1;
    },
  };
  const sdk = await apiBonesSdk(session, { baseUrl: this.provider.url });
  this.refusal = undefined;
  try {
    this.widget = await sdk.widgetsClient.getWidget("w1");
  } catch (error) {
    this.refusal = error;
  }
  assert.ok(this.refusal instanceof BonesError, String(this.refusal ?? "the call did not fail"));
});

Then("the caller is refused as {string} saying {string}", function (this: SdkCallWorld, code: string, message: string) {
  assert.deepEqual(refusedAs(this.refusal), { code, message });
});

Then("the caller is told {string} without the words {string}", function (this: SdkCallWorld, code: string, words: string) {
  assert.ok(this.refusal instanceof BonesError, String(this.refusal ?? "the call did not fail"));
  assert.equal(this.refusal.code, code, this.refusal.message);
  assert.ok(!this.refusal.message.includes(words), this.refusal.message);
});

Then("the caller is told to wait {int} second(s)", function (this: SdkCallWorld, seconds: number) {
  assert.ok(this.refusal instanceof BonesError, String(this.refusal ?? "the call did not fail"));
  assert.equal(this.refusal.retryAfterMs, seconds * 1000);
});

Then("the server received {int} request(s) of that caller", async function (this: SdkCallWorld, requests: number) {
  assert.equal(await received(this.provider), requests);
});

Then("the refusing source was asked to renew {int} time(s)", function (this: SdkCallWorld, renewals: number) {
  assert.equal(stateOf(this).renewals, renewals);
});

Then("the refusing source refused {int} read(s)", function (this: SdkCallWorld, reads: number) {
  assert.equal(stateOf(this).refusedReads, reads);
});

Then("the refusing source's host heard of no ended session", function (this: SdkCallWorld) {
  assert.equal(stateOf(this).told, 0);
});

/** A session whose source marks its refusal once switched on and `after` requests were sent. */
function switchedOn(provider: Provider, state: State, code: RefusalCode, message: string, after: number): void {
  sourceOf(state, async () => (state.armed && (await received(provider)) >= after ? sourceRefusal(refusal(code, message)) : undefined));
  state.session = { credential: state.source! };
  state.sdk = undefined;
}

/** One SDK per session: a refusal drops only what its own SDK cached. */
async function sdkOf(provider: Provider, state: State) {
  assert.ok(state.session, "no session given");
  return (state.sdk ??= apiBonesSdk(state.session, { baseUrl: provider.url }));
}

/** Reads every page of the numbers list. */
async function walk(provider: Provider, state: State): Promise<void> {
  const sdk = await sdkOf(provider, state);
  for await (const page of sdk.numbersClient.list().pages()) assert.ok(page.items.length > 0);
}

/** Reads every page of the parts of a widget. */
async function walkParts(provider: Provider, state: State): Promise<void> {
  const sdk = await sdkOf(provider, state);
  for await (const page of sdk.widgetsClient.listWidgetParts("w1").pages()) assert.ok(page.items.length > 0);
}

/** Fills the cache of `read` and checks that the next read offers it for revalidation. */
async function cacheList(provider: Provider, state: State, read: typeof walk): Promise<void> {
  await read(provider, state);
  await provider.clearSeen();
  await read(provider, state);
  assert.ok((await provider.seen())[0]?.ifNoneMatch, "the list was not cached");
}

/** Waits until the source refused the page fetched ahead. */
async function refusedAhead(state: State): Promise<void> {
  const deadline = Date.now() + 10_000;
  // At least one turn of the event loop, so the client has handled the refusal.
  do {
    assert.ok(Date.now() < deadline, "the source never refused the page fetched ahead");
    await new Promise((resolve) => setTimeout(resolve, 5));
  } while (state.refusedReads === 0);
}

Given(
  "a cached list of two pages read through a source that marks its refusal, once switched on and {int} requests were sent, as {string} saying {string}",
  STEP,
  async function (this: SdkCallWorld, after: number, code: RefusalCode, message: string) {
    const state = stateOf(this);
    switchedOn(this.provider, state, code, message, after);
    const pages = [[1], [2]];
    await this.provider.configure({ pages });
    await cacheList(this.provider, state, walk);
    // A new revision, so that the next walk is answered in full.
    await this.provider.configure({ pages });
    await this.provider.clearSeen();
  },
);

When(
  "the caller reads the list a page ahead, its second page once the source refused, after the server turned that page away",
  STEP,
  async function (this: SdkCallWorld) {
    const state = stateOf(this);
    const sdk = await sdkOf(this.provider, state);
    state.armed = true;
    await this.provider.configure({ exhausted: { count: 1, after: 1, retryAfterSeconds: 1 } });
    this.refusal = undefined;
    let read = 0;
    try {
      for await (const page of sdk.numbersClient.list({ prefetch: 1 }).pages()) {
        read += 1;
        assert.ok(page.items.length > 0);
        await refusedAhead(state);
      }
    } catch (error) {
      this.refusal = error;
    }
    assert.equal(read, 1);
  },
);

Then("the caller's list cache holds nothing", STEP, async function (this: SdkCallWorld) {
  const state = stateOf(this);
  state.armed = false;
  await this.provider.clearSeen();
  await walk(this.provider, state);
  assert.equal((await this.provider.seen())[0]?.ifNoneMatch, "");
});

Given(
  "a batched widgets client, its list of parts cached, whose credential source marks its refusal, once switched on and the server received {int} request(s), as {string} saying {string}",
  STEP,
  async function (this: SdkCallWorld, after: number, code: RefusalCode, message: string) {
    const state = stateOf(this);
    switchedOn(this.provider, state, code, message, after);
    await this.provider.configure({ widgets: { w1: "anchor", w2: "buoy" }, parts: { w1: [["p1"]], w2: [["p1"], ["p2"]] } });
    await cacheList(this.provider, state, walkParts);
    await this.provider.clearSeen();
  },
);

When("the caller batch-reads widgets while the source refuses", STEP, async function (this: SdkCallWorld) {
  const state = stateOf(this);
  const sdk = await sdkOf(this.provider, state);
  state.armed = true;
  this.refusal = undefined;
  try {
    for await (const chunk of sdk.widgetsClient.batchGetWidgets(["w1", "w2"])) assert.fail(`${chunk.length} widgets were read`);
  } catch (error) {
    this.refusal = error;
  }
});

When("the caller lists the parts while the source refuses", STEP, async function (this: SdkCallWorld) {
  const state = stateOf(this);
  const sdk = await sdkOf(this.provider, state);
  state.armed = true;
  this.refusal = undefined;
  try {
    for await (const page of sdk.widgetsClient.listWidgetParts("w1").pages()) assert.fail(`${page.items.length} parts were read`);
  } catch (error) {
    this.refusal = error;
  }
});

When("the caller lists two pages of parts a page ahead, reading the second once the source answers again", STEP, async function (this: SdkCallWorld) {
  const state = stateOf(this);
  const sdk = await sdkOf(this.provider, state);
  state.armed = true;
  this.refusal = undefined;
  let read = 0;
  try {
    for await (const page of sdk.widgetsClient.listWidgetParts("w2", { prefetch: 1 }).pages()) {
      read += 1;
      assert.ok(page.items.length > 0);
      await refusedAhead(state);
      state.armed = false;
    }
  } catch (error) {
    this.refusal = error;
  }
  assert.equal(read, 1);
});

Then("every batched widget is refused as {string} saying {string}", function (this: SdkCallWorld, code: string, message: string) {
  assert.deepEqual(refusedAs(this.refusal), { code, message });
});

Then("the list of parts is refused as {string} saying {string}", function (this: SdkCallWorld, code: string, message: string) {
  assert.deepEqual(refusedAs(this.refusal), { code, message });
});

Then("the next list of parts carries no if-none-match", STEP, async function (this: SdkCallWorld) {
  const state = stateOf(this);
  state.armed = false;
  await this.provider.clearSeen();
  await walkParts(this.provider, state);
  const requests = await this.provider.seen();
  assert.equal(requests.length, 1);
  assert.equal(requests[0]?.ifNoneMatch, "");
});

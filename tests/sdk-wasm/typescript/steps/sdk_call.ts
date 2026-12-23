// SPDX-License-Identifier: MIT
/**
 * The world and shared steps of the TypeScript-only contracts: wasm load,
 * package values, node transport and list abort. The `sdk_call` contract has
 * its own steps in `tests/sdk-call/typescript`.
 *
 * Every call goes through the generated wrapper of the test service
 * (`@brefwiz/api-bones-test-service-sdk`) over the real wasm Layer 2, against a
 * real server on loopback that records what each request carried. The steps
 * hold no generated Layer 1, no `createClient` and no `@connectrpc/connect`
 * import: the server is a separate process, reached over its control endpoint
 * (`tests/sdk-call/typescript/steps/provider_process.ts`).
 */

import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";

import { After, AfterAll, Before, BeforeAll, Given, Then, When, World, setWorldConstructor } from "@cucumber/cucumber";
import type { Credential, CredentialAsk, SdkSession } from "@brefwiz/api-bones-sdk-runtime";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import { Provider } from "../../../sdk-call/typescript/steps/provider_process.ts";
import { AmbientContextManager, beginScenario, describe, endScenario, installTracer, settle } from "../../../sdk-call/typescript/steps/lane_support.ts";
import type { Sdk, Settled } from "../../../sdk-call/typescript/steps/lane_support.ts";
import type { View } from "../../../sdk-call/typescript/steps/object_support.ts";
import { readFirstPage, refusalOf, shared, startServer, stopServer } from "../../../sdk-call/typescript/steps/shared_steps.ts";

export { settle };

/** The SDK the scenario opened, or one opened now from the caller's session. */
export async function sdkOf(world: SdkCallWorld): Promise<Sdk> {
  world.opened ??= await apiBonesSdk(world.session(), { baseUrl: world.provider.url, defaultPageSize: world.defaultPageSize });
  return world.opened;
}

// --- the caller's tracer ---

installTracer();

const ambient = new AmbientContextManager();

// --- the server process ---

const provider = new Provider();

// --- the world of one scenario ---

export type { Sdk };
type NumbersList = ReturnType<Sdk["numbersClient"]["list"]>;
type NumbersPage = Awaited<ReturnType<NumbersList["firstPage"]>>;

/** Everything one scenario holds: the caller, the clients it drives and what they gave back. */
export class SdkCallWorld extends World {
  readonly provider = provider;
  /** Who the caller is, as its credential source answers. */
  caller = { subject: "", org: "", authorization: "Bearer caller" };
  /** Names this scenario on every request it sends, so the server drops a late request of a closed one. */
  readonly token = randomUUID();
  anonymous = false;
  /** The page size the numbers client asks for when a call names none. */
  defaultPageSize: number | undefined;

  /** The SDK the scenario opened from the caller's session, once it needs one. */
  opened: Sdk | undefined;

  widget: { id: string; name: string } | undefined;
  /** The numbers of the page last read under a server trust. */
  numbers: number[] = [];
  /** The views the caller opened, in order. */
  views: View[] = [];
  /** What the reload of a view answered, when it was not refused. */
  reloaded: View | undefined;
  /** The SDK of the second instance of the package's wasm module. */
  second: Sdk | undefined;
  /** The second module instance of the package. */
  secondModule: typeof import("@brefwiz/api-bones-test-service-sdk") | undefined;
  list: NumbersList | undefined;
  walk: AsyncIterator<NumbersPage> | undefined;
  /** Aborts the per-call signal the list was opened with. */
  abort: AbortController | undefined;
  pending: Promise<Settled<IteratorResult<NumbersPage>>> | undefined;
  pagesRead: number[][] = [];
  /** The parts of the pages the SDK returned. */
  receivedParts: Array<{ $typeName: string; kind: number }> = [];
  walkOver = false;
  refusal: unknown;
  /** The session the server answered to a session over a credential object. */
  answeredSession: string | undefined;
  /** What the last static function or constant the caller used answered. */
  staticAnswer: number | undefined;
  /** What a fresh process answered to a static call made before the SDK's init. */
  fresh: { before: string } | undefined;
  first: NumbersPage | undefined;

  /** The caller's session: the credential source every client of an SDK opened from it asks. */
  session(): SdkSession {
    return { credential: this.anonymous ? "anonymous" : (ask) => this.answer(ask) };
  }

  /** What the credential source answers to one ask of the core. */
  async answer({ refresh }: CredentialAsk): Promise<Credential> {
    if (refresh) this.caller.authorization = "Bearer refreshed";
    const { subject, org, authorization } = this.caller;
    return { subject, org, headers: { authorization, "x-sdk-call-scenario": this.token } };
  }
}

setWorldConstructor(SdkCallWorld);

/** The context manager and propagator a host registers, and a clean record of the tracer. */
Before({ tags: "@sdk-call" }, async function (this: SdkCallWorld, { pickle }) {
  await beginScenario(ambient, provider, { name: pickle.name, token: this.token });
});

After({ tags: "@sdk-call" }, async function (this: SdkCallWorld) {
  await this.walk?.return?.().catch(() => undefined);
  await endScenario(provider);
});

// --- scripting the server and the caller ---

BeforeAll({ timeout: 120_000 }, startServer(provider));
AfterAll(stopServer(provider));

Then("the call is refused with the platform code {string}", function (this: SdkCallWorld, platform: string) {
  assert.equal(refusalOf(this).platform, platform, `refused with ${String(this.refusal)}`);
});
Given("the numbers server has the pages {string}", shared.numbersServerHas);
Then("the walk is over", shared.walkIsOver);
Then("the call is refused with the code {string}", function (this: SdkCallWorld, code: string) {
  assert.equal(refusalOf(this).code, code, `refused with ${String(this.refusal)}`);
});
Given("the widget {string} has the parts {string}", async function (this: SdkCallWorld, id: string, pages: string) {
  await this.provider.configure({ parts: { [id]: pages.split("|").map((page) => page.split(",").filter((part) => part !== "")) } });
});
Given("the caller has aborted the signal of the list", shared.signalAborted);
Then("the refusal says {string}", function (this: SdkCallWorld, text: string) {
  assert.ok(this.refusal, "the call was refused");
  assert.ok(describe(this.refusal).includes(text), `refused with ${describe(this.refusal)}`);
});
Given("the SDK caller is {string} of organization {string}", function (this: SdkCallWorld, subject: string, org: string) {
  this.caller = { subject, org, authorization: "Bearer caller" };
});
Given("the caller is anonymous", function (this: SdkCallWorld) {
  this.anonymous = true;
});
When("the caller reads the next page of a new walk of the opened list", shared.nextPageOfNewWalk);
Given("the tracer does not record", shared.tracerDoesNotRecord);
Then("the caller received the pages {string}", shared.pagesReceived);
Given("the widgets server has the widget {string} named {string}", async function (this: SdkCallWorld, id: string, name: string) {
  await this.provider.configure({ widgets: { [id]: name } });
});
Given("the read after the abort has been refused as CANCELED", shared.readAfterAbortRefused);

// --- calls ---

When("the caller gets the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const sdk = await sdkOf(this);
  try {
    this.widget = await sdk.widgetsClient.getWidget(id);
  } catch (error) {
    this.refusal = error;
  }
});

/** Walks the parts of a widget by pages until the list ends or is refused. */
When(
  /^the caller lists the parts of the widget "([^"]*)"(?: with the page size (\d+))? through the SDK$/,
  async function (this: SdkCallWorld, id: string, size?: string) {
    const sdk = await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize });
    try {
      const options = size === undefined ? undefined : { pageSize: Number(size) };
      for await (const page of sdk.widgetsClient.listWidgetParts(id, options).pages()) {
        this.receivedParts = [...this.receivedParts, ...page.items];
      }
    } catch (error) {
      this.refusal = error;
    }
  },
);

Given("the caller has opened a list of the numbers through the SDK", async function (this: SdkCallWorld) {
  this.list = (await sdkOf(this)).numbersClient.list();
  this.walk = this.list.pages()[Symbol.asyncIterator]();
});

/** The caller chooses that no page is fetched ahead of the one it reads. */
Given("the caller has opened a list of the numbers without fetching ahead through the SDK", async function (this: SdkCallWorld) {
  this.list = (await sdkOf(this)).numbersClient.list({ prefetch: 0 });
  this.walk = this.list.pages()[Symbol.asyncIterator]();
});

Given("the caller has opened a list of the numbers with an abort signal without fetching ahead through the SDK", async function (this: SdkCallWorld) {
  this.abort = new AbortController();
  this.list = (await sdkOf(this)).numbersClient.list({ prefetch: 0, signal: this.abort.signal });
  this.walk = this.list.pages()[Symbol.asyncIterator]();
});

When("the caller reads the first page of the opened list", async function (this: SdkCallWorld) {
  await readFirstPage(this);
});

/** Reads one page of the walk, opening the list when no step has yet. */
async function readNext(world: SdkCallWorld): Promise<void> {
  const sdk = await sdkOf(world);
  world.walk ??= sdk.numbersClient.list().pages()[Symbol.asyncIterator]();
  const step = await world.walk.next();
  if (step.done) world.walkOver = true;
  else world.pagesRead = [...world.pagesRead, step.value.items.map((number) => number.value)];
}

Given("the caller has read the first/next page of the list", async function (this: SdkCallWorld) {
  await readNext(this);
});

When("the caller reads the next page of the list", async function (this: SdkCallWorld) {
  try {
    await readNext(this);
  } catch (error) {
    this.refusal = error;
  }
});

When("the caller cancels the list", function (this: SdkCallWorld) {
  assert.ok(this.walk, "a Given opened the list");
  assert.ok(this.list);
  this.list.cancel();
});

// --- what the caller got ---

// --- refusals ---

// --- what the server saw ---

Then("the server saw {int} request\\(s)", async function (this: SdkCallWorld, count: number) {
  assert.equal((await this.provider.seen()).length, count);
});

// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_cookie_jar.feature`:
 * each caller holds a cookie jar of its own, which every SDK of the generated
 * wrapper built for them is given, against the lane's server. The opener
 * package opens a session over the same jar.
 */

import assert from "node:assert/strict";

import { After, Before, Given, Then, When } from "@cucumber/cucumber";
import { init as initOpener, openSessionOver, whoAmIWithoutJar } from "@brefwiz/api-bones-test-service-opener";
import { apiBonesSdk, cookieJar } from "@brefwiz/api-bones-test-service-sdk";
import { Agent, getGlobalDispatcher, Pool, setGlobalDispatcher, type Dispatcher } from "undici";

import { numbersIn } from "./lane_support.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

type Jar = ReturnType<typeof cookieJar>;

const held = new WeakMap<SdkCallWorld, Map<string, Jar>>();

interface Refusal {
  connectCode?: string;
  message?: string;
}

function jarOf(world: SdkCallWorld, name: string): Jar {
  const found = held.get(world)?.get(name);
  assert.ok(found, `${name} holds a jar`);
  return found;
}

function admit(world: SdkCallWorld, name: string): void {
  const jars = held.get(world) ?? new Map<string, Jar>();
  jars.set(name, cookieJar());
  held.set(world, jars);
}

/** An SDK of a caller holding `jar`, of the server at `baseUrl`. */
function sessionOver(jar: Jar): Parameters<typeof apiBonesSdk>[0] {
  return { credential: "anonymous", onUnauthenticated: () => {}, cookieJar: jar };
}

let replaced: { global: Dispatcher; installed: Agent } | undefined;

/**
 * Under each scenario of this feature and of `sdk_call_env.feature` the application's global dispatcher
 * speaks cleartext HTTP/2 to the lane's server, on which a stream can be
 * refused unprocessed; the server's control endpoint stays on HTTP/1.1.
 */
Before({ tags: "@sdk-call" }, async function (this: SdkCallWorld, { pickle }) {
  if (!/sdk_(cookie_jar|call_env)\.feature$/.test(pickle.uri)) return;
  await initOpener();
  const served = new URL(this.provider.url).origin;
  // `useH2c` reaches a pool's connector only through its `connect` options.
  const installed = new Agent({
    factory: (origin, options) => new Pool(origin, { ...(options as Pool.Options), connect: { useH2c: new URL(origin).origin === served } as Pool.Options["connect"] }),
  });
  replaced = { global: getGlobalDispatcher(), installed };
  setGlobalDispatcher(installed);
});

After({ tags: "@sdk-call" }, async function () {
  if (replaced === undefined) return;
  const { global, installed } = replaced;
  replaced = undefined;
  setGlobalDispatcher(global);
  await installed.destroy();
});

Given("the caller {string} holds a cookie jar of their own", function (this: SdkCallWorld, name: string) {
  admit(this, name);
});

// `cookieJar` is imported from the generated SDK package, not the runtime.
Given("the caller {string} takes a cookie jar from the SDK package", function (this: SdkCallWorld, name: string) {
  admit(this, name);
});

// The wrapper offers a host no page cache to share: each SDK holds its own.
Given("the caller {string} holds a cookie jar of their own over a page cache the callers share", function (this: SdkCallWorld, name: string) {
  admit(this, name);
});

Given("the numbers server behind the jars has the pages {string}", async function (this: SdkCallWorld, pages: string) {
  await this.provider.configure({ pages: pages.split("|").map(numbersIn) });
});

When("{string} reads the first page of numbers twice over one client through the SDK", async function (this: SdkCallWorld, name: string) {
  const sdk = await apiBonesSdk(sessionOver(jarOf(this, name)), { baseUrl: this.provider.url });
  await sdk.numbersClient.list().firstPage();
  this.jarPage = (await sdk.numbersClient.list().firstPage()).items.map((number) => number.value);
});

When("{string} reads the first page of numbers through the SDK", async function (this: SdkCallWorld, name: string) {
  const sdk = await apiBonesSdk(sessionOver(jarOf(this, name)), { baseUrl: this.provider.url });
  this.jarPage = (await sdk.numbersClient.list().firstPage()).items.map((number) => number.value);
});

Then("{string} is answered the page {string}", function (this: SdkCallWorld, _name: string, numbers: string) {
  assert.equal(this.jarPage?.join(","), numbers);
});

Then("the last request offered the server a page revision", async function (this: SdkCallWorld) {
  assert.notEqual((await this.provider.seen()).at(-1)?.ifNoneMatch, "");
});

Then("the last request offered the server no page revision", async function (this: SdkCallWorld) {
  assert.equal((await this.provider.seen()).at(-1)?.ifNoneMatch, "");
});

async function opensASession(this: SdkCallWorld, name: string): Promise<void> {
  const sdk = await apiBonesSdk(sessionOver(jarOf(this, name)), { baseUrl: this.provider.url });
  const opened = await sdk.sessionClient.openSession();
  this.jarOpened.set(name, opened);
  this.answeredSession = opened;
}

When("{string} opens a session through the SDK", opensASession);

When("{string} opens a session through the SDK over the jar taken from the SDK package", opensASession);

Given("{string} has opened a session through the opener package", async function (this: SdkCallWorld, name: string) {
  const opened = await openSessionOver(this.provider.url, { cookieJar: jarOf(this, name) });
  this.jarOpened.set(name, opened);
});

When("the server asks the next session request for a new CSRF token", async function (this: SdkCallWorld) {
  await this.provider.configure({ staleCsrf: 1 });
});

When("the server refuses the next stream without processing it", async function (this: SdkCallWorld) {
  await this.provider.configure({ refuseUnprocessed: 1 });
});

When("{string} tries to open a session through the SDK", async function (this: SdkCallWorld, name: string) {
  const sdk = await apiBonesSdk(sessionOver(jarOf(this, name)), { baseUrl: this.provider.url });
  try {
    await sdk.sessionClient.openSession();
  } catch (error) {
    this.refusal = error;
  }
});

Then("{string} is refused the session as permission_denied", function (this: SdkCallWorld, _name: string) {
  assert.equal((this.refusal as Refusal | undefined)?.connectCode, "permission_denied");
});

Then("the server refused {int} stream unprocessed", async function (this: SdkCallWorld, count: number) {
  assert.equal(await this.provider.unprocessed(), count);
});

Then("the server saw {int} requests over the jar", async function (this: SdkCallWorld, count: number) {
  assert.equal((await this.provider.seen()).length, count);
});

Then("the server saw the last two requests carry the CSRF tokens {string} and then {string}", async function (this: SdkCallWorld, first: string, then: string) {
  assert.deepEqual((await this.provider.seen()).slice(-2).map((request) => request.csrf), [first, then]);
});

When("{string} asks who they are through the SDK", async function (this: SdkCallWorld, name: string) {
  const sdk = await apiBonesSdk(sessionOver(jarOf(this, name)), { baseUrl: this.provider.url });
  this.answeredSession = await sdk.sessionClient.whoAmI();
});

// The call is given the jar `name` holds as the host's, and the export takes it out of its env.
When("{string} asks who they are through the SDK with no cookie jar", async function (this: SdkCallWorld, name: string) {
  this.answeredSession = await whoAmIWithoutJar(this.provider.url, { cookieJar: jarOf(this, name) });
});

Then("the server saw the last request carry no cookie", async function (this: SdkCallWorld) {
  const last = (await this.provider.seen()).at(-1);
  assert.ok(last, "the server saw a request");
  assert.equal(last.cookie, "");
});

Then("{string} is answered the session {string} opened", function (this: SdkCallWorld, _name: string, owner: string) {
  const opened = this.jarOpened.get(owner);
  assert.ok(opened, "the server opened a named session");
  assert.equal(this.answeredSession, opened);
});

Then("the server saw the last request carry the cookie of the session {string} opened from the page origin of the server", async function (this: SdkCallWorld, owner: string) {
  const opened = this.jarOpened.get(owner);
  const last = (await this.provider.seen()).at(-1);
  assert.deepEqual({ cookie: last?.cookie, origin: last?.origin }, { cookie: `bw_session=${opened}`, origin: new URL(this.provider.url).origin });
});

Then("{string} is answered no session", function (this: SdkCallWorld, _name: string) {
  assert.equal(this.answeredSession, "");
});

When("{string} asks through the SDK for a client of the server over a jar of the page origin {string}", async function (this: SdkCallWorld, _name: string, origin: string) {
  this.refusal = await apiBonesSdk(sessionOver(cookieJar(origin)), { baseUrl: this.provider.url }).then(
    () => assert.fail("the client is refused"),
    (error: unknown) => error,
  );
});

When("{string} asks through the SDK for a client of an empty base address over a jar of the server's origin", async function (this: SdkCallWorld, _name: string) {
  this.refusal = await apiBonesSdk(sessionOver(cookieJar(new URL(this.provider.url).origin)), { baseUrl: "" }).then(
    () => assert.fail("the client is refused"),
    (error: unknown) => error,
  );
});

/** The origin of the lane's server, stated as an https one. */
function httpsOrigin(world: SdkCallWorld): string {
  return new URL(world.provider.url).origin.replace("http://", "https://");
}

When("{string} asks through the SDK for a client of the server's other address over the jar they hold", async function (this: SdkCallWorld, name: string) {
  const alias = await this.provider.alias();
  this.refusal = await apiBonesSdk(sessionOver(jarOf(this, name)), { baseUrl: alias }).then(
    () => assert.fail("the client is refused"),
    (error: unknown) => error,
  );
});

When("{string} asks through the SDK for a client of the server over a jar of its address under https", async function (this: SdkCallWorld, _name: string) {
  this.refusal = await apiBonesSdk(sessionOver(cookieJar(httpsOrigin(this))), { baseUrl: this.provider.url }).then(
    () => assert.fail("the client is refused"),
    (error: unknown) => error,
  );
});

Then("the refusal given to {string} names the https origin of the server", function (this: SdkCallWorld, _name: string) {
  const message = (this.refusal as Refusal | undefined)?.message;
  assert.ok(message?.includes(httpsOrigin(this)), message);
});

Then("{string} is refused the client as invalid_argument", function (this: SdkCallWorld, _name: string) {
  assert.equal((this.refusal as Refusal | undefined)?.connectCode, "invalid_argument");
});

Then("the refusal given to {string} names the page origin {string}", function (this: SdkCallWorld, _name: string, origin: string) {
  const message = (this.refusal as Refusal | undefined)?.message;
  assert.ok(message?.includes(origin), message);
});

Then("no request reached the jar's server", async function (this: SdkCallWorld) {
  assert.deepEqual(await this.provider.seen(), []);
});

// SPDX-License-Identifier: MIT
/**
 * `tests/features/connect_locale.feature`, answered through the browser entry
 * of `@brefwiz/api-bones-connect`, where a page publishes its locale.
 */

import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";

import { EmptySchema, StringValueSchema } from "@bufbuild/protobuf/wkt";
import { listCall, RevisionCache, type ListConfig, type Page } from "@brefwiz/api-bones-connect";
import { configureConnectTransport, createPlatformClient, localeInterceptor, setLocaleSource } from "@brefwiz/api-bones-connect/web";
import { createClient, type Interceptor } from "@connectrpc/connect";
import { After, Given, Then, When, World } from "@cucumber/cucumber";

interface LocaleWorld extends World {
  locale?: string;
  withdraw?: () => void;
  client?: Client;
  /** Whether the client is built without `createPlatformClient`. */
  builtAnotherWay?: boolean;
  cache?: RevisionCache;
  pages?: Page<string>[];
  /** What the server saw of the last call, as it echoed it back. */
  seen?: Headers;
}

type Call = (input: { value: string }, options: { headers?: Record<string, string>; onHeader(header: Headers): void }) => Promise<unknown>;
interface Client { read: Call; publicRead: Call; }

function method(name: string, localName: string) {
  return { kind: "rpc", name, localName, methodKind: "unary", input: StringValueSchema, output: EmptySchema, idempotency: 1, deprecated: false };
}

function service() {
  const methods = [method("Read", "read"), method("PublicRead", "publicRead")];
  const described = { kind: "service", typeName: "pkg.v1.LocaleService", methods, method: Object.fromEntries(methods.map((m) => [m.localName, m])) };
  for (const m of methods) Object.assign(m, { parent: described });
  return described as unknown as Parameters<typeof createPlatformClient>[0];
}

const policy = {
  schemaVersion: 1,
  methods: [
    {
      rpc: "/pkg.v1.LocaleService/PublicRead",
      procedure: "unary",
      idempotency: "NO_SIDE_EFFECTS",
      browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
      sensitivity: "NON_SENSITIVE",
      maxEncodedUrlBytes: 4096,
      publicRead: { maxAgeSeconds: 60, origins: "OWNER_CONFIRMED", orgField: { name: "org_handle", jsonName: "orgHandle", number: 1 } },
    },
  ],
};

const REVISION = "r1";

const echoingServer: typeof fetch = async (input, init) => {
  const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
  const language = new Headers(init?.headers).get("accept-language");
  // One list revision for every language: a held page revalidates as unchanged.
  const unchanged = new Headers(init?.headers).get("if-none-match") === `"${REVISION}"`;
  return new Response(new Uint8Array(), {
    status: 200,
    headers: {
      "content-type": "application/proto",
      "x-seen-url": url,
      "x-seen-credentials": init?.credentials ?? "",
      ...(language === null ? {} : { "x-seen-language": language }),
      ...(unchanged ? { "bones-not-modified": "1" } : {}),
    },
  });
};

function transport(interceptors: Interceptor[] = []) {
  const token = randomUUID();
  return configureConnectTransport({
    baseUrl: "https://app.example.com/app",
    profile: "webapp",
    policy,
    getToken: () => token,
    fetch: echoingServer,
    interceptors,
  });
}

function client(world: LocaleWorld): Client {
  world.client ??= (world.builtAnotherWay
    ? createClient(service(), transport([localeInterceptor()]))
    : createPlatformClient(service(), transport())) as unknown as Client;
  return world.client;
}

async function call(world: LocaleWorld, name: keyof Client, headers?: Record<string, string>): Promise<void> {
  world.seen = undefined;
  await client(world)[name]({ value: "sample" }, { headers, onHeader: (header) => { world.seen = header; } });
}

/** Walk a one-page list whose single item names the language it was asked in. */
async function readList(world: LocaleWorld): Promise<void> {
  world.cache ??= new RevisionCache(() => "viewer");
  const config: ListConfig<string> = {
    method: "/pkg.v1.LocaleService/Read",
    paging: { kind: "unary", itemField: "items", pageField: "page", requestPageField: "page" },
    cache: world.cache,
  };
  const list = listCall<string>(async (_request, options) => {
    let answered = new Headers();
    await client(world).read({ value: "sample" }, {
      headers: Object.fromEntries(new Headers(options.headers)),
      onHeader: (header) => { answered = header; options.onHeader?.(header); },
    });
    return { items: [answered.get("x-seen-language") ?? ""], page: { nextCursor: "", revision: REVISION } };
  }, {}, config);
  world.pages = [];
  for await (const page of list.pages()) world.pages.push(page);
}

function seen(world: LocaleWorld): Headers {
  if (!world.seen) throw new Error("no call was answered");
  return world.seen;
}

After({ tags: "@locale" }, function (this: LocaleWorld) {
  this.withdraw?.();
});

Given("a page that publishes the locale {string}", function (this: LocaleWorld, locale: string) {
  this.locale = locale;
  this.withdraw = setLocaleSource(() => this.locale);
});

Given("a page that publishes no locale", function (this: LocaleWorld) {
  this.locale = undefined;
});

Given("the viewer has switched to the locale {string}", function (this: LocaleWorld, locale: string) {
  this.locale = locale;
});

Given("its platform client has made a call", async function (this: LocaleWorld) {
  await call(this, "read");
});

Given("the page has withdrawn its locale", function (this: LocaleWorld) {
  this.withdraw?.();
});

Given("a client built another way with the locale interceptor", function (this: LocaleWorld) {
  this.builtAnotherWay = true;
});

Given(/^(?:its platform|that) client has read a cached list$/, async function (this: LocaleWorld) {
  await readList(this);
});

When("that client makes a call", async function (this: LocaleWorld) {
  await call(this, "read");
});

When("the same list is read again", async function (this: LocaleWorld) {
  await readList(this);
});

Then("the list is answered in {string} and not from the cache", function (this: LocaleWorld, language: string) {
  assert.deepEqual(this.pages?.map((page) => [page.items, page.fromCache]), [[[language], false]]);
});

When("its platform client makes a call", async function (this: LocaleWorld) {
  await call(this, "read");
});

When("the same platform client makes another call", async function (this: LocaleWorld) {
  await call(this, "read");
});

When("its platform client makes a call asking for the language {string}", async function (this: LocaleWorld, language: string) {
  await call(this, "read", { "accept-language": language });
});

When("its platform client makes a public read", async function (this: LocaleWorld) {
  await call(this, "publicRead");
});

Then("the call asks for the language {string}", function (this: LocaleWorld, language: string) {
  assert.equal(seen(this).get("x-seen-language"), language);
});

Then("the call sets no language", function (this: LocaleWorld) {
  assert.equal(seen(this).get("x-seen-language"), null);
});

Then("the call reached the public lane without credentials", function (this: LocaleWorld) {
  assert.ok(seen(this).get("x-seen-url")?.startsWith("https://app.example.com/public/app/"), seen(this).get("x-seen-url") ?? "");
  assert.equal(seen(this).get("x-seen-credentials"), "omit");
});

// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { rmSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { create, type DescMethodUnary, type DescService } from "@bufbuild/protobuf";
import { After, Given, Then, When, World } from "@cucumber/cucumber";
import { connectNodeAdapter } from "@connectrpc/connect-node";
import { Code } from "@connectrpc/connect";
import { anonymousSession, createPlatformClient, PageError, pagedClient, RevisionCache, type GeneratedMethodPolicyDocument } from "@brefwiz/api-bones-connect";
import { configureConnectTransport } from "@brefwiz/api-bones-connect/web";
import { compileContract } from "./descriptor_contract.ts";

const LIST_ONLY = `syntax = "proto3";
package contract.v1;
import "bones/v1/pagination.proto";
message ListNumbersRequest { bones.v1.PageRequest page = 1; }
message ListNumbersResponse { repeated uint32 items = 1; bones.v1.PageResponse page = 2; }
service Numbers {
  rpc List(ListNumbersRequest) returns (ListNumbersResponse) { option idempotency_level = NO_SIDE_EFFECTS; }
}`;
const JOURNAL = `syntax = "proto3";
package contract.v1;
import "bones/v1/pagination.proto";
message ListEntriesRequest { bones.v1.PageRequest page = 1; }
message AppendEntryRequest { uint32 entry = 1; }
message ListEntriesResponse { repeated uint32 items = 1; bones.v1.PageResponse page = 2; }
message AppendEntryResponse { repeated uint32 items = 1; bones.v1.PageResponse page = 2; }
service Journal {
  rpc ListEntries(ListEntriesRequest) returns (ListEntriesResponse) { option idempotency_level = NO_SIDE_EFFECTS; }
  rpc AppendEntry(AppendEntryRequest) returns (AppendEntryResponse);
}`;
const JOURNAL_POLICY: GeneratedMethodPolicyDocument = {
  schemaVersion: 3,
  methods: [{
    rpc: "/contract.v1.Journal/ListEntries",
    procedure: "unary",
    idempotency: "NO_SIDE_EFFECTS",
    browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
    sensitivity: "UNSPECIFIED",
    maxEncodedUrlBytes: 4096,
    paging: { kind: "unary", itemField: "items", pageField: "page", requestPageField: "page" },
  }, {
    rpc: "/contract.v1.Journal/AppendEntry",
    procedure: "unary",
    idempotency: "UNSPECIFIED",
    browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
    sensitivity: "UNSPECIFIED",
    maxEncodedUrlBytes: 4096,
  }],
};
const NEITHER = `syntax = "proto3";
package contract.v1;
message Ping { string id = 1; }
service Plain {
  rpc Get(Ping) returns (Ping) { option idempotency_level = NO_SIDE_EFFECTS; }
}`;
const LIST_POLICY: GeneratedMethodPolicyDocument = {
  schemaVersion: 3,
  methods: [{
    rpc: "/contract.v1.Numbers/List",
    procedure: "unary",
    idempotency: "NO_SIDE_EFFECTS",
    browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
    sensitivity: "UNSPECIFIED",
    maxEncodedUrlBytes: 4096,
    paging: { kind: "unary", itemField: "items", pageField: "page", requestPageField: "page" },
  }],
};

interface SeenListRequest { authorization: string; listCache: string; ifNoneMatch: string }
type OwnClient = { list(request: object): { pages(): AsyncIterable<{ items: number[]; fromCache: boolean }> } };
type JournalClient = {
  appendEntry(request: object): Promise<{ items: number[] }>;
  listEntries(request: object): { items(): AsyncIterable<number> };
};
interface UnbatchedPagingWorld extends World {
  unbatched?: {
    pages: number[][]; requests: number; server?: Server; workdir?: string; service?: DescService;
    seen: SeenListRequest[]; who: string; writes?: number; baseUrl?: string; cache?: RevisionCache; sourceDown?: boolean;
  };
  walkFailure?: unknown;
  constructionError?: unknown;
  items?: number[];
  written?: number[];
  journal?: JournalClient;
  walk?: { items: number[]; fromCache: boolean }[];
  replayed?: number;
}
const numbers = (list: string) => list.split(",").filter(Boolean).map(Number);
const unbatched = (world: UnbatchedPagingWorld) => world.unbatched ??= { pages: [], requests: 0, seen: [], who: "" };

After(async function (this: UnbatchedPagingWorld) {
  const s = this.unbatched;
  if (s?.server?.listening) await new Promise<void>(resolve => { s.server!.close(() => resolve()); s.server!.closeAllConnections(); });
  if (s?.workdir) rmSync(s.workdir, { recursive: true, force: true });
});

/** Starts the list service for the pages the world holds and names its base URL. */
async function servePages(s: NonNullable<UnbatchedPagingWorld["unbatched"]>): Promise<string> {
  const compiled = compileContract("bones-paged-without-batch", LIST_ONLY);
  s.workdir = compiled.workdir;
  s.service = compiled.registry.getService("contract.v1.Numbers")!;
  const method = s.service.methods[0] as DescMethodUnary;
  const handler = connectNodeAdapter({ routes(router) {
    router.rpc(method, async (request, context) => {
      s.requests++;
      const cursor = (request as unknown as { page?: { cursor: string } }).page?.cursor ?? "";
      const asked = {
        authorization: context.requestHeader.get("authorization") ?? "",
        listCache: context.requestHeader.get("bones-list-cache") ?? "",
        ifNoneMatch: context.requestHeader.get("if-none-match") ?? "",
      };
      s.seen.push(asked);
      if (!cursor && asked.listCache === "1" && asked.ifNoneMatch === '"r1"') {
        context.responseHeader.set("bones-not-modified", "1");
        return create(method.output);
      }
      const named = /^c(\d+)$/.exec(cursor);
      const index = named ? Number(named[1]) : 0;
      return { items: s.pages[index] ?? [], page: { nextCursor: index + 1 < s.pages.length ? `c${index + 1}` : "", revision: "r1" } } as never;
    });
  } });
  s.server = createServer(handler);
  await new Promise<void>(resolve => s.server!.listen(0, "127.0.0.1", resolve));
  return `http://127.0.0.1:${(s.server.address() as AddressInfo).port}`;
}

Given("a list-only service whose pages are {string}", function (this: UnbatchedPagingWorld, pages: string) {
  unbatched(this).pages = pages.split("|").map(numbers);
});
When("the caller reads every item of the list-only service through its platform client", async function (this: UnbatchedPagingWorld) {
  const s = unbatched(this);
  const baseUrl = await servePages(s);
  const transport = configureConnectTransport({ baseUrl, profile: "service", policy: LIST_POLICY, session: anonymousSession });
  const client = createPlatformClient(s.service!, transport, LIST_POLICY) as unknown as { list(request: object): { items(): AsyncIterable<number> } };
  const read: number[] = [];
  for await (const item of client.list({}).items()) read.push(item);
  this.items = read;
});

Given("a client whose transport carries the credential of {string}", async function (this: UnbatchedPagingWorld, who: string) {
  const s = unbatched(this);
  s.baseUrl = await servePages(s);
  s.who = who;
});
Given("a client whose transport carries the credential of {string} and whose caller holds a list cache", async function (this: UnbatchedPagingWorld, who: string) {
  const s = unbatched(this);
  s.baseUrl = await servePages(s);
  s.who = who;
  s.cache = new RevisionCache(() => {
    if (s.sourceDown) throw new Error("the identity source is down");
    return s.who;
  });
});
/** The transport to the world's service, carrying the caller's credential. */
function ownTransport(s: NonNullable<UnbatchedPagingWorld["unbatched"]>) {
  return configureConnectTransport({ baseUrl: s.baseUrl!, profile: "service", policy: LIST_POLICY, getToken: () => s.who });
}
/** The paged client over the world's service, holding the world's list cache. */
function ownPagedClient(s: NonNullable<UnbatchedPagingWorld["unbatched"]>): OwnClient {
  const transport = ownTransport(s);
  const client = createPlatformClient(s.service!, transport);
  return pagedClient(client, LIST_POLICY, s.cache) as unknown as OwnClient;
}
/**
 * Walks a list of another page size, so the walk under test finds the cache
 * occupied without having a chain of its own to replay. The requests of this
 * walk are not counted against the walk under test.
 */
Given("the caller's list cache holds the pages of an earlier walk", async function (this: UnbatchedPagingWorld) {
  const s = unbatched(this);
  await Array.fromAsync(ownPagedClient(s).list({ page: { pageSize: 7 } }).pages());
  assert.equal(s.cache!.isEmpty(), false);
  s.requests = 0;
  s.seen.length = 0;
});
Then("the caller's list cache holds no pages", function (this: UnbatchedPagingWorld) {
  assert.equal(unbatched(this).cache!.isEmpty(), true);
});
When("the caller walks the paged list-only service while its identity source stops answering after {int} pages", async function (this: UnbatchedPagingWorld, answered: number) {
  const s = unbatched(this);
  s.sourceDown = answered === 0;
  this.items = [];
  let delivered = 0;
  try {
    const transport = ownTransport(s);
    const client = pagedClient(createPlatformClient(s.service!, transport), LIST_POLICY, s.cache) as unknown as OwnClient;
    for await (const page of client.list({}).pages()) {
      this.items = [...this.items, ...page.items];
      if (++delivered === answered) s.sourceDown = true;
    }
  } catch (error) { this.walkFailure = error; }
});
Then("the paged walk fails as unavailable after {int} pages", function (this: UnbatchedPagingWorld, pages: number) {
  assert.ok(this.walkFailure instanceof PageError);
  assert.equal(this.walkFailure.cause.code, Code.Unavailable);
  assert.equal(this.walkFailure.deliveredPages, pages);
});
When("the caller walks the paged list-only service through that client", async function (this: UnbatchedPagingWorld) {
  const s = unbatched(this);
  this.walk = await Array.fromAsync(ownPagedClient(s).list({}).pages());
  this.items = this.walk.flatMap(page => page.items);
  this.replayed = (this.replayed ?? 0) + this.walk.filter(page => page.fromCache).length;
});
When("the credential of that client changes to {string}", function (this: UnbatchedPagingWorld, who: string) {
  unbatched(this).who = who;
});
Then("the list requests carried the credentials {string}", function (this: UnbatchedPagingWorld, expected: string) {
  assert.equal(unbatched(this).seen.map(request => request.authorization.replace(/^Bearer /, "")).join(","), expected);
});
Then("no list request asked for list caching", function (this: UnbatchedPagingWorld) {
  const { seen } = unbatched(this);
  assert.ok(seen.length > 0);
  assert.ok(seen.every(request => request.listCache === ""));
});
Then("every list request asked for list caching", function (this: UnbatchedPagingWorld) {
  const { seen } = unbatched(this);
  assert.ok(seen.length > 0);
  assert.ok(seen.every(request => request.listCache === "1"));
});
Then("no list request carried if-none-match", function (this: UnbatchedPagingWorld) {
  const { seen } = unbatched(this);
  assert.ok(seen.length > 0);
  assert.ok(seen.every(request => request.ifNoneMatch === ""));
});
Then("no page was replayed from the cache", function (this: UnbatchedPagingWorld) {
  assert.equal(this.replayed ?? 0, 0);
});
Then("the caller receives the numbers {string}", function (this: UnbatchedPagingWorld, expected: string) {
  assert.deepEqual(this.items, numbers(expected));
});
Then("the list-only service answered {int} list requests", function (this: UnbatchedPagingWorld, count: number) {
  assert.equal(unbatched(this).requests, count);
});

Given("a service with neither batch nor paging methods", function (this: UnbatchedPagingWorld) {
  const s = unbatched(this);
  const compiled = compileContract("bones-neither", NEITHER);
  s.workdir = compiled.workdir;
  s.service = compiled.registry.getService("contract.v1.Plain")!;
});
When("the SDK constructs a platform client for that service", function (this: UnbatchedPagingWorld) {
  const s = unbatched(this);
  const policy: GeneratedMethodPolicyDocument = { schemaVersion: 3, methods: [] };
  const transport = configureConnectTransport({ baseUrl: "http://127.0.0.1:1", profile: "service", policy, session: anonymousSession });
  try { createPlatformClient(s.service!, transport, policy); }
  catch (error) { this.constructionError = error; }
});
Then("platform client construction fails with {string}", function (this: UnbatchedPagingWorld, message: string) {
  assert.ok(this.constructionError instanceof Error);
  assert.ok(this.constructionError.message.includes(message));
});

Given("a journal service holding {string} whose write answers its entries", async function (this: UnbatchedPagingWorld, entries: string) {
  const s = unbatched(this);
  s.pages = [numbers(entries)];
  const compiled = compileContract("bones-journal", JOURNAL);
  s.workdir = compiled.workdir;
  s.service = compiled.registry.getService("contract.v1.Journal")!;
  s.writes = 0;
  const held = s.pages.flat();
  const [list, append] = s.service.methods as [DescMethodUnary, DescMethodUnary];
  s.server = createServer(connectNodeAdapter({ routes(router) {
    router.rpc(list, async () => {
      s.requests++;
      return { items: held, page: {} } as never;
    });
    router.rpc(append, async request => {
      s.writes = (s.writes ?? 0) + 1;
      held.push((request as unknown as { entry: number }).entry);
      return { items: held, page: {} } as never;
    });
  } }));
  await new Promise<void>(resolve => s.server!.listen(0, "127.0.0.1", resolve));
  const baseUrl = `http://127.0.0.1:${(s.server.address() as AddressInfo).port}`;
  const transport = configureConnectTransport({ baseUrl, profile: "service", policy: JOURNAL_POLICY, session: anonymousSession });
  this.journal = createPlatformClient(s.service, transport, JOURNAL_POLICY) as unknown as JournalClient;
});
When("the caller appends {int} to the journal", async function (this: UnbatchedPagingWorld, entry: number) {
  this.written = (await this.journal!.appendEntry({ entry })).items;
});
When("the caller then pages the journal through its platform client", async function (this: UnbatchedPagingWorld) {
  this.items = await Array.fromAsync(this.journal!.listEntries({}).items());
});
Then("the write answers the numbers {string} in one response", function (this: UnbatchedPagingWorld, expected: string) {
  assert.deepEqual(this.written, numbers(expected));
});
Then("the journal service answered {int} write requests and {int} list requests", function (this: UnbatchedPagingWorld, writes: number, lists: number) {
  assert.equal(unbatched(this).writes, writes);
  assert.equal(unbatched(this).requests, lists);
});

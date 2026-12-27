// SPDX-License-Identifier: MIT
import { StringValueSchema } from "@bufbuild/protobuf/wkt";
import { create } from "@bufbuild/protobuf";
import { Code, ConnectError, createContextValues, type Transport } from "@connectrpc/connect";
import { afterEach, describe, expect, it, vi } from "vitest";

import { descriptors } from "../../tests/typescript/steps/csrf_fixtures.ts";
import { coalescePolicy, heldServer, settle } from "../../tests/typescript/steps/coalesce_fixtures.ts";
import { coalesceReads, retireReads } from "./inflight.js";
import { indexGeneratedPolicy } from "./policy.js";
import { RateLimitedError } from "./retry.js";
import { configureConnectTransport, type SessionSource } from "./web.js";

const { unary, watch } = descriptors(StringValueSchema, StringValueSchema);

let origins = 0;

type Options = Parameters<typeof configureConnectTransport>[0];

interface Extra {
  session?: SessionSource;
  getToken?: () => string | null | undefined;
  /** Neither a session nor a bearer: the BFF's CSRF synchronizer is the identity. */
  bff?: boolean;
  profile?: Options["profile"];
  useGrpcWeb?: boolean;
  policy?: Options["policy"];
  baseUrl?: string;
}

function transportFor(fetch: typeof globalThis.fetch, extra: Extra = {}) {
  const { bff, session, getToken, ...rest } = extra;
  const who = bff
    ? {}
    : getToken
      ? { getToken }
      : { session: session ?? { snapshot: () => ({ identityKey: "ada" }) } };
  return configureConnectTransport({
    baseUrl: `https://c${++origins}.example.com/app`,
    profile: "webapp",
    policy: coalescePolicy,
    fetch,
    ...who,
    ...rest,
  });
}

type T = ReturnType<typeof transportFor>;

const call = (
  t: T,
  name: string,
  value = "monday",
  options: { signal?: AbortSignal; header?: HeadersInit; timeoutMs?: number } = {},
) => t.unary(unary(name), options.signal, options.timeoutMs, options.header, { value });

describe("in-flight read sharing", () => {
  it("sends concurrent identical POST reads once and hands each caller its own answer", async () => {
    const server = heldServer("day");
    const t = transportFor(server.fetch);
    const first = call(t, "GetDay");
    const second = call(t, "GetDay");
    server.release();
    const [a, b] = await Promise.all([first, second]);
    expect(server.received).toHaveLength(1);
    expect(server.received[0].httpMethod).toBe("POST");
    expect(a.message.value).toBe("day");
    expect(b.message.value).toBe("day");
    expect(a.message).not.toBe(b.message);
    expect(a.header).not.toBe(b.header);
    a.message.value = "changed";
    a.header.set("x-answer", "changed");
    expect(b.message.value).toBe("day");
    expect(b.header.get("x-answer")).toBe("day");
  });

  it("shares a GET read the same way", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    const both = Promise.all([call(t, "GetWeek"), call(t, "GetWeek")]);
    server.release();
    await both;
    expect(server.received.map((r) => r.httpMethod)).toEqual(["GET"]);
  });

  it("keeps nothing once the shared call settles", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    server.release();
    await call(t, "GetDay");
    await call(t, "GetDay");
    expect(server.received).toHaveLength(2);
  });

  it("sends reads of different requests or caller headers separately", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    const all = Promise.all([
      call(t, "GetDay", "monday"),
      call(t, "GetDay", "tuesday"),
      call(t, "GetDay", "monday", { header: { "x-view": "compact" } }),
    ]);
    server.release();
    await all;
    expect(server.received).toHaveLength(3);
  });

  it("never shares a write, retry-safe or undeclared", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    const all = Promise.all([call(t, "PutDay"), call(t, "PutDay"), call(t, "Book"), call(t, "Book")]);
    server.release();
    await all;
    expect(server.received.map((r) => r.method)).toEqual(["PutDay", "PutDay", "Book", "Book"]);
  });

  it("never shares a call carrying context values", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    const all = Promise.all([
      t.unary(unary("GetDay"), undefined, undefined, undefined, { value: "x" }, createContextValues()),
      t.unary(unary("GetDay"), undefined, undefined, undefined, { value: "x" }, createContextValues()),
    ]);
    server.release();
    await all;
    expect(server.received).toHaveLength(2);
  });

  it("never shares a read between session identities", async () => {
    const server = heldServer();
    let who = "ada";
    const t = transportFor(server.fetch, { session: { snapshot: () => ({ identityKey: who }) } });
    const first = call(t, "GetDay");
    who = "grace";
    const second = call(t, "GetDay");
    const third = call(t, "GetDay");
    server.release();
    await Promise.all([first, second, third]);
    expect(server.received).toHaveLength(2);
  });

  it("never shares a read between bearer tokens", async () => {
    const server = heldServer();
    let token = "token-a";
    const t = transportFor(server.fetch, { getToken: () => token });
    const first = call(t, "GetDay");
    await vi.waitFor(() => expect(server.received).toHaveLength(1));
    token = "token-b";
    const second = call(t, "GetDay");
    server.release();
    await Promise.all([first, second]);
    expect(server.received.map((r) => r.headers.get("authorization"))).toEqual([
      "Bearer token-a",
      "Bearer token-b",
    ]);
  });

  it("does not join a read sent before retireReads, whose callers keep its answer", async () => {
    const server = heldServer("day");
    const t = transportFor(server.fetch);
    const before = call(t, "GetDay");
    await vi.waitFor(() => expect(server.received).toHaveLength(1));
    retireReads();
    const after = [call(t, "GetDay"), call(t, "GetDay")];
    server.release();
    const answers = await Promise.all([before, ...after]);
    expect(server.received).toHaveLength(2);
    expect(answers.map((a) => a.message.value)).toEqual(["day", "day", "day"]);
  });

  it.each(["PutDay", "Book"])("does not join a read sent before the write %s finished", async (write) => {
    const server = heldServer("day");
    const t = transportFor(server.fetch);
    server.answerAtOnce(write);
    const before = call(t, "GetDay");
    await vi.waitFor(() => expect(server.received).toHaveLength(1));
    await call(t, write);
    const after = call(t, "GetDay");
    server.release();
    await Promise.all([before, after]);
    expect(server.received.map((r) => r.method)).toEqual(["GetDay", write, "GetDay"]);
  });

  it("does not join a read sent before a write that failed", async () => {
    const server = heldServer("day");
    const t = transportFor(server.fetch);
    const before = call(t, "GetDay");
    await vi.waitFor(() => expect(server.received).toHaveLength(1));
    const gone = new AbortController();
    const write = call(t, "Book", "monday", { signal: gone.signal });
    await vi.waitFor(() => expect(server.received).toHaveLength(2));
    gone.abort();
    await expect(write).rejects.toMatchObject({ code: Code.Canceled });
    const after = call(t, "GetDay");
    server.release();
    await Promise.all([before, after]);
    expect(server.received.map((r) => r.method)).toEqual(["GetDay", "Book", "GetDay"]);
  });

  it("lets one caller abort while the others keep the shared call", async () => {
    const server = heldServer("day");
    const t = transportFor(server.fetch);
    const leaving = new AbortController();
    const first = call(t, "GetDay", "monday", { signal: leaving.signal });
    const second = call(t, "GetDay");
    await vi.waitFor(() => expect(server.received).toHaveLength(1));
    leaving.abort();
    await expect(first).rejects.toMatchObject({ code: Code.Canceled });
    expect(server.received[0].signal?.aborted).toBe(false);
    server.release();
    expect((await second).message.value).toBe("day");
    expect(server.received).toHaveLength(1);
  });

  it("aborts the shared call once every caller has left, and never joins it again", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    const a = new AbortController();
    const b = new AbortController();
    const first = call(t, "GetDay", "monday", { signal: a.signal });
    const second = call(t, "GetDay", "monday", { signal: b.signal });
    await vi.waitFor(() => expect(server.received).toHaveLength(1));
    a.abort();
    b.abort();
    await expect(first).rejects.toMatchObject({ code: Code.Canceled });
    await expect(second).rejects.toMatchObject({ code: Code.Canceled });
    await settle();
    expect(server.received[0].signal?.aborted).toBe(true);
    const third = call(t, "GetDay");
    server.release();
    await third;
    expect(server.received).toHaveLength(2);
  });

  it("sends a call whose signal is already aborted on its own", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    const shared = call(t, "GetDay");
    const gone = new AbortController();
    gone.abort();
    await expect(call(t, "GetDay", "monday", { signal: gone.signal })).rejects.toMatchObject({
      code: Code.Canceled,
    });
    server.release();
    await shared;
  });

  it("hands every caller the refusal and keeps nothing after it", async () => {
    const server = heldServer();
    server.refuse();
    const t = transportFor(server.fetch);
    const both = Promise.allSettled([call(t, "GetDay"), call(t, "GetDay")]);
    server.release();
    const outcomes = await both;
    expect(server.received).toHaveLength(1);
    for (const outcome of outcomes) {
      expect(outcome.status).toBe("rejected");
      expect(ConnectError.from((outcome as PromiseRejectedResult).reason).code).toBe(Code.NotFound);
    }
    await call(t, "GetDay").catch(() => undefined);
    expect(server.received).toHaveLength(2);
  });

  it("shares a read the same way on the service profile, and still sends a write alone", async () => {
    const server = heldServer("day");
    const t = transportFor(server.fetch, { profile: "service" });
    const reads = Promise.all([call(t, "GetDay"), call(t, "GetDay")]);
    const writes = Promise.all([call(t, "Book"), call(t, "Book")]);
    server.release();
    const [a, b] = await reads;
    await writes;
    expect(a.message.value).toBe("day");
    expect(b.message.value).toBe("day");
    expect(server.received.map((r) => r.method).sort()).toEqual(["Book", "Book", "GetDay"]);
  });

  it("shares a read the same way over gRPC-Web, and still sends a write alone", async () => {
    const server = heldServer("day");
    const t = transportFor(server.fetch, { useGrpcWeb: true });
    const reads = Promise.allSettled([call(t, "GetDay"), call(t, "GetDay")]);
    const writes = Promise.allSettled([call(t, "Book"), call(t, "Book")]);
    server.release();
    await reads;
    await writes;
    expect(server.received.map((r) => r.method).sort()).toEqual(["Book", "Book", "GetDay"]);
  });

  it("sends concurrent identical reads once on the anonymous GET lane, each caller with its own copy", async () => {
    const publicPolicy = {
      schemaVersion: 1,
      methods: [
        {
          rpc: "/pkg.v1.SessionService/GetPublic",
          procedure: "unary",
          idempotency: "NO_SIDE_EFFECTS",
          browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
          sensitivity: "NON_SENSITIVE",
          maxEncodedUrlBytes: 4096,
          publicRead: {
            maxAgeSeconds: 60,
            origins: "OWNER_CONFIRMED",
            orgField: { name: "org_handle", jsonName: "orgHandle", number: 1 },
          },
        },
      ],
    };
    const server = heldServer("open");
    const t = transportFor(server.fetch, { policy: publicPolicy, getToken: () => "secret-bearer" });
    const both = Promise.all([call(t, "GetPublic"), call(t, "GetPublic")]);
    server.release();
    const [a, b] = await both;
    expect(server.received).toHaveLength(1);
    expect(server.received[0].httpMethod).toBe("GET");
    expect(server.received[0].headers.get("authorization")).toBeNull();
    expect(a.message.value).toBe("open");
    expect(b.message.value).toBe("open");
    expect(a.message).not.toBe(b.message);
    a.message.value = "changed";
    expect(b.message.value).toBe("open");
  });

  it("never shares reads of different timeouts, and shares equal header sets in any order or case", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch);
    const timeouts = Promise.all([
      call(t, "GetDay", "monday", { timeoutMs: 1000 }),
      call(t, "GetDay", "monday", { timeoutMs: 2000 }),
    ]);
    server.release();
    await timeouts;
    expect(server.received).toHaveLength(2);

    const server2 = heldServer();
    const t2 = transportFor(server2.fetch);
    const headers = Promise.all([
      call(t2, "GetDay", "monday", {
        header: [
          ["X-A", "1"],
          ["x-b", "2"],
        ],
      }),
      call(t2, "GetDay", "monday", { header: { "x-b": "2", "x-a": "1" } }),
    ]);
    server2.release();
    await headers;
    expect(server2.received).toHaveLength(1);
  });

  it("hands each caller of a refused shared call its own error", async () => {
    const server = heldServer();
    server.refuse();
    const t = transportFor(server.fetch);
    const both = Promise.allSettled([call(t, "GetDay"), call(t, "GetDay")]);
    server.release();
    const [first, second] = await both;
    expect(server.received).toHaveLength(1);
    expect(first.status).toBe("rejected");
    expect(second.status).toBe("rejected");
    const a = (first as PromiseRejectedResult).reason as ConnectError;
    const b = (second as PromiseRejectedResult).reason as ConnectError;
    expect(a).toBeInstanceOf(ConnectError);
    expect(b).toBeInstanceOf(ConnectError);
    expect(a).not.toBe(b);
    expect(a.code).toBe(Code.NotFound);
    expect(b.code).toBe(a.code);
    expect(b.rawMessage).toBe(a.rawMessage);
    expect(a.metadata).not.toBe(b.metadata);
    a.metadata.set("x-mark", "a");
    expect(b.metadata.get("x-mark")).toBeNull();
  });
});

describe("in-flight read sharing without a known credential", () => {
  afterEach(() => vi.unstubAllGlobals());

  const bffTransport = (fetch: typeof globalThis.fetch) => {
    const t = transportFor(fetch, { bff: true });
    const key = `brefwiz.csrf-synchronizer:https://c${origins}.example.com`;
    const store = new Map<string, string>();
    vi.stubGlobal("sessionStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    });
    return { t, synchronizer: (token: string | null) => (token === null ? store.delete(key) : store.set(key, token)) };
  };

  it("never shares a BFF read between different CSRF synchronizers", async () => {
    const server = heldServer();
    const { t, synchronizer } = bffTransport(server.fetch);
    synchronizer("sync-a");
    const first = call(t, "GetDay");
    synchronizer("sync-b");
    const second = call(t, "GetDay");
    const third = call(t, "GetDay");
    server.release();
    await Promise.all([first, second, third]);
    expect(server.received).toHaveLength(2);
  });

  it("shares a BFF read under the same CSRF synchronizer", async () => {
    const server = heldServer();
    const { t, synchronizer } = bffTransport(server.fetch);
    synchronizer("sync-a");
    const both = Promise.all([call(t, "GetDay"), call(t, "GetDay")]);
    server.release();
    await both;
    expect(server.received).toHaveLength(1);
  });

  it("sends each BFF read on its own when no synchronizer is known", async () => {
    const server = heldServer();
    const { t } = bffTransport(server.fetch);
    const both = Promise.all([call(t, "GetDay"), call(t, "GetDay")]);
    server.release();
    await both;
    expect(server.received).toHaveLength(2);
  });

  it.each([
    ["null", () => null],
    ["empty", () => ""],
  ])("sends each read on its own when getToken returns %s", async (_name, getToken) => {
    const server = heldServer();
    const t = transportFor(server.fetch, { getToken });
    const both = Promise.all([call(t, "GetDay"), call(t, "GetDay")]);
    server.release();
    await both;
    expect(server.received).toHaveLength(2);
  });

  it("refuses each read, sending none, when the session has no identity key", async () => {
    const server = heldServer();
    const t = transportFor(server.fetch, { session: { snapshot: () => ({ identityKey: "" }) } });
    const both = Promise.allSettled([call(t, "GetDay"), call(t, "GetDay")]);
    server.release();
    const results = await both;
    for (const r of results) {
      if (r.status !== "rejected") throw new Error("expected rejection");
      expect(r.reason).toBeInstanceOf(ConnectError);
      expect(r.reason).toMatchObject({ code: Code.Unauthenticated });
      expect(String(r.reason.message)).toContain("batch identity changed");
    }
    expect(server.received).toHaveLength(0);
  });
});

describe("in-flight read sharing, transport level", () => {
  const policyByRpc = indexGeneratedPolicy(coalescePolicy);
  const getDay = unary("GetDay");

  const inner = () => {
    const response = {
      stream: false as const,
      service: getDay.parent,
      method: getDay,
      header: new Headers(),
      trailer: new Headers(),
      message: create(StringValueSchema, { value: "day" }),
    };
    const unaryCall = vi.fn(() => Promise.resolve(response));
    const streamCall = vi.fn(() => Promise.resolve({}));
    return { transport: { unary: unaryCall, stream: streamCall } as unknown as Transport, unaryCall, streamCall };
  };

  it("hands each caller of a rate-limited shared call its own RateLimitedError", async () => {
    const refusal = new ConnectError("quota", Code.ResourceExhausted, { "retry-after": "7" });
    refusal.details = [{ type: "pkg.v1.Detail", value: new Uint8Array([1]) }];
    const unaryCall = vi.fn(() => Promise.reject(new RateLimitedError(7000, refusal)));
    const t = coalesceReads({ unary: unaryCall } as unknown as Transport, policyByRpc, () => "ada");
    const read = () => t.unary(getDay, undefined, undefined, undefined, { value: "monday" }).catch((e: unknown) => e);
    const [a, b] = (await Promise.all([read(), read()])) as RateLimitedError[];
    expect(unaryCall).toHaveBeenCalledTimes(1);
    expect(a).not.toBe(b);
    for (const error of [a, b]) {
      expect(error).toBeInstanceOf(RateLimitedError);
      expect(error.retryAfterMs).toBe(7000);
      expect(error.code).toBe(Code.ResourceExhausted);
      expect(error.rawMessage).toBe("quota");
      expect(error.metadata.get("retry-after")).toBe("7");
      expect(error.details).toEqual(refusal.details);
      expect(error.cause).toBeInstanceOf(ConnectError);
    }
    expect(a.metadata).not.toBe(b.metadata);
    expect(a.details).not.toBe(b.details);
    expect(a.cause).not.toBe(b.cause);
  });

  it("sends a call alone when the identity cannot be read", async () => {
    const { transport, unaryCall } = inner();
    const t = coalesceReads(transport, policyByRpc, () => {
      throw new Error("identity unreadable");
    });
    await Promise.all([
      t.unary(getDay, undefined, undefined, undefined, { value: "monday" }),
      t.unary(getDay, undefined, undefined, undefined, { value: "monday" }),
    ]);
    expect(unaryCall).toHaveBeenCalledTimes(2);
  });

  it("sends a call alone when the identity is null", async () => {
    const { transport, unaryCall } = inner();
    const t = coalesceReads(transport, policyByRpc, () => null);
    await Promise.all([
      t.unary(getDay, undefined, undefined, undefined, { value: "monday" }),
      t.unary(getDay, undefined, undefined, undefined, { value: "monday" }),
    ]);
    expect(unaryCall).toHaveBeenCalledTimes(2);
  });

  it("passes streams through unshared with the arguments given", () => {
    const { transport, streamCall } = inner();
    const t = coalesceReads(transport, policyByRpc, () => "ada");
    const method = watch() as never;
    const signal = new AbortController().signal;
    const header = { "x-a": "1" };
    const context = createContextValues();
    t.stream(method, signal, 500, header, (async function* () {})(), context);
    t.stream(method, signal, 500, header, (async function* () {})(), context);
    expect(streamCall).toHaveBeenCalledTimes(2);
    for (const args of streamCall.mock.calls as unknown as unknown[][]) {
      expect(args[0]).toBe(method);
      expect(args[1]).toBe(signal);
      expect(args[2]).toBe(500);
      expect(args[3]).toBe(header);
      expect(args[5]).toBe(context);
    }
  });
});

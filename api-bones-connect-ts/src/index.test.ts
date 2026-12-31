// SPDX-License-Identifier: MIT
import type { DescMethodUnary } from "@bufbuild/protobuf";
import { EmptySchema, StringValueSchema } from "@bufbuild/protobuf/wkt";
import { Code, ConnectError } from "@connectrpc/connect";
import { createServer as createHttpServer } from "node:http";
import { createServer, type AddressInfo, type Socket } from "node:net";
import { describe, expect, it, vi } from "vitest";

import {
  DEFAULT_BACKOFF,
  computeBackoffDelay,
  resolveBackoff,
} from "./backoff.js";
import {
  MAX_CONNECT_GET_URL_BYTES,
  assertSupportedPolicySchema,
  eligibleBrowserReadPolicy,
  indexGeneratedPolicy,
} from "./policy.js";
import { configureNodeConnectTransport } from "./node.js";
import {
  ConnectionFactsRecorder,
  makeConnectionDiagnosticsInterceptor,
  type ConnectionFacts,
} from "./node-diagnostics.js";
import {
  MAX_RETRY_ATTEMPTS,
  RetryThrottle,
  isConnectionWriteFailure,
  makeConnectionFailureNormalizer,
  MAX_THROTTLE_WAIT_MS,
  RateLimitedError,
  makeRetryInterceptor,
  isRetryableMethod,
  serverPushbackMs,
  type RetryEvent,
} from "./retry.js";
import { scopedCallOptions } from "./scoped.js";
import {
  IF_MATCH_ANY,
  isPreconditionedMethod,
  makePreconditionInterceptor,
} from "./precondition.js";
import type { GeneratedMethodPolicy } from "./policy.js";

const method = (over: Record<string, unknown> = {}) => ({
  rpc: "/svc.v1.S/Get",
  procedure: "unary",
  idempotency: "NO_SIDE_EFFECTS",
  browserCache: { scope: "PRIVATE", maxAgeSeconds: 60 },
  sensitivity: "NON_SENSITIVE",
  maxEncodedUrlBytes: 1024,
  ...over,
});

describe("backoff", () => {
  // Pinned by value, not shape. These numbers moved from core-ui and are
  // consumed by its subscription hooks; changing them while relocating the
  // module would silently retime every reconnect.
  it("keeps the defaults it was moved with", () => {
    expect(DEFAULT_BACKOFF).toEqual({
      initialDelayMs: 500,
      maxDelayMs: 30000,
      multiplier: 2,
    });
  });

  it("grows exponentially, caps, and floors with injected randomness", () => {
    const config = resolveBackoff();
    expect(computeBackoffDelay(0, config, () => 1)).toBe(500);
    expect(computeBackoffDelay(1, config, () => 1)).toBe(1000);
    // capped, not 500 * 2^10
    expect(computeBackoffDelay(10, config, () => 1)).toBe(30000);
  });

  it("treats negative attempts as zero rather than inverting the delay", () => {
    const config = resolveBackoff();
    expect(computeBackoffDelay(-5, config, () => 1)).toBe(500);
  });
});

describe("policy", () => {
  const paging = {
    kind: "stream",
    streamOf: "ListWidgets",
    itemField: "widgets",
    pageField: "page",
    requestPageField: "page",
  };
  const batch = {
    kind: "get",
    method: "GetWidget",
    keyField: "id",
    keysField: "ids",
    resultsField: "results",
  };

  it.each([1, 2, 3])("indexes a well-formed schema %s document", (schemaVersion) => {
    const index = indexGeneratedPolicy({ schemaVersion, methods: [method()] });
    expect(index.size).toBe(1);
  });

  it("indexes schema 3 paging and batch fields without dropping their declarations", () => {
    const pageMethod = method({ rpc: "/svc.v1.S/ListWidgets", procedure: "streaming", paging });
    const batchMethod = method({ rpc: "/svc.v1.S/BatchGetWidgets", batch });
    const index = indexGeneratedPolicy({ schemaVersion: 3, methods: [pageMethod, batchMethod] });
    expect([...index.values()]).toEqual([pageMethod, batchMethod]);
  });

  it.each([
    ["paging is not an object", { paging: null }],
    ["paging kind is unknown", { paging: { ...paging, kind: "offset" } }],
    ...["itemField", "pageField", "requestPageField"].flatMap((field) =>
      ["", 1, undefined].map((value) => [
        `paging ${field} is ${String(value)}`,
        { paging: { ...paging, [field]: value } },
      ]),
    ),
    ["paging streamOf is not a string", { paging: { ...paging, streamOf: 1 } }],
    ["batch is not an object", { batch: null }],
    ["batch kind is unknown", { batch: { ...batch, kind: "write" } }],
    ...["method", "keyField", "keysField", "resultsField"].flatMap((field) =>
      ["", 1, undefined].map((value) => [
        `batch ${field} is ${String(value)}`,
        { batch: { ...batch, [field]: value } },
      ]),
    ),
  ])("refuses malformed schema 3 declarations: %s", async (_description, declaration) => {
    const policy = { schemaVersion: 3, methods: [method(declaration as Record<string, unknown>)] };
    expect(indexGeneratedPolicy(policy).size).toBe(0);
    await expect(configureNodeConnectTransport({
      baseUrl: "https://svc",
      profile: "service",
      policy,
    })).rejects.toThrow(new Error(
      "configureNodeConnectTransport: connect-method-policy.json is malformed or has " +
        "duplicate RPC entries. Regenerate it (check-connect-read-profile.py --write) " +
        "rather than hand-editing.",
    ));
  });

  it.each([0, 4, null, undefined, "2"])("fails closed on unsupported schema %s", (schemaVersion) => {
    expect(indexGeneratedPolicy({ schemaVersion, methods: [method()] }).size).toBe(0);
  });

  it.each([1, 2, 3])("accepts schema %s and an absent policy", (schemaVersion) => {
    expect(() => assertSupportedPolicySchema({ schemaVersion, methods: [] })).not.toThrow();
    expect(() => assertSupportedPolicySchema(undefined)).not.toThrow();
  });

  it.each([
    [0, "0"],
    [4, "4"],
    [null, "null"],
    ["2", '"2"'],
    [undefined, "missing"],
  ])("refuses schema %s, naming the version found and the versions supported", (schemaVersion, found) => {
    expect(() => assertSupportedPolicySchema({ schemaVersion, methods: [] })).toThrow(
      `schemaVersion ${found} is not supported; supported versions: 1, 2, 3`,
    );
  });

  it("refuses a policy that is not an object", () => {
    expect(() => assertSupportedPolicySchema([])).toThrow(/schemaVersion missing is not supported/);
  });

  // Fail-closed is the security property: a partially-parseable policy must
  // grant nothing, not the subset that happened to parse.
  it.each([1, 2, 3])("fails closed to an empty index on a duplicate rpc in schema %s", (schemaVersion) => {
    const index = indexGeneratedPolicy({
      schemaVersion,
      methods: [method(), method()],
    });
    expect(index.size).toBe(0);
  });

  it.each([1, 2, 3])("fails closed on a malformed entry in schema %s", (schemaVersion) => {
    const index = indexGeneratedPolicy({
      schemaVersion,
      methods: [method(), method({ browserCache: { scope: "BOGUS", maxAgeSeconds: 1 } })],
    });
    expect(index.size).toBe(0);
  });

  it("rejects a url budget above the protocol ceiling", () => {
    expect(eligibleBrowserReadPolicy(method({ maxEncodedUrlBytes: MAX_CONNECT_GET_URL_BYTES + 1 })))
      .toBeNull();
  });

  it("refuses browser reads for sensitive or side-effecting methods", () => {
    expect(eligibleBrowserReadPolicy(method({ sensitivity: "UNSPECIFIED" }))).toBeNull();
    expect(eligibleBrowserReadPolicy(method({ idempotency: "IDEMPOTENT" }))).toBeNull();
    expect(eligibleBrowserReadPolicy(method({ idempotency: "NON_IDEMPOTENT" }))).toBeNull();
    expect(eligibleBrowserReadPolicy(method({ sensitivity: "SENSITIVE" }))).toBeNull();
    expect(eligibleBrowserReadPolicy(method({ browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 } })))
      .toBeNull();
  });
});

describe("explicit policy declarations", () => {
  it.each([1, 2, 3])("parses NON_IDEMPOTENT and SENSITIVE as declared in schema %s", (schemaVersion) => {
    const index = indexGeneratedPolicy({
      schemaVersion,
      methods: [method({ idempotency: "NON_IDEMPOTENT", sensitivity: "SENSITIVE" })],
    });
    const parsed = index.get("/svc.v1.S/Get");
    expect(parsed?.idempotency).toBe("NON_IDEMPOTENT");
    expect(parsed?.sensitivity).toBe("SENSITIVE");
  });

  it.each([1, 2, 3])("reads unknown declarations conservatively in schema %s", (schemaVersion) => {
    const index = indexGeneratedPolicy({
      schemaVersion,
      methods: [method({ idempotency: "FUTURE_VALUE", sensitivity: "FUTURE_VALUE" })],
    });
    const parsed = index.get("/svc.v1.S/Get");
    expect(parsed?.idempotency).toBe("NON_IDEMPOTENT");
    expect(parsed?.sensitivity).toBe("SENSITIVE");
    expect(isPreconditionedMethod(parsed)).toBe(true);
    expect(isRetryableMethod(parsed)).toBe(false);
    expect(eligibleBrowserReadPolicy(parsed)).toBeNull();
  });

  it("still fails closed on a non-string declaration", () => {
    expect(indexGeneratedPolicy({ schemaVersion: 1, methods: [method({ idempotency: 7 })] }).size)
      .toBe(0);
  });

  it("treats NON_IDEMPOTENT as mutating, preconditioned and never retried", () => {
    const policy = indexGeneratedPolicy({
      schemaVersion: 1,
      methods: [method({ idempotency: "NON_IDEMPOTENT" })],
    }).get("/svc.v1.S/Get");
    expect(isPreconditionedMethod(policy)).toBe(true);
    expect(isRetryableMethod(policy)).toBe(false);
  });
});

describe("node transport", () => {
  // Outside-the-mesh identity, so these cases exercise composition rather than
  // the Workload API. An in-fleet caller passes none of this.
  const outsideMesh = { cert: "CERT", key: "KEY", ca: "CA" };

  // A Node process cannot issue a browser request, so accepting "webapp" would
  // accept a composition-root mistake silently.
  it("rejects the webapp profile instead of downgrading it", async () => {
    await expect(
      configureNodeConnectTransport({ baseUrl: "https://svc", profile: "webapp" }),
    ).rejects.toThrow(/must be "service"/);
  });

  it("builds a transport for the service profile", async () => {
    const transport = await configureNodeConnectTransport({
      baseUrl: "https://svc",
      profile: "service",
      tls: outsideMesh,
    });
    expect(transport).toHaveProperty("unary");
    expect(transport).toHaveProperty("stream");
  });

  it("close destroys the h1 agent's sockets and is idempotent", async () => {
    const sockets = new Set<Socket>();
    const server = createHttpServer((_req, res) => res.end("ok"));
    server.on("connection", (s) => sockets.add(s));
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const { port } = server.address() as AddressInfo;
    try {
      const transport = await configureNodeConnectTransport({
        baseUrl: `http://127.0.0.1:${port}`,
        profile: "service",
        httpVersion: "1.1",
      });
      const method = {
        kind: "rpc",
        name: "Get",
        localName: "get",
        parent: { typeName: "pkg.v1.Svc" },
        methodKind: "unary",
        input: StringValueSchema,
        output: EmptySchema,
        idempotency: 0,
        deprecated: false,
      } as unknown as DescMethodUnary<typeof StringValueSchema, typeof EmptySchema>;
      await transport
        .unary(method, undefined, undefined, undefined, { value: "x" })
        .catch(() => undefined);
      expect(sockets.size).toBeGreaterThan(0);
      transport.close();
      transport.close();
      await vi.waitFor(() => {
        for (const s of sockets) expect(s.destroyed).toBe(true);
      });
    } finally {
      server.close();
    }
  });

  it("close is idempotent on an h2 transport that never connected", async () => {
    const transport = await configureNodeConnectTransport({
      baseUrl: "http://127.0.0.1:1",
      profile: "service",
    });
    transport.close();
    expect(() => transport.close()).not.toThrow();
  });

  it("accepts a well-formed policy", async () => {
    await expect(
      configureNodeConnectTransport({
        baseUrl: "https://svc",
        profile: "service",
        policy: { schemaVersion: 1, methods: [method()] },
        tls: outsideMesh,
      }),
    ).resolves.toBeDefined();
  });

  // Services validate the same artifact webapps do, so a drifted policy is
  // caught wherever it is first composed rather than only in a browser.
  it("rejects a policy that fails closed while claiming methods", async () => {
    await expect(
      configureNodeConnectTransport({
        baseUrl: "https://svc",
        profile: "service",
        policy: { schemaVersion: 1, methods: [method(), method()] },
        tls: outsideMesh,
      }),
    ).rejects.toThrow(/malformed or has duplicate RPC entries/);
  });

  // No Workload API is running here, so an https:// peer with no explicit
  // identity must say so rather than connecting anonymously. The SPIFFE client
  // keeps retrying a cold start for minutes by default, so the first-fetch
  // window is shortened through its own override.
  it("fails closed on https when no Workload API answers", async () => {
    vi.stubEnv("BREFWIZ_SVID_INITIAL_FETCH_TIMEOUT_SECS", "1");
    try {
      await expect(
        configureNodeConnectTransport({ baseUrl: "https://svc", profile: "service", pathRule: () => {} }),
      ).rejects.toThrow(/Workload API unavailable/);
    } finally {
      vi.unstubAllEnvs();
    }
  }, 20_000);

  // A cleartext peer is an explicit caller choice, not a downgrade decided
  // here, so it must not require an agent.
  it("needs no Workload API for a cleartext peer", async () => {
    const transport = await configureNodeConnectTransport({
      baseUrl: "http://svc:8080",
      profile: "service",
    });
    expect(transport).toHaveProperty("unary");
  });

  it("reports a retried attempt through the public onRetry option", async () => {
    // A port nothing is listening on: the connection is refused before any
    // byte of the request ships, the same shape the browser adapter's
    // wiring test exercises with a thrown fetch.
    const closedPort = await new Promise<number>((resolve, reject) => {
      const probe = createServer();
      probe.listen(0, "127.0.0.1", () => {
        const address = probe.address();
        probe.close((err) => {
          if (err) reject(err);
          else if (address && typeof address === "object") resolve(address.port);
          else reject(new Error("no ephemeral port"));
        });
      });
      probe.on("error", reject);
    });

    const service = { typeName: "pkg.v1.Svc" };
    const getMethod = {
      kind: "rpc",
      name: "Get",
      localName: "get",
      parent: service,
      methodKind: "unary",
      input: StringValueSchema,
      output: EmptySchema,
      idempotency: 1, // NO_SIDE_EFFECTS
      deprecated: false,
    } as unknown as DescMethodUnary<typeof StringValueSchema, typeof EmptySchema>;

    const events: RetryEvent[] = [];
    const transport = await configureNodeConnectTransport({
      baseUrl: `http://127.0.0.1:${closedPort}`,
      profile: "service",
      policy: { schemaVersion: 1, methods: [method({ rpc: "/pkg.v1.Svc/Get" })] },
      retry: { initialDelayMs: 0, maxDelayMs: 0 },
      onRetry: (event) => events.push(event),
    });

    await expect(
      transport.unary(getMethod, undefined, undefined, undefined, { value: "x" }),
    ).rejects.toThrow();

    expect(events.length).toBeGreaterThan(0);
    for (const event of events) {
      expect(event.method).toBe("/pkg.v1.Svc/Get");
      expect(event.delayMs).toBe(0);
    }
  }, 10000);
});

describe("retry eligibility", () => {
  const unary = (idempotency: GeneratedMethodPolicy["idempotency"]): GeneratedMethodPolicy => ({
    rpc: "/pkg.v1.Svc/Method",
    procedure: "unary",
    idempotency,
    browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
    sensitivity: "UNSPECIFIED",
    maxEncodedUrlBytes: 4096,
  });

  it("retries only methods the proto declares safe", () => {
    expect(isRetryableMethod(unary("NO_SIDE_EFFECTS"))).toBe(true);
    expect(isRetryableMethod(unary("IDEMPOTENT"))).toBe(true);
    // The case that matters: an unannotated method is NOT replayed. Bootstrap
    // token redemption is single-use, and Connect can report Unavailable after
    // the server already accepted the call.
    expect(isRetryableMethod(unary("UNSPECIFIED"))).toBe(false);
  });

  it("fails closed with no policy entry or on streams", () => {
    expect(isRetryableMethod(undefined)).toBe(false);
    expect(isRetryableMethod({ ...unary("NO_SIDE_EFFECTS"), procedure: "streaming" })).toBe(false);
  });

  it("reads Retry-After in both delay-seconds and HTTP-date form", () => {
    const withHeader = (value: string): ConnectError => {
      const err = new ConnectError("throttled", Code.ResourceExhausted);
      err.metadata.set("retry-after", value);
      return err;
    };
    expect(serverPushbackMs(withHeader("2"))).toBe(2000);
    const now = Date.parse("2026-01-01T00:00:00Z");
    expect(serverPushbackMs(withHeader("Thu, 01 Jan 2026 00:00:30 GMT"), now)).toBe(30000);
    expect(serverPushbackMs(withHeader("nonsense"))).toBeNull();
    expect(serverPushbackMs(new ConnectError("x", Code.Unavailable))).toBeNull();
  });

  it("treats a failed connection write as never having reached the server", () => {
    // A pooled keep-alive socket the peer already closed: the write fails
    // before any byte ships, and both adapters report that as Internal.
    expect(isConnectionWriteFailure(new ConnectError("write EPIPE", Code.Internal))).toBe(true);
    expect(isConnectionWriteFailure(new ConnectError("socket hang up", Code.Internal))).toBe(true);
    expect(isConnectionWriteFailure(new ConnectError("read ECONNRESET", Code.Internal))).toBe(true);
  });

  it("does not mistake a server-side Internal for a connection write failure", () => {
    // The server ran the call and failed inside it. Replaying that is exactly
    // the blind retry this module exists to refuse.
    expect(isConnectionWriteFailure(new ConnectError("nil pointer", Code.Internal))).toBe(false);
    // Same words, but the peer answered — the code is what separates them.
    expect(isConnectionWriteFailure(new ConnectError("write EPIPE", Code.Unknown))).toBe(false);
  });

  it("suspends retries once the budget drains", () => {
    const throttle = new RetryThrottle({ maxTokens: 4, tokenRatio: 0.1 });
    expect(throttle.canRetry).toBe(true);
    throttle.recordFailure();
    throttle.recordFailure();
    // 4 -> 2, which is not above half of 4: a sustained outage stops retrying
    // instead of multiplying the load that caused it.
    expect(throttle.canRetry).toBe(false);
    for (let i = 0; i < 20; i++) throttle.recordSuccess();
    expect(throttle.canRetry).toBe(true);
  });
});

describe("retry interceptor observability", () => {
  const policyByRpc = indexGeneratedPolicy({
    schemaVersion: 1,
    methods: [
      {
        rpc: "/pkg.v1.Svc/Method",
        procedure: "unary",
        idempotency: "NO_SIDE_EFFECTS",
        browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
        sensitivity: "UNSPECIFIED",
        maxEncodedUrlBytes: 4096,
      },
    ],
  });

  const req = {
    stream: false,
    header: new Headers(),
    method: { name: "Method", parent: { typeName: "pkg.v1.Svc" } },
  };

  const noSleep = async () => {};

  it("reports each retried attempt, in order, before sleeping", async () => {
    const events: RetryEvent[] = [];
    let calls = 0;
    const next = async () => {
      calls++;
      if (calls <= 2) throw new ConnectError("down", Code.Unavailable);
      return "ok" as never;
    };
    const interceptor = makeRetryInterceptor({
      policyByRpc,
      sleep: noSleep,
      onRetry: (event) => events.push(event),
    });

    await expect(interceptor(next as never)(req as never)).resolves.toBe("ok");

    expect(events).toEqual([
      {
        method: "/pkg.v1.Svc/Method",
        attempt: 1,
        code: Code.Unavailable,
        message: "down",
        delayMs: expect.any(Number),
        error: expect.any(ConnectError),
      },
      {
        method: "/pkg.v1.Svc/Method",
        attempt: 2,
        code: Code.Unavailable,
        message: "down",
        delayMs: expect.any(Number),
        error: expect.any(ConnectError),
      },
    ]);
    for (const event of events) {
      expect(event.delayMs).toBeGreaterThanOrEqual(0);
      expect(event.delayMs).toBeLessThanOrEqual(30000);
    }
  });

  it("does not report on a call that succeeds on its first attempt", async () => {
    const events: RetryEvent[] = [];
    const next = async () => "ok" as never;
    const interceptor = makeRetryInterceptor({ policyByRpc, sleep: noSleep, onRetry: (e) => events.push(e) });

    await interceptor(next as never)(req as never);

    expect(events).toEqual([]);
  });

  it("does not report for a method the policy does not mark retryable", async () => {
    const events: RetryEvent[] = [];
    const next = async () => {
      throw new ConnectError("down", Code.Unavailable);
    };
    const interceptor = makeRetryInterceptor({
      policyByRpc: new Map(),
      sleep: noSleep,
      onRetry: (e) => events.push(e),
    });

    await expect(interceptor(next as never)(req as never)).rejects.toThrow("down");
    expect(events).toEqual([]);
  });

  it("does not report a failure code that is not eligible for retry", async () => {
    const events: RetryEvent[] = [];
    const next = async () => {
      throw new ConnectError("nope", Code.InvalidArgument);
    };
    const interceptor = makeRetryInterceptor({
      policyByRpc,
      sleep: noSleep,
      onRetry: (e) => events.push(e),
    });

    await expect(interceptor(next as never)(req as never)).rejects.toThrow("nope");
    expect(events).toEqual([]);
  });

  it("never lets a throwing observer break the retried call", async () => {
    let calls = 0;
    const next = async () => {
      calls++;
      if (calls === 1) throw new ConnectError("down", Code.Unavailable);
      return "ok" as never;
    };
    const interceptor = makeRetryInterceptor({
      policyByRpc,
      sleep: noSleep,
      onRetry: () => {
        throw new Error("observer boom");
      },
    });

    await expect(interceptor(next as never)(req as never)).resolves.toBe("ok");
  });
});

describe("throttle-aware retry", () => {
  const policyFor = (idempotency: string) =>
    indexGeneratedPolicy({
      schemaVersion: 1,
      methods: [
        {
          rpc: "/pkg.v1.Svc/Method",
          procedure: "unary",
          idempotency,
          browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
          sensitivity: "UNSPECIFIED",
          maxEncodedUrlBytes: 4096,
        },
      ],
    });
  const request = (signal?: AbortSignal) =>
    ({
      stream: false,
      url: "https://svc.internal/pkg.v1.Svc/Method",
      signal,
      header: new Headers(),
      method: { name: "Method", parent: { typeName: "pkg.v1.Svc" } },
    }) as never;
  const refusal = (retryAfter: string): ConnectError => {
    const err = new ConnectError("slow down", Code.ResourceExhausted);
    err.metadata.set("retry-after", retryAfter);
    return err;
  };

  it("serves an idempotent read after waiting out the server's pushback plus jitter", async () => {
    vi.useFakeTimers();
    try {
      let calls = 0;
      const next = async () => {
        if (calls++ === 0) throw refusal("2");
        return "ok" as never;
      };
      const events: RetryEvent[] = [];
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0.5,
        onRetry: (e) => events.push(e),
      });

      const served = interceptor(next as never)(request());
      await vi.advanceTimersByTimeAsync(1999);
      expect(calls).toBe(1);
      await vi.advanceTimersByTimeAsync(250);
      expect(calls).toBe(1);
      await vi.advanceTimersByTimeAsync(1);
      await expect(served).resolves.toBe("ok");
      expect(calls).toBe(2);
      expect(events.map((e) => e.delayMs)).toEqual([2250]);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not sleep a wait that would reach the gRPC-Web grpc-timeout deadline", async () => {
    let calls = 0;
    const next = async () => {
      calls++;
      throw refusal("2");
    };
    const sleep = vi.fn(async () => {});
    const interceptor = makeRetryInterceptor({
      policyByRpc: policyFor("NO_SIDE_EFFECTS"),
      random: () => 0,
      sleep,
    });
    const timed = { ...(request() as object), header: new Headers({ "grpc-timeout": "1000m" }) };

    const err = await interceptor(next as never)(timed as never).catch((e: unknown) => e);

    expect(err).toBeInstanceOf(RateLimitedError);
    expect((err as RateLimitedError).retryAfterMs).toBe(2000);
    expect(calls).toBe(1);
    expect(sleep).not.toHaveBeenCalled();
  });

  it("tells a RateLimitedError apart from a plain ConnectError", () => {
    expect(new ConnectError("quota", Code.ResourceExhausted)).not.toBeInstanceOf(RateLimitedError);
    const limited = new RateLimitedError(1000, refusal("1"));
    expect(limited).toBeInstanceOf(RateLimitedError);
    expect(limited).toBeInstanceOf(ConnectError);
    expect(ConnectError.from(limited)).toBe(limited);
  });

  it("keeps the refusal's details on the observed attempt and the final rejection", async () => {
    const refused = refusal("0");
    refused.details.push({ type: StringValueSchema.typeName, value: new Uint8Array([10, 1, 120]) });
    const events: RetryEvent[] = [];
    const interceptor = makeRetryInterceptor({
      policyByRpc: new Map(),
      sleep: () => Promise.resolve(),
      onRetry: (event) => events.push(event),
    });
    const send = interceptor(() => Promise.reject(refused));

    const err = ConnectError.from(await send(requestAt("https://svc")).catch((e: unknown) => e));

    expect(err).toBeInstanceOf(RateLimitedError);
    expect(err.findDetails(StringValueSchema).map((detail) => detail.value)).toEqual(["x"]);
    expect(events.length).toBeGreaterThan(0);
    expect(events[0].error).toBe(refused);
  });

  const requestAt = (url: string | undefined) =>
    ({
      stream: false,
      ...(url === undefined ? {} : { url }),
      header: new Headers(),
      method: { name: "Method", parent: { typeName: "pkg.v1.Svc" } },
    }) as never;

  for (const [label, url] of [
    ["no url", undefined],
    ["a relative url", "/pkg.v1.Svc/Method"],
  ] as const) {
    it(`waits out a refusal and serves a read sent with ${label}`, async () => {
      vi.useFakeTimers();
      try {
        let calls = 0;
        const next = async () => {
          if (calls++ === 0) throw refusal("2");
          return "ok" as never;
        };
        const interceptor = makeRetryInterceptor({
          policyByRpc: policyFor("NO_SIDE_EFFECTS"),
          random: () => 0,
        });
        const served = interceptor(next as never)(requestAt(url));
        await vi.advanceTimersByTimeAsync(1999);
        expect(calls).toBe(1);
        await vi.advanceTimersByTimeAsync(1);
        await expect(served).resolves.toBe("ok");
        expect(calls).toBe(2);
      } finally {
        vi.useRealTimers();
      }
    });
  }

  it("shares one gate across relative and absent urls but not with an absolute origin", async () => {
    vi.useFakeTimers();
    try {
      const servedAt = new Map<string, number>();
      let refused = false;
      const next = async (r: { url?: string }) => {
        const key = r.url ?? "none";
        if (key === "/pkg.v1.Svc/Method" && !refused) {
          refused = true;
          throw refusal("3");
        }
        servedAt.set(key, Date.now());
        return "ok" as never;
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0,
      });
      const start = Date.now();
      const first = interceptor(next as never)(requestAt("/pkg.v1.Svc/Method"));
      await vi.advanceTimersByTimeAsync(0);
      const queued = interceptor(next as never)(requestAt(undefined));
      const absolute = interceptor(next as never)(requestAt("https://other.internal/pkg.v1.Svc/Method"));
      await vi.runAllTimersAsync();
      await Promise.all([first, queued, absolute]);
      expect(servedAt.get("https://other.internal/pkg.v1.Svc/Method")).toBe(start);
      expect(servedAt.get("none")).toBe(start + 3000);
      expect(servedAt.get("/pkg.v1.Svc/Method")).toBe(start + 3000);
    } finally {
      vi.useRealTimers();
    }
  });

  // Runs a call to completion on the fake clock and returns what it settled on.
  const settle = async (call: Promise<unknown>): Promise<unknown> => {
    const settled = call.catch((e: unknown) => e);
    await vi.runAllTimersAsync();
    return settled;
  };

  it("keeps the jitter between none and a quarter of the pushback", async () => {
    vi.useFakeTimers();
    try {
      const delays: number[] = [];
      for (const random of [0, 0.999999]) {
        let calls = 0;
        const next = async () => {
          if (calls++ === 0) throw refusal("4");
          return "ok" as never;
        };
        const interceptor = makeRetryInterceptor({
          policyByRpc: policyFor("IDEMPOTENT"),
          random: () => random,
          onRetry: (e) => delays.push(e.delayMs),
        });
        await settle(interceptor(next as never)(request()));
      }
      expect(delays).toEqual([4000, 4999]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("reads an HTTP-date Retry-After relative to the clock", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(Date.parse("2026-01-01T00:00:00Z"));
      let calls = 0;
      const next = async () => {
        if (calls++ === 0) throw refusal("Thu, 01 Jan 2026 00:00:03 GMT");
        return "ok" as never;
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0,
      });
      const served = interceptor(next as never)(request());
      await vi.advanceTimersByTimeAsync(3000);
      await expect(served).resolves.toBe("ok");
    } finally {
      vi.useRealTimers();
    }
  });

  it("replays a refused write once the wait is over and applies it once", async () => {
    vi.useFakeTimers();
    try {
      let applied = 0;
      let calls = 0;
      const next = async () => {
        if (calls++ === 0) throw refusal("1");
        applied++;
        return "ok" as never;
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("UNSPECIFIED"),
        random: () => 0,
      });

      const served = interceptor(next as never)(request());
      await vi.advanceTimersByTimeAsync(999);
      expect(calls).toBe(1);
      await vi.advanceTimersByTimeAsync(1);
      await expect(served).resolves.toBe("ok");
      expect(applied).toBe(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not replay a write refused without Retry-After", async () => {
    let calls = 0;
    const next = async () => {
      calls++;
      throw new ConnectError("quota", Code.ResourceExhausted);
    };
    const interceptor = makeRetryInterceptor({
      policyByRpc: policyFor("UNSPECIFIED"),
      sleep: async () => {},
    });

    const err = await interceptor(next as never)(request()).catch((e: unknown) => e);

    expect(calls).toBe(1);
    expect(err).not.toBeInstanceOf(RateLimitedError);
    expect(ConnectError.from(err).code).toBe(Code.ResourceExhausted);
  });

  it("throws RateLimitedError with the last pushback once the attempts are spent", async () => {
    vi.useFakeTimers();
    try {
      let calls = 0;
      const next = async () => {
        calls++;
        throw refusal("1");
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0,
      });

      const err = await settle(interceptor(next as never)(request()));

      expect(calls).toBe(1 + MAX_RETRY_ATTEMPTS);
      expect(err).toBeInstanceOf(RateLimitedError);
      expect((err as RateLimitedError).retryAfterMs).toBe(1000);
    } finally {
      vi.useRealTimers();
    }
  });

  it("fails fast instead of holding a call past the longest wait", async () => {
    let calls = 0;
    const next = async () => {
      calls++;
      throw refusal(String(MAX_THROTTLE_WAIT_MS / 1000 + 1));
    };
    const sleep = vi.fn(async () => {});
    const interceptor = makeRetryInterceptor({ policyByRpc: policyFor("NO_SIDE_EFFECTS"), sleep });

    const err = await interceptor(next as never)(request()).catch((e: unknown) => e);

    expect(calls).toBe(1);
    expect(sleep).not.toHaveBeenCalled();
    expect((err as RateLimitedError).retryAfterMs).toBe(MAX_THROTTLE_WAIT_MS + 1000);
  });

  it("fails only the refused call when the pushback is over the longest wait", async () => {
    const overCap = String(MAX_THROTTLE_WAIT_MS / 1000 + 1);
    let calls = 0;
    const next = async () => {
      if (calls++ === 0) throw refusal(overCap);
      return "ok" as never;
    };
    const sleep = vi.fn(async () => {});
    const interceptor = makeRetryInterceptor({ policyByRpc: policyFor("NO_SIDE_EFFECTS"), sleep });
    const send = interceptor(next as never);

    await expect(send(request())).rejects.toBeInstanceOf(RateLimitedError);
    await expect(send(request())).resolves.toBe("ok");

    expect(calls).toBe(2);
    expect(sleep).not.toHaveBeenCalled();
  });

  it("replays a throttled call even when the retry budget is drained", async () => {
    vi.useFakeTimers();
    try {
      let calls = 0;
      const next = async () => {
        if (calls++ === 0) throw refusal("1");
        return "ok" as never;
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        throttle: { maxTokens: 2, tokenRatio: 0 },
        random: () => 0,
      });
      const drain = interceptor((async () => {
        throw new ConnectError("down", Code.Unavailable);
      }) as never);
      await settle(drain(request()));

      await expect(settle(interceptor(next as never)(request()))).resolves.toBe("ok");
      expect(calls).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not delay a call to another origin while one origin is paused", async () => {
    vi.useFakeTimers();
    try {
      const seen: string[] = [];
      const next = async (req: { url: string }) => {
        seen.push(req.url);
        if (req.url.startsWith("https://a.internal") && seen.length === 1) throw refusal("3");
        return "ok" as never;
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0,
      });
      const send = interceptor(next as never);
      const other = { ...(request() as object), url: "https://b.internal/pkg.v1.Svc/Method" } as never;

      const paused = send({ ...(request() as object), url: "https://a.internal/pkg.v1.Svc/Method" } as never);
      await vi.advanceTimersByTimeAsync(0);
      const timersWhilePaused = vi.getTimerCount();
      await expect(send(other)).resolves.toBe("ok");

      expect(seen).toEqual([
        "https://a.internal/pkg.v1.Svc/Method",
        "https://b.internal/pkg.v1.Svc/Method",
      ]);
      expect(vi.getTimerCount()).toBe(timersWhilePaused);
      await settle(paused);
    } finally {
      vi.useRealTimers();
    }
  });

  it("passes a RateLimitedError from further down through unchanged and unreplayed", async () => {
    let calls = 0;
    const lower = new RateLimitedError(1000, refusal("1"));
    const next = async () => {
      calls++;
      throw lower;
    };
    const interceptor = makeRetryInterceptor({
      policyByRpc: policyFor("NO_SIDE_EFFECTS"),
      sleep: async () => {},
    });

    await expect(interceptor(next as never)(request())).rejects.toBe(lower);
    expect(calls).toBe(1);
  });

  it("makes calls queued behind one refusal wait for its deadline instead of being refused", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(0);
      let refusals = 0;
      let servedCalls = 0;
      const next = async () => {
        if (Date.now() < 2000) {
          refusals++;
          throw refusal("2");
        }
        servedCalls++;
        return "ok" as never;
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0,
      });
      const send = interceptor(next as never);

      const first = send(request());
      await vi.advanceTimersByTimeAsync(0);
      const second = send(request());
      const third = send(request());
      await vi.advanceTimersByTimeAsync(2000);

      await expect(Promise.all([first, second, third])).resolves.toEqual(["ok", "ok", "ok"]);
      expect(refusals).toBe(1);
      expect(servedCalls).toBe(3);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("hands a queued call past its deadline nothing of the refusal another credential got", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(0);
      const sent: (string | null)[] = [];
      const next = async (req: { header: Headers }) => {
        sent.push(req.header.get("authorization"));
        const err = new ConnectError("tenant-a quota spent", Code.ResourceExhausted, {
          "retry-after": "3",
          "x-tenant": "tenant-a",
        });
        err.details.push({ type: StringValueSchema.typeName, value: new Uint8Array([10, 1, 97]) });
        throw err;
      };
      const send = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0,
      })(next as never);
      const withCredential = (credential: string, extra: Record<string, string> = {}, signal?: AbortSignal) => {
        const header = new Headers(scopedCallOptions(credential, { headers: extra }).headers);
        return { ...(request(signal) as object), header } as never;
      };

      const controller = new AbortController();
      const first = send(withCredential("a", {}, controller.signal)).catch((e: unknown) => e);
      await vi.advanceTimersByTimeAsync(500);
      const err = (await send(withCredential("b", { "connect-timeout-ms": "500" })).catch(
        (e: unknown) => e,
      )) as RateLimitedError;
      controller.abort();
      await first;

      expect(sent).toEqual(["Bearer a"]);
      expect(err).toBeInstanceOf(RateLimitedError);
      expect(err.retryAfterMs).toBe(2500);
      expect(err.rawMessage).toBe("rate limited");
      expect([...err.metadata]).toEqual([["retry-after", "3"]]);
      expect(err.details).toEqual([]);
      expect((err.cause as ConnectError).rawMessage).toBe("rate limited");
    } finally {
      vi.useRealTimers();
    }
  });

  it("rejects promptly when the caller aborts during the wait and leaves no timer behind", async () => {
    vi.useFakeTimers();
    try {
      const next = async () => {
        throw refusal("3");
      };
      const interceptor = makeRetryInterceptor({
        policyByRpc: policyFor("NO_SIDE_EFFECTS"),
        random: () => 0,
      });
      const controller = new AbortController();
      const settled = interceptor(next as never)(request(controller.signal)).catch((e: unknown) => e);

      await vi.advanceTimersByTimeAsync(500);
      controller.abort();

      const err = await settled;
      expect(ConnectError.from(err).code).toBe(Code.Canceled);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("scoped", () => {
  it("presents the given credential as a bearer token", () => {
    const options = scopedCallOptions("this-call-only");
    expect(new Headers(options.headers).get("Authorization")).toBe("Bearer this-call-only");
  });

  it("preserves other options and headers already being built for the call", () => {
    const options = scopedCallOptions("claim", {
      timeoutMs: 5_000,
      headers: { "x-request-id": "abc" },
    });
    expect(options.timeoutMs).toBe(5_000);
    const headers = new Headers(options.headers);
    expect(headers.get("x-request-id")).toBe("abc");
    expect(headers.get("Authorization")).toBe("Bearer claim");
  });

  it("overwrites rather than duplicates an existing Authorization header", () => {
    const options = scopedCallOptions("this-call-only", {
      headers: { Authorization: "Bearer process-identity" },
    });
    expect(new Headers(options.headers).get("Authorization")).toBe("Bearer this-call-only");
  });

  it("two calls scoped from the same base options never observe each other's credential", () => {
    const base = { timeoutMs: 1_000 };
    const first = scopedCallOptions("credential-one", base);
    const second = scopedCallOptions("credential-two", base);

    expect(new Headers(first.headers).get("Authorization")).toBe("Bearer credential-one");
    expect(new Headers(second.headers).get("Authorization")).toBe("Bearer credential-two");
  });
});

describe("package resolution", () => {
  // The published 0.2.0 emitted ESM with extensionless relative imports while
  // declaring no module type, so Node refused to resolve `./policy` from
  // `dist/web.js`. Every test here imports from `src`, which a bundler-style
  // resolver handles, so the suite stayed green while the artifact consumers
  // actually install was unusable. Assert the shape the emit depends on.
  it("declares the module type its emit requires", async () => {
    const pkg = await import("../package.json", { with: { type: "json" } });
    expect(pkg.default.type).toBe("module");
  });

  it("gives every relative specifier an explicit extension", async () => {
    const { readdirSync, readFileSync } = await import("node:fs");
    const { join } = await import("node:path");
    const dir = new URL("../src", import.meta.url).pathname;
    // Only emitted sources count: tests are excluded from the build and may
    // import TypeScript fixtures by their `.ts` path.
    const offenders: string[] = [];
    for (const name of readdirSync(dir).filter((f) => f.endsWith(".ts") && !f.endsWith(".test.ts"))) {
      const text = readFileSync(join(dir, name), "utf8");
      for (const line of text.split("\n")) {
        const trimmed = line.trimStart();
        if (!/^(import|export|\} from)\b/.test(trimmed)) continue;
        const m = /from\s+"(\.\.?\/[^"]+)"/.exec(trimmed);
        if (m && !/\.(js|json)$/.test(m[1])) offenders.push(`${name}: ${m[1]}`);
      }
    }
    expect(offenders).toEqual([]);
  });
});

describe("connection-failure normalisation", () => {
  const call = async (thrown: unknown): Promise<ConnectError | null> => {
    const interceptor = makeConnectionFailureNormalizer();
    const next = async () => {
      throw thrown;
    };
    try {
      await interceptor(next as never)({ header: new Headers() } as never);
      return null;
    } catch (err) {
      return ConnectError.from(err);
    }
  };

  it("re-codes a request that never reached the server as unavailable", async () => {
    // The distinction a caller acts on: Internal says the server has a bug,
    // Unavailable says the hop failed. A reset socket is the second.
    const err = await call(new ConnectError("write EPIPE (socket=16)", Code.Internal));
    expect(err?.code).toBe(Code.Unavailable);
    expect(err?.rawMessage).toContain("write EPIPE");
  });

  it("leaves a genuine server-side Internal alone", async () => {
    const err = await call(new ConnectError("nil pointer dereference", Code.Internal));
    expect(err?.code).toBe(Code.Internal);
  });

  it("leaves a refusal the server actually sent alone", async () => {
    // The bug this guards: a transport failure arriving as Internal was
    // indistinguishable from a refusal, so a caller expecting Unauthenticated
    // saw 13 and could not tell which had happened.
    const err = await call(new ConnectError("no verified peer", Code.Unauthenticated));
    expect(err?.code).toBe(Code.Unauthenticated);
  });

  it("passes a successful call through untouched", async () => {
    const interceptor = makeConnectionFailureNormalizer();
    const next = async () => "ok" as never;
    await expect(interceptor(next as never)({ header: new Headers() } as never)).resolves.toBe("ok");
  });
});

describe("precondition interceptor", () => {
  const unaryPolicy = (idempotency: GeneratedMethodPolicy["idempotency"]): GeneratedMethodPolicy => ({
    rpc: "/pkg.v1.Svc/Method",
    procedure: "unary",
    idempotency,
    browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
    sensitivity: "UNSPECIFIED",
    maxEncodedUrlBytes: 4096,
  });

  const fakeReq = (rpc: string) => ({
    stream: false as const,
    header: new Headers(),
    method: {
      name: rpc.split("/").pop(),
      parent: { typeName: rpc.slice(1, rpc.lastIndexOf("/")) },
    },
  });

  it("declares any non-read method preconditioned, fails closed on the rest", () => {
    expect(isPreconditionedMethod(unaryPolicy("IDEMPOTENT"))).toBe(true);
    expect(isPreconditionedMethod(unaryPolicy("UNSPECIFIED"))).toBe(true);
    expect(isPreconditionedMethod(unaryPolicy("NO_SIDE_EFFECTS"))).toBe(false);
    expect(isPreconditionedMethod(undefined)).toBe(false);
    expect(isPreconditionedMethod({ ...unaryPolicy("IDEMPOTENT"), procedure: "streaming" }))
      .toBe(false);
  });

  // The regression this exists to close: the UI called a guarded RPC with no
  // If-Match, because nothing attached one by default. A client built with no
  // options at all must now do it for every mutating call, unprompted.
  it("attaches if-match: * to a mutating call by default", async () => {
    const policyByRpc = new Map([["/pkg.v1.Svc/Update", unaryPolicy("IDEMPOTENT")]]);
    const interceptor = makePreconditionInterceptor({ policyByRpc });
    const req = fakeReq("/pkg.v1.Svc/Update");
    const next = async (r: typeof req) => {
      expect(r.header.get("if-match")).toBe(IF_MATCH_ANY);
      return "ok" as never;
    };
    await interceptor(next as never)(req as never);
  });

  it("sends no if-match on a NO_SIDE_EFFECTS read", async () => {
    const policyByRpc = new Map([["/pkg.v1.Svc/Get", unaryPolicy("NO_SIDE_EFFECTS")]]);
    const interceptor = makePreconditionInterceptor({ policyByRpc });
    const req = fakeReq("/pkg.v1.Svc/Get");
    const next = async (r: typeof req) => {
      expect(r.header.has("if-match")).toBe(false);
      return "ok" as never;
    };
    await interceptor(next as never)(req as never);
  });

  it("never overrides a caller-supplied precondition", async () => {
    const policyByRpc = new Map([["/pkg.v1.Svc/Update", unaryPolicy("IDEMPOTENT")]]);
    const interceptor = makePreconditionInterceptor({ policyByRpc });
    const req = fakeReq("/pkg.v1.Svc/Update");
    req.header.set("if-match", "\"real-etag\"");
    const next = async (r: typeof req) => {
      expect(r.header.get("if-match")).toBe("\"real-etag\"");
      return "ok" as never;
    };
    await interceptor(next as never)(req as never);
  });

  it("leaves an unannotated method untouched", async () => {
    const interceptor = makePreconditionInterceptor({ policyByRpc: new Map() });
    const req = fakeReq("/pkg.v1.Svc/Unknown");
    const next = async (r: typeof req) => {
      expect(r.header.has("if-match")).toBe(false);
      return "ok" as never;
    };
    await interceptor(next as never)(req as never);
  });
});

describe("replay of requests that never left the client", () => {
  const rpc = "/pkg.v1.Svc/Method";
  const req = {
    stream: false,
    header: new Headers(),
    method: { name: "Method", parent: { typeName: "pkg.v1.Svc" } },
  };
  const policyFor = (idempotency: string) =>
    indexGeneratedPolicy({
      schemaVersion: 1,
      methods: [
        {
          rpc,
          procedure: "unary",
          idempotency,
          browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
          sensitivity: "UNSPECIFIED",
          maxEncodedUrlBytes: 4096,
        },
      ],
    });

  const connection = (over: Partial<ConnectionFacts>): ConnectionFacts => ({
    socketId: 1,
    authority: "peer:443",
    reused: false,
    priorRequests: 0,
    ageAtAssignMs: 0,
    ageAtFailureMs: 3,
    idleBeforeAssignMs: null,
    finBeforeFailureMs: null,
    serverConnectionHeader: null,
    serverKeepAliveHeader: null,
    bytesWritten: 411,
    connected: true,
    bytesRead: 0,
    responseStarted: false,
    tlsEstablished: false,
    alpnProtocol: null,
    tlsAuthorized: null,
    tlsAuthorizationError: null,
    ...over,
  });

  /** The retry interceptor over the diagnostics one, the order the transport installs them. */
  const run = async (
    idempotency: string,
    failures: { message: string; facts: Partial<ConnectionFacts>; code?: Code }[],
  ) => {
    const recorder = new ConnectionFactsRecorder();
    let calls = 0;
    const base = async () => {
      const failure = failures[calls++];
      if (failure === undefined) return "ok" as never;
      recorder.record(connection(failure.facts));
      throw new ConnectError(failure.message, failure.code ?? Code.Internal);
    };
    const retry = makeRetryInterceptor({
      policyByRpc: policyFor(idempotency),
      sleep: async () => {},
    });
    const chain = retry(makeConnectionDiagnosticsInterceptor(recorder)(base as never));
    const outcome = await chain(req as never).then(
      () => "ok",
      (err: unknown) => ConnectError.from(err).rawMessage,
    );
    return { outcome, calls };
  };

  const preHandshake = {
    message: "write EPIPE",
    facts: { tlsEstablished: false, bytesWritten: 411 },
  };
  const afterBody = {
    message: "read ECONNRESET",
    facts: { tlsEstablished: true, bytesWritten: 900 },
  };

  it("retries a pre-handshake EPIPE on an UNSPECIFIED method until it succeeds", async () => {
    const { outcome, calls } = await run("UNSPECIFIED", [preHandshake, preHandshake]);
    expect(outcome).toBe("ok");
    expect(calls).toBe(3);
  });

  describe("a stale pooled connection reset before any response byte", () => {
    const staleReset = {
      message: "read ECONNRESET",
      code: Code.Aborted,
      facts: { tlsEstablished: true, bytesWritten: 900, responseStarted: false },
    };

    it("replays a NO_SIDE_EFFECTS read once and logs the cause", async () => {
      const debug = vi.spyOn(console, "debug").mockImplementation(() => {});
      try {
        const { outcome, calls } = await run("NO_SIDE_EFFECTS", [staleReset]);
        expect(outcome).toBe("ok");
        expect(calls).toBe(2);
        expect(JSON.parse(String(debug.mock.calls[0]?.[0]))).toEqual({
          event: "connect.stale_connection_replay",
          method: "Method",
          procedure: rpc,
          cause: "read ECONNRESET",
        });
      } finally {
        debug.mockRestore();
      }
    });

    it("does not replay a second reset", async () => {
      const { outcome, calls } = await run("NO_SIDE_EFFECTS", [staleReset, staleReset]);
      expect(outcome).toContain("read ECONNRESET");
      expect(calls).toBe(2);
    });

    it.each(["IDEMPOTENT", "UNSPECIFIED"])("never replays a %s method", async (idempotency) => {
      const { outcome, calls } = await run(idempotency, [staleReset]);
      expect(outcome).toContain("read ECONNRESET");
      expect(calls).toBe(1);
    });

    it("does not replay once the response had begun", async () => {
      const { calls } = await run("NO_SIDE_EFFECTS", [
        { ...staleReset, facts: { ...staleReset.facts, responseStarted: true } },
      ]);
      expect(calls).toBe(1);
    });

    it("does not widen to an Aborted without a reset cause", async () => {
      const { calls } = await run("NO_SIDE_EFFECTS", [
        { ...staleReset, message: "transaction conflict" },
      ]);
      expect(calls).toBe(1);
    });

    it("does not widen to DeadlineExceeded", async () => {
      const { calls } = await run("NO_SIDE_EFFECTS", [
        { ...staleReset, code: Code.DeadlineExceeded },
      ]);
      expect(calls).toBe(1);
    });
  });

  it("does not retry a reset that came after the request was sent", async () => {
    const { outcome, calls } = await run("UNSPECIFIED", [afterBody]);
    expect(outcome).toContain("read ECONNRESET");
    expect(calls).toBe(1);
  });

  it("does not retry a write failure the connection cannot prove undelivered", async () => {
    const { calls } = await run("UNSPECIFIED", [
      { message: "write EPIPE", facts: { tlsEstablished: null, bytesWritten: 148 } },
    ]);
    expect(calls).toBe(1);
  });

  describe("a connection that never opened", () => {
    // Each surfaces as the code connect-node gives it; the mark comes from the
    // socket's own facts (it never connected), not from the message.
    const neverOpened: [string, Code, string][] = [
      ["connection refused", Code.Unavailable, "connect ECONNREFUSED 10.0.0.1:443"],
      ["DNS name not found", Code.Unavailable, "getaddrinfo ENOTFOUND svc.internal"],
      ["DNS temporary failure", Code.Unavailable, "getaddrinfo EAI_AGAIN svc.internal"],
      ["connect timeout", Code.Unavailable, "connect ETIMEDOUT 10.0.0.1:443"],
      ["host unreachable", Code.Internal, "connect EHOSTUNREACH 10.0.0.1:443"],
      ["network unreachable", Code.Internal, "connect ENETUNREACH 10.0.0.1:443"],
    ];

    const attempt = async (
      code: Code,
      message: string,
      facts: Partial<ConnectionFacts>,
      failures = 1,
    ) => {
      const recorder = new ConnectionFactsRecorder();
      let calls = 0;
      const base = async () => {
        if (calls++ >= failures) return "ok" as never;
        recorder.record(connection({ authority: "svc.internal", ...facts }));
        throw new ConnectError(message, code);
      };
      const retry = makeRetryInterceptor({
        policyByRpc: policyFor("UNSPECIFIED"),
        sleep: async () => {},
      });
      const chain = retry(makeConnectionDiagnosticsInterceptor(recorder)(base as never));
      const outcome = await chain({ ...req, url: "https://svc.internal/pkg.v1.Svc/Method" } as never)
        .then(
          () => "ok",
          (err: unknown) => ConnectError.from(err).rawMessage,
        );
      return { outcome, calls };
    };

    it.each(neverOpened)("replays %s on an UNSPECIFIED method", async (_name, code, message) => {
      const { outcome, calls } = await attempt(code, message, { connected: false });
      expect(outcome).toBe("ok");
      expect(calls).toBe(2);
    });

    it.each(neverOpened)("keeps the code and message of %s", async (_name, code, message) => {
      const { outcome } = await attempt(code, message, { connected: false }, 10);
      expect(outcome).toBe(message);
    });

    it("respects the retry budget when the connection never opens", async () => {
      const { calls } = await attempt(Code.Unavailable, "connect ECONNREFUSED", { connected: false }, 10);
      expect(calls).toBe(MAX_RETRY_ATTEMPTS + 1);
    });

    it("does not replay an Unavailable on a connection that had opened", async () => {
      const { calls } = await attempt(Code.Unavailable, "connect ECONNREFUSED", { connected: true });
      expect(calls).toBe(1);
    });

    it("does not treat another host's facts as evidence", async () => {
      const { calls } = await attempt(
        Code.Unavailable,
        "unavailable",
        { connected: false, authority: "other.internal" },
      );
      expect(calls).toBe(1);
    });

    it("does not replay an Unavailable that left no connection facts", async () => {
      const recorder = new ConnectionFactsRecorder();
      let calls = 0;
      const base = async () => {
        calls++;
        throw new ConnectError("server said unavailable", Code.Unavailable);
      };
      const retry = makeRetryInterceptor({
        policyByRpc: policyFor("UNSPECIFIED"),
        sleep: async () => {},
      });
      const chain = retry(makeConnectionDiagnosticsInterceptor(recorder)(base as never));
      await expect(chain(req as never)).rejects.toThrow("server said unavailable");
      expect(calls).toBe(1);
    });
  });

  it("replays a real refused connection on an UNSPECIFIED method", async () => {
    const closedPort = await new Promise<number>((resolve, reject) => {
      const probe = createServer();
      probe.listen(0, "127.0.0.1", () => {
        const address = probe.address();
        probe.close(() => {
          if (address && typeof address === "object") resolve(address.port);
          else reject(new Error("no ephemeral port"));
        });
      });
      probe.on("error", reject);
    });
    const events: RetryEvent[] = [];
    const transport = await configureNodeConnectTransport({
      baseUrl: `http://127.0.0.1:${closedPort}`,
      profile: "service",
      httpVersion: "1.1",
      policy: { schemaVersion: 1, methods: [method({ rpc: "/pkg.v1.Svc/Get", idempotency: "UNSPECIFIED" })] },
      retry: { initialDelayMs: 0, maxDelayMs: 0 },
      onRetry: (event) => events.push(event),
    });
    const getMethod = {
      kind: "rpc",
      name: "Get",
      localName: "get",
      parent: { typeName: "pkg.v1.Svc" },
      methodKind: "unary",
      input: StringValueSchema,
      output: EmptySchema,
      idempotency: 0,
      deprecated: false,
    } as unknown as DescMethodUnary<typeof StringValueSchema, typeof EmptySchema>;

    await expect(
      transport.unary(getMethod, undefined, undefined, undefined, { value: "x" }),
    ).rejects.toThrow();
    expect(events).toHaveLength(MAX_RETRY_ATTEMPTS);
  }, 10000);

  it("keeps today's behaviour for an IDEMPOTENT method", async () => {
    const replayed = await run("IDEMPOTENT", [afterBody]);
    expect(replayed.outcome).toBe("ok");
    expect(replayed.calls).toBe(2);
  });

  it("stops at the attempt budget even when every failure is undelivered", async () => {
    const { outcome, calls } = await run(
      "UNSPECIFIED",
      Array.from({ length: MAX_RETRY_ATTEMPTS + 5 }, () => preHandshake),
    );
    expect(outcome).toContain("write EPIPE");
    expect(calls).toBe(MAX_RETRY_ATTEMPTS + 1);
  });

  it("still leaves streaming calls alone", async () => {
    const recorder = new ConnectionFactsRecorder();
    let calls = 0;
    const base = async () => {
      calls++;
      recorder.record(connection({}));
      throw new ConnectError("write EPIPE", Code.Internal);
    };
    const retry = makeRetryInterceptor({ policyByRpc: policyFor("UNSPECIFIED"), sleep: async () => {} });
    const chain = retry(makeConnectionDiagnosticsInterceptor(recorder)(base as never));
    await expect(chain({ ...req, stream: true } as never)).rejects.toThrow("write EPIPE");
    expect(calls).toBe(1);
  });
});

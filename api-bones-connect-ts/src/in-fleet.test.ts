// SPDX-License-Identifier: MIT
//
// A call to an in-fleet host that no client certificate goes with is refused
// before anything is dialed; a public host and a pinned peer are not.
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { startWatcherSafe } from "@brefwiz/spiffe-client";
import { Code, ConnectError } from "@connectrpc/connect";
import { afterAll, describe, expect, it, vi } from "vitest";

import { authority, leaf, listen, resolveToLoopback, watcherFor } from "../../tests/typescript/steps/pinned_peer_fixtures.ts";
import { unaryMethodFixture, unaryPolicyDoc } from "../../tests/typescript/steps/support.ts";

import { errorInfoOf } from "./error-info.js";
import { inFleetLabel } from "./in-fleet.js";
import { configureNodeConnectTransport, type NodeConnectTransportOptions } from "./node.js";

// Only the Workload API socket is substituted: its path is fixed.
vi.mock("@brefwiz/spiffe-client", async () => (await import("./workload-api.fixtures.js")).spiffeClientWithoutSocket());

const dir = mkdtempSync(join(tmpdir(), "in-fleet-"));
afterAll(() => rmSync(dir, { recursive: true, force: true }));
const ca = authority(dir);
const bundle = readFileSync(ca.cert, "utf8");

const method = unaryMethodFixture("pkg.v1.Svc", "Get");
const policy = unaryPolicyDoc("/pkg.v1.Svc/Get", "UNSPECIFIED");

async function failureOf(opts: Omit<NodeConnectTransportOptions, "profile">): Promise<ConnectError | undefined> {
  const transport = await configureNodeConnectTransport({
    profile: "service",
    policy,
    retry: { initialDelayMs: 0, maxDelayMs: 0 },
    defaultTimeoutMs: 8000,
    ...opts,
  });
  try {
    await transport.unary(method, undefined, undefined, undefined, { value: "x" });
    return undefined;
  } catch (error) {
    return ConnectError.from(error);
  } finally {
    transport.close();
  }
}

describe("the in-fleet host rule", () => {
  it.each(["billing", "billing.", "billing.prod.svc", "billing.prod.svc.cluster.local", "a".repeat(63)])(
    "names a workload for %s",
    (host) => {
      expect(inFleetLabel(host)).toBe(host.split(".")[0]);
    },
  );

  it.each([
    "localhost",
    "localhost.",
    "api.example.com",
    "billing.prod.svc.evil.com",
    "127.0.0.1",
    "[::1]",
    "Billing",
    "",
    "a".repeat(64),
    "-billing",
    "billing-",
    "billing.-ns.svc",
    "bill_ing",
  ])("reads %s as public", (host) => {
    expect(inFleetLabel(host)).toBeUndefined();
  });
});

describe.each(["1.1", "2"] as const)("a transport with no client certificate over HTTP %s", (httpVersion) => {
  it.each<[string, NodeConnectTransportOptions["tls"]]>([
    ["https://billing:8443", {}],
    ["https://Billing.prod.svc:8443", { ca: bundle }],
    ["https://billing.prod.svc.cluster.local", () => ({ ca: bundle })],
    ["https://billing.prod.svc", { cert: bundle }],
  ])("refuses %s before dialing", async (baseUrl, tls) => {
    // The names do not resolve, so a call that had dialed would fail otherwise.
    const failure = await failureOf({ baseUrl, httpVersion, tls });
    expect(failure?.code).toBe(Code.Unavailable);
    expect(errorInfoOf(failure!)).toMatchObject({ code: "WORKLOAD_IDENTITY_UNAVAILABLE", emitter: "bones" });
  });

  it("refuses an in-fleet host over cleartext as insecure", async () => {
    const failure = await failureOf({ baseUrl: "http://billing.prod.svc:8080", httpVersion });
    expect(failure?.code).toBe(Code.FailedPrecondition);
    expect(errorInfoOf(failure!)).toMatchObject({ code: "INSECURE_IN_FLEET", emitter: "bones" });
  });

  it("reaches an in-fleet host with the client certificate of `tls`", async () => {
    const server = await listen(leaf(dir, ca, [], false, ["ledger.prod.svc"]));
    const restore = resolveToLoopback("ledger.prod.svc");
    try {
      const baseUrl = `https://ledger.prod.svc:${server.port}`;
      const tls = { ca: bundle, ...leaf(dir, ca, []) };
      expect(await failureOf({ baseUrl, httpVersion, tls })).toBeUndefined();
      expect(server.sawClientCert()).toBe(true);
    } finally {
      restore();
      server.close();
    }
  });

  it("reaches an in-fleet host with the identity of the Workload API", async () => {
    const own = "spiffe://prod.example/svc/bff";
    const svid = leaf(dir, ca, [own]);
    vi.mocked(startWatcherSafe).mockResolvedValueOnce(watcherFor(own, svid, ca) as never);
    const server = await listen(leaf(dir, ca, ["spiffe://prod.example/svc/ledger"]));
    const restore = resolveToLoopback("ledger.prod.svc");
    try {
      const baseUrl = `https://ledger.prod.svc:${server.port}`;
      expect(await failureOf({ baseUrl, httpVersion, pathRule: () => {} })).toBeUndefined();
      expect(server.sawClientCert()).toBe(true);
    } finally {
      restore();
      server.close();
    }
  });

  it("is not composed for an in-fleet host when no Workload API answers", async () => {
    vi.mocked(startWatcherSafe).mockResolvedValueOnce(null);
    const composed = configureNodeConnectTransport({
      baseUrl: "https://ledger.prod.svc:8080",
      profile: "service",
      httpVersion,
      pathRule: () => {},
    });
    await expect(composed).rejects.toMatchObject({
      name: "WorkloadIdentityError",
      code: "WORKLOAD_IDENTITY_UNAVAILABLE",
    });
  });

  it("reaches a public host over server-only TLS", async () => {
    const server = await listen(leaf(dir, ca, [], false, ["api.example.com"]));
    const restore = resolveToLoopback("api.example.com");
    try {
      const baseUrl = `https://api.example.com:${server.port}`;
      expect(await failureOf({ baseUrl, httpVersion, tls: { ca: bundle } })).toBeUndefined();
      expect(server.sawClientCert()).toBe(false);
    } finally {
      restore();
      server.close();
    }
  });

  it("reaches a pinned peer in the fleet with no client certificate", async () => {
    const peer = "spiffe://prod.example/svc/signer";
    const server = await listen(leaf(dir, ca, [peer]));
    const restore = resolveToLoopback("signer.prod.svc");
    try {
      const baseUrl = `https://signer.prod.svc:${server.port}`;
      const pinnedPeer = { bundle, peer, pathRule: () => {} };
      expect(await failureOf({ baseUrl, httpVersion, pinnedPeer })).toBeUndefined();
      expect(server.sawClientCert()).toBe(false);
    } finally {
      restore();
      server.close();
    }
  });
});

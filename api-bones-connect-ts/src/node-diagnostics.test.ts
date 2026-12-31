// SPDX-License-Identifier: MIT
//
// Driven against a real HTTP server on loopback. The whole point of this module
// is what Node's socket pool does under a peer close, and a mocked agent would
// assert our own idea of that rather than the runtime's.

import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import type { AddressInfo, Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Code, ConnectError } from "@connectrpc/connect";
import { afterEach, describe, expect, it } from "vitest";

import { authority, leaf } from "../../tests/typescript/steps/pinned_peer_fixtures.ts";
import { isNotDelivered } from "./delivery-evidence.js";
import {
  ConnectionFactsRecorder,
  createDiagnosticAgent,
  POOLED_SOCKET_IDLE_MS,
  formatConnectionFacts,
  makeConnectionDiagnosticsInterceptor,
  requestNeverLeft,
  readTlsState,
  resolveTlsIdentity,
  type ConnectionFacts,
} from "./node-diagnostics.js";

const servers: http.Server[] = [];

afterEach(async () => {
  await Promise.all(
    servers.splice(0).map((s) => new Promise<void>((r) => s.close(() => r()))),
  );
});

async function listen(handler: http.RequestListener): Promise<number> {
  const server = http.createServer(handler);
  servers.push(server);
  await new Promise<void>((r) => server.listen(0, r));
  return (server.address() as AddressInfo).port;
}

function post(agent: http.Agent, port: number, body: string): Promise<number> {
  return new Promise((resolve, reject) => {
    const req = http.request(
      { host: "127.0.0.1", port, method: "POST", path: "/rpc", agent },
      (res) => {
        res.resume();
        res.on("end", () => resolve(res.statusCode ?? 0));
      },
    );
    req.on("error", reject);
    req.end(body);
  });
}

const facts = (over: Partial<ConnectionFacts> = {}): ConnectionFacts => ({
  socketId: 1,
  authority: "origin:8443",
  reused: true,
  priorRequests: 2,
  ageAtAssignMs: 5_000,
  ageAtFailureMs: 5_001,
  idleBeforeAssignMs: 4_900,
  finBeforeFailureMs: 3,
  serverConnectionHeader: "keep-alive",
  serverKeepAliveHeader: "timeout=5",
  bytesWritten: 148,
  connected: true,
  unprocessed: false,
  http2: false,
  bytesRead: 0,
  responseStarted: false,
  tlsEstablished: null,
  alpnProtocol: null,
  tlsAuthorized: null,
  tlsAuthorizationError: null,
  ...over,
});

describe("formatConnectionFacts", () => {
  it("names a stale pooled socket and when the peer hung up", () => {
    expect(formatConnectionFacts(facts())).toBe(
      "socket=1, authority=origin:8443, reused after 2 request(s), age=5001ms, " +
        "idle-before-write=4900ms, peer FIN 3ms before the write failed, " +
        "server keep-alive: timeout=5, bytes w/r=148/0",
    );
  });

  it("distinguishes a fresh connection with no FIN observed", () => {
    const line = formatConnectionFacts(
      facts({ reused: false, priorRequests: 0, idleBeforeAssignMs: null, finBeforeFailureMs: null }),
    );
    expect(line).toContain("freshly connected");
    expect(line).toContain("no peer FIN observed");
    expect(line).not.toContain("idle-before-write");
  });

  it("falls back to the Connection header when no Keep-Alive is advertised", () => {
    expect(formatConnectionFacts(facts({ serverKeepAliveHeader: null }))).toContain(
      "server connection: keep-alive",
    );
  });
});

describe("ConnectionFactsRecorder", () => {
  it("hands back the most recent facts and only once", () => {
    const recorder = new ConnectionFactsRecorder();
    const since = Date.now();
    recorder.record(facts({ socketId: 1 }));
    recorder.record(facts({ socketId: 2 }));
    expect(recorder.take(since)?.socketId).toBe(2);
    expect(recorder.take(since)?.socketId).toBe(1);
    expect(recorder.take(since)).toBeNull();
  });

  it("refuses facts recorded before the call that is asking", () => {
    const recorder = new ConnectionFactsRecorder();
    recorder.record(facts());
    expect(recorder.take(Date.now() + 1_000)).toBeNull();
  });
});

describe("createDiagnosticAgent", () => {
  it("reports a failure on a pooled socket as reused, with the prior count", async () => {
    const recorder = new ConnectionFactsRecorder();
    const agent = createDiagnosticAgent(false, recorder);
    const since = Date.now();
    let seen = 0;
    // First call succeeds and leaves the socket in the pool with a keep-alive
    // policy on it; the second is killed mid-flight, which is the shape this
    // module exists to explain.
    const port = await listen((req, res) => {
      req.resume();
      seen += 1;
      if (seen === 1) {
        res.setHeader("keep-alive", "timeout=5");
        res.end("ok");
        return;
      }
      req.socket.destroy();
    });

    expect(await post(agent, port, "a")).toBe(200);
    await expect(post(agent, port, "b")).rejects.toThrow();
    await new Promise<void>((r) => setImmediate(r));

    const recorded = recorder.take(since);
    expect(recorded?.reused).toBe(true);
    expect(recorded?.priorRequests).toBe(1);
    expect(recorded?.idleBeforeAssignMs).not.toBeNull();
    expect(recorded?.serverKeepAliveHeader).toBe("timeout=5");
    agent.destroy();
  });

  it("records a peer close as connection facts", async () => {
    const recorder = new ConnectionFactsRecorder();
    const agent = createDiagnosticAgent(false, recorder);
    const since = Date.now();
    const port = await listen((req) => {
      req.socket.destroy();
    });

    await expect(post(agent, port, "x".repeat(64))).rejects.toThrow();
    await new Promise<void>((r) => setImmediate(r));

    const recorded = recorder.take(since);
    expect(recorded).not.toBeNull();
    expect(recorded?.reused).toBe(false);
    expect(recorded?.priorRequests).toBe(0);
    expect(recorded?.bytesWritten).toBeGreaterThan(0);
    agent.destroy();
  });
});

describe("pooled socket idle expiry", () => {
  it("closes a socket left unused in the pool, below the server's idle timeout", async () => {
    expect(POOLED_SOCKET_IDLE_MS).toBeLessThan(60_000);
    const agent = createDiagnosticAgent(false, new ConnectionFactsRecorder());
    try {
      const port = await listen((req, res) => {
        req.resume();
        res.end("ok");
      });
      expect(await post(agent, port, "a")).toBe(200);
      const [socket] = Object.values(agent.freeSockets).flat();
      expect(socket?.timeout).toBe(POOLED_SOCKET_IDLE_MS);
      socket?.emit("timeout");
      expect(socket?.destroyed).toBe(true);
    } finally {
      agent.destroy();
    }
  });
});

describe("resolveTlsIdentity", () => {
  it("passes static material through", () => {
    const material = { ca: "root", rejectUnauthorized: true };
    expect(resolveTlsIdentity(material)).toEqual(material);
  });

  it("calls a provider every time, so a rotated identity is picked up", () => {
    let generation = 0;
    const provider = (): { cert: string } => ({ cert: `svid-${(generation += 1)}` });
    expect(resolveTlsIdentity(provider)).toEqual({ cert: "svid-1" });
    expect(resolveTlsIdentity(provider)).toEqual({ cert: "svid-2" });
  });

  it("resolves an absent identity to no material rather than undefined", () => {
    expect(resolveTlsIdentity(undefined)).toEqual({});
  });
});

describe("createDiagnosticAgent tls", () => {
  it("leaves a plaintext agent's identity unresolved", async () => {
    const recorder = new ConnectionFactsRecorder();
    let resolved = 0;
    // A plaintext agent never reaches TLS. Resolving there would hand cert
    // material to a connection that cannot present it and quietly mask the
    // misconfiguration.
    const agent = createDiagnosticAgent(false, recorder, () => {
      resolved += 1;
      return {};
    });
    const port = await listen((req, res) => {
      req.resume();
      res.end("ok");
    });
    expect(await post(agent, port, "a")).toBe(200);
    expect(resolved).toBe(0);
    agent.destroy();
  });
});

describe("createDiagnosticAgent pool key", () => {
  const key = (agent: http.Agent): string =>
    agent.getName({ host: "peer.example", port: 443 } as never);

  it("includes the resolved session scope, so two pins never share a bucket", () => {
    const recorder = new ConnectionFactsRecorder();
    const one = createDiagnosticAgent(true, recorder, { sessionIdContext: "pin-one" });
    const two = createDiagnosticAgent(true, recorder, { sessionIdContext: "pin-two" });
    expect(key(one)).not.toBe(key(two));
    expect(key(one)).toContain("pin-one");
    one.destroy();
    two.destroy();
  });

  it("follows a rotating identity into a fresh bucket", () => {
    const recorder = new ConnectionFactsRecorder();
    let scope = "before";
    const agent = createDiagnosticAgent(true, recorder, () => ({ sessionIdContext: scope }));
    const before = key(agent);
    scope = "after";
    expect(key(agent)).not.toBe(before);
    agent.destroy();
  });

  it("leaves a plaintext agent's key untouched", () => {
    const recorder = new ConnectionFactsRecorder();
    const agent = createDiagnosticAgent(false, recorder, { sessionIdContext: "ignored" });
    expect(key(agent)).not.toContain("ignored");
    agent.destroy();
  });
});

describe("makeConnectionDiagnosticsInterceptor", () => {
  const unary = { stream: false, header: new Headers() } as never;

  it("appends the facts to a connection-write failure", async () => {
    const recorder = new ConnectionFactsRecorder();
    const interceptor = makeConnectionDiagnosticsInterceptor(recorder);
    const next = async (): Promise<never> => {
      recorder.record(facts());
      throw new ConnectError("write EPIPE", Code.Internal);
    };

    await expect(interceptor(next)(unary)).rejects.toThrow(
      /write EPIPE \(socket=1, .*peer FIN 3ms before the write failed/,
    );
  });

  it("leaves the code and cause intact", async () => {
    const recorder = new ConnectionFactsRecorder();
    const cause = new Error("underlying");
    const next = async (): Promise<never> => {
      recorder.record(facts());
      throw new ConnectError("write EPIPE", Code.Internal, undefined, undefined, cause);
    };

    const err = await makeConnectionDiagnosticsInterceptor(recorder)(next)(unary).catch(
      (e: unknown) => e as ConnectError,
    );
    expect(err.code).toBe(Code.Internal);
    expect(err.cause).toBe(cause);
  });

  it("passes every other failure through untouched", async () => {
    const recorder = new ConnectionFactsRecorder();
    const original = new ConnectError("nope", Code.PermissionDenied);
    const next = async (): Promise<never> => {
      throw original;
    };
    await expect(makeConnectionDiagnosticsInterceptor(recorder)(next)(unary)).rejects.toBe(
      original,
    );
  });

  it("leaves the failure alone when no facts were recorded for it", async () => {
    const recorder = new ConnectionFactsRecorder();
    const original = new ConnectError("write EPIPE", Code.Internal);
    const next = async (): Promise<never> => {
      throw original;
    };
    await expect(makeConnectionDiagnosticsInterceptor(recorder)(next)(unary)).rejects.toBe(
      original,
    );
  });
});

describe("TLS state on a failed connection", () => {
  it("separates a handshake that never completed from a peer that hung up", () => {
    // The distinction this exists for: both look like a young, broken socket,
    // and only one of them is the server's problem.
    expect(formatConnectionFacts(facts({ tlsEstablished: false }))).toContain(
      "TLS handshake had not completed",
    );
    const established = formatConnectionFacts(
      facts({ tlsEstablished: true, alpnProtocol: "http/1.1" }),
    );
    expect(established).toContain("alpn=http/1.1");
    expect(established).not.toContain("TLS handshake had not completed");
  });

  it("names what refused the peer's certificate", () => {
    expect(
      formatConnectionFacts(
        facts({
          tlsEstablished: true,
          alpnProtocol: "h2",
          tlsAuthorized: false,
          tlsAuthorizationError: "unable to verify the first certificate",
        }),
      ),
    ).toContain("peer unverified: unable to verify the first certificate");
  });

  it("says nothing about TLS for a plaintext socket", () => {
    const line = formatConnectionFacts(facts());
    expect(line).not.toContain("alpn=");
    expect(line).not.toContain("TLS handshake");
  });

  it("reads a socket with no TLS half as having none", () => {
    expect(readTlsState({ encrypted: false }, false)).toEqual({
      tlsEstablished: null,
      alpnProtocol: null,
      tlsAuthorized: null,
      tlsAuthorizationError: null,
    });
  });

  it("reports an unfinished handshake as no session rather than as absent TLS", () => {
    // Absent TLS answers null for a different reason, and the two must not read
    // the same.
    expect(readTlsState({ encrypted: true }, false)).toMatchObject({
      tlsEstablished: false,
    });
    expect(readTlsState({ encrypted: true, alpnProtocol: "h2" }, true)).toMatchObject({
      tlsEstablished: true,
      alpnProtocol: "h2",
    });
  });
});

describe("delivery evidence", () => {
  const unary = { stream: false, header: new Headers() } as never;
  const failWith = async (over: Partial<ConnectionFacts>): Promise<ConnectError> => {
    const recorder = new ConnectionFactsRecorder();
    const next = async (): Promise<never> => {
      recorder.record(facts(over));
      throw new ConnectError("write EPIPE", Code.Internal);
    };
    try {
      await makeConnectionDiagnosticsInterceptor(recorder)(next)(unary);
    } catch (err) {
      return ConnectError.from(err);
    }
    throw new Error("expected a failure");
  };

  it("proves a TLS socket that never finished its handshake carried no request", () => {
    // 411 bytes written were the ClientHello, not the request.
    expect(requestNeverLeft(facts({ tlsEstablished: false, bytesWritten: 411 }))).toBe(true);
    expect(requestNeverLeft(facts({ tlsEstablished: true, bytesWritten: 411 }))).toBe(false);
  });

  it("proves a plaintext socket carried nothing only while it wrote nothing", () => {
    expect(requestNeverLeft(facts({ tlsEstablished: null, bytesWritten: 0 }))).toBe(true);
    expect(requestNeverLeft(facts({ tlsEstablished: null, bytesWritten: 200 }))).toBe(false);
  });

  it("marks a pre-handshake failure as not delivered", async () => {
    const err = await failWith({ tlsEstablished: false, bytesWritten: 411 });
    expect(isNotDelivered(err)).toBe(true);
    expect(err.code).toBe(Code.Internal);
  });

  it("proves a socket that never connected carried nothing", () => {
    expect(requestNeverLeft(facts({ connected: false, bytesWritten: 0 }))).toBe(true);
    expect(formatConnectionFacts(facts({ connected: false }))).toContain("connection never opened");
  });

  it("does not mark a failure on an established session", async () => {
    const err = await failWith({ tlsEstablished: true, bytesWritten: 900 });
    expect(isNotDelivered(err)).toBe(false);
  });
});

describe("a destroyed TLS socket", () => {
  const unary = { stream: false, header: new Headers() } as never;

  it("is not read as never handshaken after EPIPE on an established session", async () => {
    const dir = mkdtempSync(join(tmpdir(), "destroyed-tls-"));
    const ca = authority(dir);
    const served = leaf(dir, ca, [], false, ["localhost"]);
    let requests = 0;
    const server = https.createServer({ cert: served.cert, key: served.key }, (req, res) => {
      requests += 1;
      req.resume();
      res.end("ok");
    });
    await new Promise<void>((r) => server.listen(0, "localhost", r));
    const { port } = server.address() as AddressInfo;
    const recorder = new ConnectionFactsRecorder();
    const agent = createDiagnosticAgent(true, recorder, { ca: readFileSync(ca.cert, "utf8") });
    const call = (onSocket?: (socket: Socket) => void): Promise<void> =>
      new Promise((resolve, reject) => {
        const req = https.request(
          { host: "localhost", port, method: "POST", path: "/rpc", agent },
          (res) => {
            res.resume();
            res.on("end", () => resolve());
          },
        );
        req.on("error", (cause) =>
          reject(new ConnectError(cause.message, Code.Internal, undefined, undefined, cause)),
        );
        if (onSocket !== undefined) req.once("socket", onSocket);
        req.end("body");
      });

    try {
      await call();
      const next = async (): Promise<never> => {
        await call((socket) => {
          socket.destroy(Object.assign(new Error("write EPIPE"), { code: "EPIPE" }));
        });
        throw new Error("expected the write to fail");
      };
      const err = await makeConnectionDiagnosticsInterceptor(recorder)(next)(unary).then(
        () => {
          throw new Error("expected a failure");
        },
        (e: unknown) => ConnectError.from(e),
      );
      expect(err.rawMessage).toContain("write EPIPE");
      expect(err.rawMessage).toContain("reused after 1 request(s)");
      expect(err.rawMessage).not.toContain("TLS handshake had not completed");
      expect(isNotDelivered(err)).toBe(false);
      expect(requests).toBe(1);
    } finally {
      agent.destroy();
      server.closeAllConnections();
      await new Promise<void>((r) => server.close(() => r()));
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

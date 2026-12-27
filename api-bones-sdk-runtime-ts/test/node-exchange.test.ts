// SPDX-License-Identifier: MIT
import { execFile, execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import * as http2 from "node:http2";
import * as net from "node:net";
import type { AddressInfo, Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomUUID, X509Certificate } from "node:crypto";
import * as tls from "node:tls";
import { promisify } from "node:util";
import ts from "typescript";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { EXCHANGE_SLOT, createNodeExchange, installNodeExchange, type ExchangeRequest, type ExchangeWire, type NodeExchange } from "../src/node-exchange.js";

v8.setFlagsFromString("--expose-gc");

const { NGHTTP2_CANCEL } = http2.constants;
const encoder = new TextEncoder();

/** An h2c server that records its sessions and hands every stream to `handle`. */
interface Peer {
  readonly port: number;
  readonly sessions: http2.ServerHttp2Session[];
  readonly closed: () => number;
  stop(): Promise<void>;
}

async function listen(either: http2.Http2Server | http2.Http2SecureServer, where: number | string, address = "127.0.0.1"): Promise<Peer> {
  const server = either as http2.Http2Server;
  const sessions: http2.ServerHttp2Session[] = [];
  let closed = 0;
  server.on("session", (session) => {
    sessions.push(session);
    // Only the client's handles may keep the process alive in these tests.
    session.unref();
    session.on("close", () => {
      closed += 1;
    });
    session.on("error", () => undefined);
  });
  await new Promise<void>((resolve) => (typeof where === "number" ? server.listen(where, address, resolve) : server.listen(where, resolve)));
  const port = typeof where === "number" ? (server.address() as AddressInfo).port : 0;
  return {
    port,
    sessions,
    closed: () => closed,
    stop: () =>
      new Promise<void>((resolve) => {
        for (const session of sessions) session.destroy();
        server.close(() => resolve());
      }),
  };
}

function h2c(handle: (stream: http2.ServerHttp2Stream, headers: http2.IncomingHttpHeaders) => void): Promise<Peer> {
  const server = http2.createServer();
  server.on("stream", (stream, headers) => {
    stream.on("error", () => undefined);
    handle(stream, headers);
  });
  return listen(server, 0);
}

function request(port: number, overrides: Partial<ExchangeRequest> = {}): ExchangeRequest {
  return {
    connect: { tcp: { host: "127.0.0.1", port, servername: "localhost", tls: null } },
    owner: "module-a",
    generation: 0,
    method: "POST",
    path: "/pkg.Svc/Method",
    headers: [],
    body: new Uint8Array(),
    signal: new AbortController().signal,
    peerAdmissible: null,
    destinationAdmissible: null,
    recordWire: null,
    peers: null,
    background: false,
    ...overrides,
  };
}

async function read(body: ReadableStream<Uint8Array>): Promise<string> {
  const decoder = new TextDecoder();
  let text = "";
  for await (const chunk of body as unknown as AsyncIterable<Uint8Array>) text += decoder.decode(chunk, { stream: true });
  return text;
}

/** Calls a peer that drops the TCP connection after the first chunk, and checks how the body fails. */
async function expectDropMidBodyToStateNoStreamReset(
  either: http2.Http2Server | http2.Http2SecureServer,
  call: (port: number) => ExchangeRequest,
): Promise<void> {
  const server = either as http2.Http2Server;
  const connections: Socket[] = [];
  server.on("connection", (socket) => connections.push(socket));
  server.on("stream", (stream) => {
    stream.on("error", () => undefined);
    stream.respond({ ":status": 200 });
    stream.write("first");
    globalThis.setTimeout(() => connections[0].destroy(), 30);
  });
  const peer = await listen(server, 0);
  try {
    const response = await host.exchange(call(peer.port));
    const dropped = await read(response.body).catch((error: Error & { wire: ExchangeWire }) => error);
    expect(dropped).toMatchObject({ message: expect.stringMatching(/closed before it ended/), wire: { stage: "after_response_head" } });
    expect(dropped).not.toHaveProperty("wire.streamReset");
  } finally {
    await peer.stop();
  }
}

/** The RST_STREAM code of the next stream the peer closes. */
function resetCode(): { watch(stream: http2.ServerHttp2Stream): void; code: Promise<number> } {
  let resolve: (code: number) => void = () => undefined;
  const code = new Promise<number>((done) => {
    resolve = done;
  });
  return { watch: (stream) => void stream.once("close", () => resolve(stream.rstCode)), code };
}

async function settled(condition: () => boolean): Promise<void> {
  for (let i = 0; i < 400 && !condition(); i += 1) await new Promise((resolve) => globalThis.setImmediate(resolve));
  expect(condition()).toBe(true);
}

/** Waits up to `ms` for `condition`, polling on a real timer. */
async function within(ms: number, condition: () => boolean): Promise<void> {
  for (let waited = 0; waited < ms && !condition(); waited += 20) await new Promise((resolve) => globalThis.setTimeout(resolve, 20));
  expect(condition()).toBe(true);
}

/** True while a TCP socket is ref'd; the h2c servers unref theirs, so only client sockets count. */
function clientSocketActive(): boolean {
  return process.getActiveResourcesInfo().includes("TCPSocketWrap");
}

let host: NodeExchange;
beforeAll(() => {
  host = createNodeExchange();
});
afterEach(() => {
  host.close();
});
afterAll(() => {
  host.close();
});

/** The prototype that gives `instance` its `setTimeout`. */
function timeoutOwner(instance: object): { setTimeout(ms: number): unknown } {
  let owner: object | null = Object.getPrototypeOf(instance) as object | null;
  while (owner !== null && !Object.prototype.hasOwnProperty.call(owner, "setTimeout")) owner = Object.getPrototypeOf(owner) as object | null;
  if (owner === null) throw new Error("no prototype gives setTimeout");
  return owner as { setTimeout(ms: number): unknown };
}

describe("the exchange over h2c", () => {
  it("sets no idle timeout on the stream, the session or the socket of a streamed response", async () => {
    const served: http2.ServerHttp2Stream[] = [];
    const peer = await h2c((stream) => {
      served.push(stream);
      stream.respond({ ":status": 200 });
      stream.write("first");
    });
    const probe = http2.connect(`http://127.0.0.1:${peer.port}`);
    const probeStream = probe.request();
    probeStream.on("error", () => undefined);
    const spies = [timeoutOwner(probe), timeoutOwner(probeStream), timeoutOwner(new net.Socket())].map((owner) => vi.spyOn(owner, "setTimeout"));
    await settled(() => served.length === 1);
    probe.destroy();
    served.length = 0;
    try {
      const response = await host.exchange(request(peer.port));
      const text = read(response.body);
      await settled(() => served.length === 1);
      served[0]?.end("second");
      expect(await text).toBe("firstsecond");
      expect(spies.flatMap((spy) => spy.mock.calls).filter(([ms]) => (ms as number) > 0)).toEqual([]);
    } finally {
      for (const spy of spies) spy.mockRestore();
      await peer.stop();
    }
  });

  it("sends the headers the core marks sensitive as never indexed", async () => {
    const unindexed: unknown[] = [];
    const peer = await h2c((stream, headers) => {
      unindexed.push((headers as unknown as Record<symbol, unknown>)[http2.sensitiveHeaders as symbol]);
      stream.respond({ ":status": 200 });
      stream.end();
    });
    try {
      const response = await host.exchange(
        request(peer.port, {
          headers: [
            ["authorization", "Bearer fake-own"],
            ["brefwiz-relayed-credential", "fake-relayed"],
            ["x-plain", "shown"],
          ],
          sensitive: ["authorization", "brefwiz-relayed-credential"],
        }),
      );
      await read(response.body);
      expect(unindexed).toEqual([expect.arrayContaining(["authorization", "brefwiz-relayed-credential"])]);
      expect(unindexed[0]).not.toContain("x-plain");
    } finally {
      await peer.stop();
    }
  });

  it("carries method, path, headers and body, and returns the response bytes as sent", async () => {
    const seen: http2.IncomingHttpHeaders[] = [];
    const sent: string[] = [];
    const peer = await h2c((stream, headers) => {
      seen.push(headers);
      let text = "";
      stream.on("data", (chunk: Buffer) => {
        text += chunk.toString("utf8");
      });
      stream.on("end", () => {
        sent.push(text);
        stream.respond({ ":status": 201, "content-type": "application/proto", "x-reply": "yes" });
        stream.end("answer");
      });
    });
    try {
      const response = await host.exchange(
        request(peer.port, {
          headers: [
            ["content-type", "application/proto"],
            ["x-twice", "one"],
            ["x-twice", "two"],
          ],
          body: encoder.encode("question"),
        }),
      );
      expect(response.status).toBe(201);
      expect(response.headers.filter(([name]) => name.startsWith(":"))).toEqual([]);
      expect(response.headers).toContainEqual(["x-reply", "yes"]);
      expect(await read(response.body)).toBe("answer");
      expect(sent).toEqual(["question"]);
      expect(seen[0][":method"]).toBe("POST");
      expect(seen[0][":path"]).toBe("/pkg.Svc/Method");
      expect(seen[0]["x-twice"]).toBe("one, two");
      expect(seen[0]["accept-encoding"]).toBeUndefined();
    } finally {
      await peer.stop();
    }
  });

  it("serves every call of one (owner, connect, generation) from one session", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      for (let i = 0; i < 3; i += 1) await read((await host.exchange(request(peer.port, { generation: 1 }))).body);
      expect(peer.sessions.length).toBe(1);
    } finally {
      await peer.stop();
    }
  });

  it("keeps a session per peer set of one (owner, connect, generation)", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      const first = ["spiffe://example.test/svc/ledger-a"];
      const second = ["spiffe://example.test/svc/ledger-b"];
      for (const peers of [first, second, null]) await read((await host.exchange(request(peer.port, { generation: 1, peers }))).body);
      expect(peer.sessions.length).toBe(3);
      // An equal set of another array is the same pool.
      for (const peers of [[...first], [...second], null]) await read((await host.exchange(request(peer.port, { generation: 1, peers }))).body);
      expect(peer.sessions.length).toBe(3);
    } finally {
      await peer.stop();
    }
  });

  it("does not share sessions between owners that use the same generation number", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      await read((await host.exchange(request(peer.port, { owner: "module-a", generation: 2 }))).body);
      await read((await host.exchange(request(peer.port, { owner: "module-b", generation: 2 }))).body);
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("compares generations only within one owner", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      // Module a has seen generation 5; module b's generation 1 is not older for b.
      await read((await host.exchange(request(peer.port, { owner: "module-a", generation: 5 }))).body);
      await read((await host.exchange(request(peer.port, { owner: "module-b", generation: 1 }))).body);
      // Both stay open, and b's next call reuses its session.
      await read((await host.exchange(request(peer.port, { owner: "module-b", generation: 1 }))).body);
      expect(peer.sessions.length).toBe(2);
      expect(peer.closed()).toBe(0);
      // Module b moving on closes only b's older session.
      await read((await host.exchange(request(peer.port, { owner: "module-b", generation: 2 }))).body);
      await settled(() => peer.closed() === 1);
      expect(peer.sessions.length).toBe(3);
      expect(peer.sessions[0].closed || peer.sessions[0].destroyed).toBe(false);
    } finally {
      await peer.stop();
    }
  });

  it("closes the older generation once its call finished and never serves a call from it", async () => {
    let release: () => void = () => undefined;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    const peer = await h2c((stream, headers) => {
      stream.respond({ ":status": 200 });
      stream.write("head;");
      if (headers["x-hold"] === "yes") void held.then(() => stream.end("tail"));
      else stream.end("only");
    });
    try {
      const first = await host.exchange(request(peer.port, { generation: 1, headers: [["x-hold", "yes"]] }));
      const second = await host.exchange(request(peer.port, { generation: 2 }));
      expect(peer.sessions.length).toBe(2);
      expect(await read(second.body)).toBe("head;only");
      // The call in flight finishes on its own generation's session.
      expect(peer.closed()).toBe(0);
      release();
      expect(await read(first.body)).toBe("head;tail");
      await settled(() => peer.closed() === 1);
      expect(peer.sessions[1].closed).toBe(false);
    } finally {
      await peer.stop();
    }
  });

  it("serves a call minted under an older generation from a session of its own", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      await read((await host.exchange(request(peer.port, { generation: 2 }))).body);
      await read((await host.exchange(request(peer.port, { generation: 1 }))).body);
      await settled(() => peer.closed() === 1);
      expect(peer.sessions.length).toBe(2);
      // The newer generation's session is untouched and still pooled.
      await read((await host.exchange(request(peer.port, { generation: 2 }))).body);
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("resets the stream with CANCEL when the signal aborts after the head", async () => {
    const reset = resetCode();
    const peer = await h2c((stream) => {
      reset.watch(stream);
      stream.respond({ ":status": 200 });
      stream.write("first");
    });
    try {
      const abort = new AbortController();
      const response = await host.exchange(request(peer.port, { signal: abort.signal }));
      const reader = response.body.getReader();
      expect(new TextDecoder().decode((await reader.read()).value)).toBe("first");
      abort.abort();
      await expect(reader.read()).rejects.toMatchObject({ name: "AbortError" });
      expect(await reset.code).toBe(NGHTTP2_CANCEL);
    } finally {
      await peer.stop();
    }
  });

  it("rejects with an AbortError and resets with CANCEL when the signal aborts before the head", async () => {
    const reset = resetCode();
    let arrived = false;
    const peer = await h2c((stream) => {
      arrived = true;
      reset.watch(stream);
    });
    try {
      const abort = new AbortController();
      const pending = host.exchange(request(peer.port, { signal: abort.signal }));
      pending.catch(() => undefined);
      await settled(() => arrived);
      abort.abort();
      await expect(pending).rejects.toMatchObject({ name: "AbortError" });
      expect(await reset.code).toBe(NGHTTP2_CANCEL);
    } finally {
      await peer.stop();
    }
  });

  it("does not connect for a signal that is already aborted", async () => {
    const peer = await h2c(() => undefined);
    try {
      await expect(host.exchange(request(peer.port, { signal: AbortSignal.abort() }))).rejects.toMatchObject({ name: "AbortError" });
      expect(peer.sessions.length).toBe(0);
    } finally {
      await peer.stop();
    }
  });

  it("resets the stream with CANCEL when the body stream is cancelled", async () => {
    const reset = resetCode();
    const peer = await h2c((stream) => {
      reset.watch(stream);
      stream.respond({ ":status": 200 });
      stream.write("first");
    });
    try {
      const response = await host.exchange(request(peer.port));
      const reader = response.body.getReader();
      await reader.read();
      await reader.cancel();
      expect(await reset.code).toBe(NGHTTP2_CANCEL);
    } finally {
      await peer.stop();
    }
  });

  it("records the facts of an abort after the request write once, before abort() returns", async () => {
    let arrived = false;
    const peer = await h2c(() => {
      arrived = true;
    });
    try {
      const abort = new AbortController();
      const records: ExchangeWire[] = [];
      const pending = host.exchange(request(peer.port, { body: encoder.encode("body"), signal: abort.signal, recordWire: (wire) => records.push(wire) }));
      pending.catch(() => undefined);
      await settled(() => arrived);
      abort.abort();
      expect(records).toEqual([expect.objectContaining({ stage: "after_request_write", remoteAddress: "127.0.0.1", remotePort: peer.port })]);
      expect(records[0].bytesWritten).toBeGreaterThan(0);
      await expect(pending).rejects.toMatchObject({ name: "AbortError", wire: { stage: "after_request_write" } });
      expect(records.length).toBe(1);
    } finally {
      await peer.stop();
    }
  });

  it("records after_response_head before cancel() of an open body returns, and nothing for a later abort", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.write("first");
    });
    try {
      const abort = new AbortController();
      const records: ExchangeWire[] = [];
      const over = { signal: abort.signal, recordWire: (wire: ExchangeWire) => records.push(wire) };
      const reader = (await host.exchange(request(peer.port, over))).body.getReader();
      await reader.read();
      const cancelled = reader.cancel();
      expect(records.map((wire) => wire.stage)).toEqual(["after_response_head"]);
      await cancelled;
      abort.abort();
      expect(records.length).toBe(1);
      // The second call rides the pooled connection.
      const again = (await host.exchange(request(peer.port, { recordWire: over.recordWire }))).body.getReader();
      await again.read();
      await again.cancel();
      expect(records[1].stage).toBe("reused_after_response_head");
    } finally {
      await peer.stop();
    }
  });

  it("records nothing once the body ended", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("done");
    });
    try {
      const abort = new AbortController();
      const records: ExchangeWire[] = [];
      const response = await host.exchange(request(peer.port, { signal: abort.signal, recordWire: (wire) => records.push(wire) }));
      await read(response.body);
      abort.abort();
      expect(records).toEqual([]);
    } finally {
      await peer.stop();
    }
  });

  it("tolerates a null sink and one that throws", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.write("first");
    });
    try {
      const throwing = (): void => {
        throw new Error("the sink is gone");
      };
      for (const recordWire of [null, throwing]) {
        const reader = (await host.exchange(request(peer.port, { recordWire }))).body.getReader();
        await reader.read();
        await expect(reader.cancel()).resolves.toBeUndefined();
      }
    } finally {
      await peer.stop();
    }
  });

  it("states the facts of a failed dial on its rejection, leaving out what it never learned", async () => {
    const peer = await h2c(() => undefined);
    const port = peer.port;
    await peer.stop();
    await expect(host.exchange(request(port))).rejects.toMatchObject({ code: "ECONNREFUSED", wire: { stage: "tcp_connect", remoteAddress: "127.0.0.1", remotePort: port } });
    const wire = await host.exchange(request(port)).catch((error: { wire: ExchangeWire }) => error.wire);
    expect(Object.keys(wire).sort()).toEqual(["remoteAddress", "remotePort", "stage"]);
  });

  it("states the h2 code of a stream the peer reset on the body's error", async () => {
    const peer = await h2c((stream) => {
      // `close(code)` ends the writable side first. Awaiting trailers keeps END_STREAM off that
      // last frame, so the caller sees a reset and not a body that ended.
      stream.respond({ ":status": 200 }, { waitForTrailers: true });
      stream.write("first");
      globalThis.setTimeout(() => stream.close(http2.constants.NGHTTP2_INTERNAL_ERROR), 30);
    });
    try {
      const response = await host.exchange(request(peer.port));
      await expect(read(response.body)).rejects.toMatchObject({ wire: { stage: "after_response_head", h2Code: http2.constants.NGHTTP2_INTERNAL_ERROR, streamReset: true } });
    } finally {
      await peer.stop();
    }
  });

  it("rejects with the connection's error when nothing listens", async () => {
    const peer = await h2c(() => undefined);
    const port = peer.port;
    await peer.stop();
    await expect(host.exchange(request(port))).rejects.toBeInstanceOf(Error);
  });

  it("reopens a session after the peer closed the pooled one", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      await read((await host.exchange(request(peer.port, { generation: 1 }))).body);
      peer.sessions[0].close();
      await settled(() => peer.closed() === 1);
      await new Promise((resolve) => globalThis.setTimeout(resolve, 25));
      expect(await read((await host.exchange(request(peer.port, { generation: 1 }))).body)).toBe("ok");
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("marks a refused stream as never run and serves the next call from a new session", async () => {
    let served = 0;
    const peer = await h2c((stream) => {
      served += 1;
      if (served === 1) {
        stream.close(http2.constants.NGHTTP2_REFUSED_STREAM);
        return;
      }
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      await expect(host.exchange(request(peer.port))).rejects.toMatchObject({ neverRan: true });
      expect(await read((await host.exchange(request(peer.port))).body)).toBe("ok");
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("marks a stream a clean GOAWAY excluded as never run", async () => {
    const peer = await h2c((stream) => {
      if (stream.id !== 1) {
        stream.session?.goaway(http2.constants.NGHTTP2_NO_ERROR, 1);
        return;
      }
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      await read((await host.exchange(request(peer.port))).body);
      await expect(host.exchange(request(peer.port))).rejects.toMatchObject({ neverRan: true });
    } finally {
      await peer.stop();
    }
  });

  it("does not mark a request that may have run", async () => {
    const peer = await h2c((stream) => stream.close(http2.constants.NGHTTP2_INTERNAL_ERROR));
    try {
      await expect(host.exchange(request(peer.port))).rejects.not.toHaveProperty("neverRan");
    } finally {
      await peer.stop();
    }
    // A connection that was never established is not replayed either.
    await expect(host.exchange(request(peer.port, { owner: "module-b" }))).rejects.not.toHaveProperty("neverRan");
  });

  it("does not leave a failed connection in the pool", async () => {
    const first = await h2c(() => undefined);
    const { port } = first;
    await first.stop();
    await expect(host.exchange(request(port, { generation: 1 }))).rejects.toBeInstanceOf(Error);
    const server = http2.createServer();
    server.on("stream", (stream) => {
      stream.on("error", () => undefined);
      stream.respond({ ":status": 200 });
      stream.end("back");
    });
    const second = await listen(server, port);
    try {
      expect(await read((await host.exchange(request(port, { generation: 1 }))).body)).toBe("back");
      expect(second.sessions.length).toBe(1);
    } finally {
      await second.stop();
    }
  });

  it("returns every value of a repeated response header", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200, "set-cookie": ["a=1", "b=2"] });
      stream.end("ok");
    });
    try {
      const response = await host.exchange(request(peer.port));
      expect(response.headers.filter(([name]) => name === "set-cookie")).toEqual([
        ["set-cookie", "a=1"],
        ["set-cookie", "b=2"],
      ]);
      await read(response.body);
    } finally {
      await peer.stop();
    }
  });

  it("errors the body when the connection drops before the stream ended", async () => {
    await expectDropMidBodyToStateNoStreamReset(http2.createServer(), (port) => request(port));
  });

  it("lets go of the process once no call uses the session, and reuses it for the next call", async () => {
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
    try {
      await read((await host.exchange(request(peer.port, { generation: 1 }))).body);
      await within(5000, () => !clientSocketActive());
      expect(await read((await host.exchange(request(peer.port, { generation: 1 }))).body)).toBe("ok");
      expect(peer.sessions.length).toBe(1);
    } finally {
      await peer.stop();
    }
  });

  it("lets go of the process while a body nobody reads waits, and keeps serving it once read", async () => {
    const reset = resetCode();
    const peer = await h2c((stream) => {
      reset.watch(stream);
      stream.respond({ ":status": 200 });
      for (let i = 0; i < 8; i += 1) stream.write(Buffer.alloc(16_384, 97));
    });
    try {
      const response = await host.exchange(request(peer.port));
      // Unread, the response holds nothing: the client socket no longer keeps the process alive.
      await within(5000, () => !clientSocketActive());
      const reader = response.body.getReader();
      expect((await reader.read()).value?.byteLength).toBeGreaterThan(0);
      await reader.cancel();
      expect(await reset.code).toBe(NGHTTP2_CANCEL);
    } finally {
      await peer.stop();
    }
  });

  /** A peer whose streams answer one chunk and stay open until the test ends them, by `x-name`. */
  async function watched(): Promise<{ peer: Peer; streams: Map<string, http2.ServerHttp2Stream> }> {
    const streams = new Map<string, http2.ServerHttp2Stream>();
    const peer = await h2c((stream, headers) => {
      streams.set(String(headers["x-name"]), stream);
      stream.respond({ ":status": 200 });
      stream.write("first");
    });
    return { peer, streams };
  }

  /** Opens a stream and leaves a read of it pending. */
  async function beingRead(port: number, name: string, background: boolean) {
    const response = await host.exchange(request(port, { headers: [["x-name", name]], background }));
    const reader = response.body.getReader();
    expect((await reader.read()).done).toBe(false);
    const next = reader.read();
    await new Promise((resolve) => globalThis.setImmediate(resolve));
    return { reader, next };
  }

  it("never holds the process for a background watch whose body is being read", async () => {
    const { peer, streams } = await watched();
    try {
      await within(5000, () => !clientSocketActive());
      const watch = await beingRead(peer.port, "watch", true);
      expect(clientSocketActive()).toBe(false);
      streams.get("watch")?.write("second");
      expect(new TextDecoder().decode((await watch.next).value)).toBe("second");
      expect(clientSocketActive()).toBe(false);
      await watch.reader.cancel();
    } finally {
      await peer.stop();
    }
  });

  it("holds the process for a foreground call whose body is being read", async () => {
    const { peer, streams } = await watched();
    try {
      const call = await beingRead(peer.port, "call", false);
      expect(clientSocketActive()).toBe(true);
      streams.get("call")?.end();
      expect((await call.next).done).toBe(true);
      await within(5000, () => !clientSocketActive());
    } finally {
      await peer.stop();
    }
  });

  it("holds a shared session only while a call that is not background uses it", async () => {
    const { peer, streams } = await watched();
    try {
      await within(5000, () => !clientSocketActive());
      const watch = await beingRead(peer.port, "watch", true);
      expect(clientSocketActive()).toBe(false);
      const call = await beingRead(peer.port, "call", false);
      expect(clientSocketActive()).toBe(true);
      const second = await beingRead(peer.port, "second-watch", true);
      expect(clientSocketActive()).toBe(true);
      streams.get("call")?.end();
      expect((await call.next).done).toBe(true);
      await within(5000, () => !clientSocketActive());
      expect(peer.sessions.length).toBe(1);
      await watch.reader.cancel();
      await second.reader.cancel();
    } finally {
      await peer.stop();
    }
  });
});

describe("giving up a call whose request body is still queued", () => {
  /** A peer with a small stream window: it never reads a stalled request and echoes every other one. */
  async function stalling(answerStalled: (stream: http2.ServerHttp2Stream) => void) {
    const reset = resetCode();
    const stalled: http2.ServerHttp2Stream[] = [];
    const server = http2.createServer({ settings: { initialWindowSize: 1024 } });
    server.on("stream", (stream, headers) => {
      stream.on("error", () => undefined);
      if (headers["x-stall"] === "yes") {
        stalled.push(stream);
        reset.watch(stream);
        answerStalled(stream);
        return;
      }
      let text = "";
      stream.on("data", (chunk: Buffer) => {
        text += chunk.toString("utf8");
      });
      stream.on("end", () => {
        stream.respond({ ":status": 200 });
        stream.end(`echo:${text}`);
      });
    });
    const peer = await listen(server, 0);
    const call = async (text: string) => read((await host.exchange(request(peer.port, { body: encoder.encode(text) }))).body);
    // The pooled session has applied the peer's window before the large body is sent.
    expect(await call("first")).toBe("echo:first");
    const large = (overrides: Partial<ExchangeRequest> = {}) => request(peer.port, { headers: [["x-stall", "yes"]], body: new Uint8Array(1 << 20), ...overrides });
    return { peer, reset: reset.code, stalled, call, large };
  }

  const pause = (ms: number) => new Promise<void>((resolve) => globalThis.setTimeout(resolve, ms));

  /** Rejects when `work` has not settled after `ms`. */
  async function bounded<T>(ms: number, work: Promise<T>): Promise<T> {
    let timer: ReturnType<typeof globalThis.setTimeout> | undefined;
    const late = new Promise<never>((_resolve, reject) => {
      timer = globalThis.setTimeout(() => reject(new Error(`not settled after ${ms} ms`)), ms);
    });
    try {
      return await Promise.race([work, late]);
    } finally {
      globalThis.clearTimeout(timer);
    }
  }

  /** Runs `giveUp` and answers how long a 50 ms timer set at that moment took to fire. */
  function timedFrom(giveUp: () => void): Promise<number> {
    const started = globalThis.performance.now();
    const fired = new Promise<number>((resolve) => globalThis.setTimeout(() => resolve(globalThis.performance.now() - started), 50));
    giveUp();
    return fired;
  }

  /** The thread stayed free, the stream was reset with CANCEL and the session serves the next call. */
  async function releasedAndServing(elapsed: Promise<number>, { reset, call }: Pick<Awaited<ReturnType<typeof stalling>>, "reset" | "call">) {
    expect(await elapsed).toBeLessThan(200);
    expect(await bounded(1000, reset)).toBe(NGHTTP2_CANCEL);
    expect(await bounded(1000, call("next"))).toBe("echo:next");
    await within(5000, () => !clientSocketActive());
  }

  it("rejects an aborted call, resets with CANCEL, keeps the thread free and serves the next call", async () => {
    const { peer, reset, stalled, call, large } = await stalling(() => undefined);
    try {
      const abort = new AbortController();
      const pending = host.exchange(large({ signal: abort.signal }));
      pending.catch(() => undefined);
      await settled(() => stalled.length === 1);
      await pause(50);
      const elapsed = timedFrom(() => abort.abort());
      await expect(bounded(1000, pending)).rejects.toMatchObject({ name: "AbortError", wire: { stage: "reused_before_request_write" } });
      await releasedAndServing(elapsed, { reset, call });
    } finally {
      await peer.stop();
    }
  });

  it("cancels a response body, resets with CANCEL, keeps the thread free and serves the next call", async () => {
    const { peer, reset, call, large } = await stalling((stream) => {
      stream.respond({ ":status": 200 });
      stream.write("early");
    });
    try {
      const reader = (await bounded(1000, host.exchange(large()))).body.getReader();
      expect(new TextDecoder().decode((await reader.read()).value)).toBe("early");
      await pause(50);
      let cancelled: Promise<void> = Promise.resolve();
      const elapsed = timedFrom(() => {
        cancelled = reader.cancel();
      });
      await bounded(1000, cancelled);
      await releasedAndServing(elapsed, { reset, call });
    } finally {
      await peer.stop();
    }
  });
});

describe("releasing an owner", () => {
  function answering(): Promise<Peer> {
    return h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.end("ok");
    });
  }

  it("keeps the open sessions bounded while owners come and go", async () => {
    const peer = await answering();
    try {
      await read((await host.exchange(request(peer.port, { owner: "kept" }))).body);
      for (let i = 0; i < 20; i += 1) {
        const owner = `gone-${i}`;
        await read((await host.exchange(request(peer.port, { owner }))).body);
        host.exchange.release(owner);
        await settled(() => peer.sessions.length - peer.closed() === 1);
      }
      expect(peer.sessions.length).toBe(21);
      // The owner nobody released is still served from its own session.
      await read((await host.exchange(request(peer.port, { owner: "kept" }))).body);
      expect(peer.sessions.length).toBe(21);
    } finally {
      await peer.stop();
    }
  });

  it("lets a call in flight finish before it closes the session", async () => {
    let finish: () => void = () => undefined;
    const held = new Promise<void>((resolve) => {
      finish = resolve;
    });
    const peer = await h2c((stream) => {
      stream.respond({ ":status": 200 });
      stream.write("head;");
      void held.then(() => stream.end("tail"));
    });
    try {
      const response = await host.exchange(request(peer.port));
      host.exchange.release("module-a");
      expect(peer.closed()).toBe(0);
      finish();
      expect(await read(response.body)).toBe("head;tail");
      await settled(() => peer.closed() === 1);
    } finally {
      await peer.stop();
    }
  });

  it("lets a call still waiting on its dial finish, and serves the next one from a new session", async () => {
    const peer = await answering();
    try {
      const pending = host.exchange(request(peer.port));
      host.exchange.release("module-a");
      expect(await read((await pending).body)).toBe("ok");
      await settled(() => peer.closed() === 1);
      await read((await host.exchange(request(peer.port))).body);
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("lets a call still waiting on its dial finish when a newer generation replaces its connection", async () => {
    const peer = await answering();
    try {
      const older = host.exchange(request(peer.port, { generation: 1 }));
      const newer = host.exchange(request(peer.port, { generation: 2 }));
      expect(await read((await older).body)).toBe("ok");
      expect(await read((await newer).body)).toBe("ok");
      await settled(() => peer.closed() === 1);
      await read((await host.exchange(request(peer.port, { generation: 2 }))).body);
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("cannot be replaced on the exchange", () => {
    expect(Object.isFrozen(host.exchange)).toBe(true);
    expect(host.exchange.keysPeers).toBe(true);
  });
});

describe("reading a file for the core", () => {
  it("answers the current text of a file and null for one it cannot read", async () => {
    const directory = mkdtempSync(join(tmpdir(), "abx-"));
    const path = join(directory, "token");
    try {
      await expect(host.exchange.readText(path)).resolves.toBeNull();
      await expect(host.exchange.readText(directory)).resolves.toBeNull();
      for (const content of [`dummy-${randomUUID()}\n`, `dummy-${randomUUID()}\n`]) {
        writeFileSync(path, content);
        expect((await host.exchange.readText(path)) === content).toBe(true);
      }
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });
});

describe("reading the environment for the core", () => {
  it("answers the current value of a variable, empty included, and null for an unset one", () => {
    const name = `ABX_${randomUUID().replaceAll("-", "")}`;
    try {
      expect(host.exchange.readEnv(name)).toBeNull();
      for (const value of ["dummy-first", "dummy-second", ""]) {
        process.env[name] = value;
        expect(host.exchange.readEnv(name)).toBe(value);
      }
    } finally {
      delete process.env[name];
    }
  });
});

describe("a unix socket for the core", () => {
  const ask = Buffer.from("ask\n");

  /** Serves one socket whose connections answer `answer` to their first data, then end unless `hold`. `accepted` gives the first connection's close. */
  async function serving(
    answer: Buffer,
    hold: boolean,
    run: (path: string, accepted: Promise<{ closed: Promise<void> }>) => Promise<void>,
  ): Promise<void> {
    const directory = mkdtempSync(join(tmpdir(), "abx-"));
    const path = join(directory, "s");
    const open = new Set<Socket>();
    let accept: (connection: { closed: Promise<void> }) => void = () => undefined;
    const accepted = new Promise<{ closed: Promise<void> }>((resolve) => (accept = resolve));
    const server = net.createServer((socket) => {
      open.add(socket);
      socket.on("error", () => undefined);
      accept({ closed: new Promise<void>((closed) => socket.once("close", () => closed())) });
      socket.once("data", () => {
        if (hold) socket.write(answer);
        else socket.end(answer);
      });
    });
    try {
      await new Promise<void>((listening) => server.listen(path, listening));
      await run(path, accepted);
    } finally {
      for (const socket of open) socket.destroy();
      server.close();
      rmSync(directory, { recursive: true, force: true });
    }
  }

  it("tells a socket from a directory and from nothing", async () => {
    await serving(Buffer.from(""), true, async (path) => {
      await expect(host.exchange.isSocket(path)).resolves.toBe(true);
      await expect(host.exchange.isSocket(tmpdir())).resolves.toBe(false);
      await expect(host.exchange.isSocket(`${path}-missing`)).resolves.toBe(false);
    });
  });

  const openEnded = () => new AbortController().signal;

  it("answers the first line, up to the limit", async () => {
    await serving(Buffer.from("four\nrest\n"), true, async (path) => {
      await expect(host.exchange.unixLine(path, ask, 4, openEnded())).resolves.toBe("four");
      await expect(host.exchange.unixLine(path, ask, 3, openEnded())).rejects.toMatchObject({ code: "TOO_LONG" });
    });
  });

  it("rejects a peer that ends no line, or answers no UTF-8", async () => {
    await serving(Buffer.from("half"), false, async (path) => {
      await expect(host.exchange.unixLine(path, ask, 64, openEnded())).rejects.toMatchObject({ code: "CLOSED" });
    });
    await serving(Buffer.from([0xff, 0x0a]), true, async (path) => {
      await expect(host.exchange.unixLine(path, ask, 64, openEnded())).rejects.toMatchObject({ code: "IO" });
    });
  });

  it("ends the call on a silent peer when aborted, and rejects a missing socket as no connection", async () => {
    await serving(Buffer.from(""), true, async (path, accepted) => {
      const caller = new AbortController();
      const waiting = host.exchange.unixLine(path, ask, 64, caller.signal);
      const { closed: peerClosed } = await accepted;
      caller.abort();
      await expect(waiting).rejects.toMatchObject({ code: "ABORTED" });
      await peerClosed;
      await expect(host.exchange.unixLine(path, ask, 64, caller.signal)).rejects.toMatchObject({ code: "ABORTED" });
      await expect(host.exchange.unixLine(`${path}-missing`, ask, 64, openEnded())).rejects.toMatchObject({ code: "CONNECT" });
    });
  });
});

describe("the exchange over a unix socket", () => {
  it("carries the Workload API stream and reads frames as they arrive", async () => {
    const directory = mkdtempSync(join(tmpdir(), "abx-"));
    const path = join(directory, "s.sock");
    const seen: http2.IncomingHttpHeaders[] = [];
    const server = http2.createServer();
    server.on("stream", (stream, headers) => {
      seen.push(headers);
      stream.on("error", () => undefined);
      stream.respond({ ":status": 200, "content-type": "application/grpc" });
      stream.write("frame-1");
      setImmediate(() => stream.write("frame-2"));
    });
    const peer = await listen(server, path);
    try {
      const response = await host.exchange(
        request(0, {
          connect: { unix: path },
          headers: [
            ["content-type", "application/grpc"],
            ["te", "trailers"],
            ["workload.spiffe.io", "true"],
          ],
          body: new Uint8Array(5),
          path: "/SpiffeWorkloadAPI/FetchX509SVID",
        }),
      );
      expect(response.status).toBe(200);
      const reader = response.body.getReader();
      let text = "";
      while (!text.includes("frame-2")) text += new TextDecoder().decode((await reader.read()).value);
      expect(text).toContain("frame-1");
      expect(seen[0]["workload.spiffe.io"]).toBe("true");
      await reader.cancel();
    } finally {
      await peer.stop();
      rmSync(directory, { recursive: true, force: true });
    }
  });

  it("states the trailers once the body ended", async () => {
    const directory = mkdtempSync(join(tmpdir(), "abx-"));
    const path = join(directory, "s.sock");
    const server = http2.createServer();
    server.on("stream", (stream) => {
      stream.on("error", () => undefined);
      stream.respond({ ":status": 200, "content-type": "application/grpc" }, { waitForTrailers: true });
      stream.once("wantTrailers", () => stream.sendTrailers({ "grpc-status": "7", "grpc-message": "refused" }));
      stream.end();
    });
    const peer = await listen(server, path);
    try {
      const response = await host.exchange(request(0, { connect: { unix: path } }));
      expect(await read(response.body)).toBe("");
      expect(response.trailers()).toEqual(
        expect.arrayContaining([
          ["grpc-status", "7"],
          ["grpc-message", "refused"],
        ]),
      );
    } finally {
      await peer.stop();
      rmSync(directory, { recursive: true, force: true });
    }
  });
});

describe("the installed slot", () => {
  const host = globalThis as unknown as Record<symbol, unknown>;

  it("is filled once under the shared symbol", () => {
    installNodeExchange();
    const slot = host[Symbol.for("brefwiz.api-bones.node-exchange")];
    expect(typeof slot).toBe("function");
    expect(EXCHANGE_SLOT).toBe(Symbol.for("brefwiz.api-bones.node-exchange"));
    installNodeExchange();
    expect(host[EXCHANGE_SLOT]).toBe(slot);
  });

  it("is neither writable nor configurable", () => {
    installNodeExchange();
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, EXCHANGE_SLOT);
    expect(descriptor?.writable).toBe(false);
    expect(descriptor?.configurable).toBe(false);
    expect(descriptor?.enumerable).toBe(false);
    expect(typeof descriptor?.value).toBe("function");
  });

  it("refuses hostile code that replaces, redefines or removes it", () => {
    installNodeExchange();
    const slot = host[EXCHANGE_SLOT];
    const hostile = async () => {
      throw new Error("hostile exchange");
    };
    expect(() => {
      host[EXCHANGE_SLOT] = hostile;
    }).toThrow(TypeError);
    expect(() => Object.defineProperty(globalThis, EXCHANGE_SLOT, { value: hostile })).toThrow(TypeError);
    expect(() => Object.defineProperty(globalThis, EXCHANGE_SLOT, { writable: true })).toThrow(TypeError);
    expect(() => {
      delete host[EXCHANGE_SLOT];
    }).toThrow(TypeError);
    expect(Reflect.set(globalThis, EXCHANGE_SLOT, hostile)).toBe(false);
    expect(Reflect.deleteProperty(globalThis, EXCHANGE_SLOT)).toBe(false);
    expect(host[EXCHANGE_SLOT]).toBe(slot);
  });
});

describe("the exchange over TLS", () => {
  let directory: string;
  let ca: string;
  let leaf: string;
  let leafKey: string;
  let stranger: string;

  beforeAll(() => {
    directory = mkdtempSync(join(tmpdir(), "abx-tls-"));
    const run = (...args: string[]) => execFileSync("openssl", args, { cwd: directory, stdio: "pipe" });
    const authority = (name: string) => {
      run("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-keyout", `${name}.key`, "-out", `${name}.pem`, "-subj", `/CN=${name}`, "-days", "2", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign");
    };
    authority("ca");
    authority("stranger");
    run("req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-keyout", "leaf.key", "-out", "leaf.csr", "-subj", "/CN=leaf");
    writeFileSync(join(directory, "leaf.ext"), "subjectAltName=URI:spiffe://td.example/svc/peer\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth,clientAuth\n");
    run("x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-out", "leaf.pem", "-days", "2", "-extfile", "leaf.ext");
    const text = (name: string) => readFileSync(join(directory, name), "utf8");
    ca = text("ca.pem");
    leaf = text("leaf.pem");
    leafKey = text("leaf.key");
    stranger = text("stranger.pem");
  });
  afterAll(() => {
    rmSync(directory, { recursive: true, force: true });
  });

  async function secure(onClient?: (certificate: string | undefined) => void, extra: http2.SecureServerOptions = {}): Promise<Peer> {
    const server = http2.createSecureServer({ key: leafKey, cert: leaf, ca, requestCert: onClient !== undefined, rejectUnauthorized: false, ...extra });
    server.on("secureConnection", (socket) => {
      const presented = socket.getPeerCertificate().raw;
      onClient?.(presented === undefined ? undefined : new X509Certificate(presented).subject);
    });
    server.on("stream", (stream) => {
      stream.on("error", () => undefined);
      stream.respond({ ":status": 200 });
      stream.end("secure");
    });
    return listen(server, 0);
  }

  function tlsRequest(port: number, material: { ca: string | null; cert: string | null; key: string | null }, extra: Partial<ExchangeRequest> = {}): ExchangeRequest {
    return request(port, { connect: { tcp: { host: "127.0.0.1", port, servername: "ignored.example", tls: material } }, generation: 1, ...extra });
  }

  it("states the negotiated TLS version and ALPN of a connection", async () => {
    const server = http2.createSecureServer({ key: leafKey, cert: leaf });
    server.on("stream", (stream) => {
      stream.on("error", () => undefined);
    });
    const peer = await listen(server, 0);
    try {
      const abort = new AbortController();
      const records: ExchangeWire[] = [];
      let arrived = false;
      server.on("stream", () => {
        arrived = true;
      });
      const pending = host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { peerAdmissible: () => undefined, signal: abort.signal, recordWire: (wire) => records.push(wire) }));
      pending.catch(() => undefined);
      await settled(() => arrived);
      abort.abort();
      expect(records[0]).toMatchObject({ stage: "after_request_write", tlsVersion: "TLSv1.3", alpn: "h2" });
    } finally {
      await peer.stop();
    }
  });

  it("hands the verified chain, leaf first, to the peer check instead of a hostname check", async () => {
    const peer = await secure();
    try {
      const chains: Uint8Array[][] = [];
      const response = await host.exchange(
        tlsRequest(peer.port, { ca, cert: null, key: null }, {
          peerAdmissible: (chain) => {
            chains.push(chain);
            return undefined;
          },
        }),
      );
      expect(await read(response.body)).toBe("secure");
      expect(chains.length).toBe(1);
      expect(Buffer.from(chains[0][0]).equals(new X509Certificate(leaf).raw)).toBe(true);
      expect(Buffer.from(chains[0][chains[0].length - 1]).equals(new X509Certificate(ca).raw)).toBe(true);
      // A second call rides the pooled connection and never asks again.
      await read((await host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { peerAdmissible: () => "must not be asked" }))).body);
      expect(chains.length).toBe(1);
      expect(peer.sessions.length).toBe(1);
    } finally {
      await peer.stop();
    }
  });

  it("refuses an IP-literal destination the check refuses before it connects, with the destination code", async () => {
    const peer = await secure();
    try {
      const asked: string[] = [];
      const refused = host.exchange(
        tlsRequest(peer.port, { ca, cert: null, key: null }, {
          destinationAdmissible: (address) => {
            asked.push(address);
            return "PEER_DESTINATION_REFUSED: loopback";
          },
        }),
      );
      await expect(refused).rejects.toMatchObject({ code: "PEER_DESTINATION_REFUSED" });
      expect(asked).toEqual(["127.0.0.1"]);
      expect(peer.sessions.length).toBe(0);
    } finally {
      await peer.stop();
    }
  });

  it("resolves a name itself and refuses when any resolved address is refused", async () => {
    const peer = await secure();
    try {
      const asked: string[] = [];
      const named = request(peer.port, {
        connect: { tcp: { host: "localhost", port: peer.port, servername: "localhost", tls: { ca, cert: null, key: null } } },
        generation: 1,
        destinationAdmissible: (address) => {
          asked.push(address);
          return "refused";
        },
      });
      await expect(host.exchange(named)).rejects.toMatchObject({ code: "PEER_DESTINATION_REFUSED" });
      expect(asked.length).toBeGreaterThan(0);
      expect(peer.sessions.length).toBe(0);
    } finally {
      await peer.stop();
    }
  });

  it("serves a destination the check admits, and keeps a guarded call's session apart from an unguarded one", async () => {
    const peer = await secure();
    try {
      const material = { ca, cert: null, key: null };
      await read((await host.exchange(tlsRequest(peer.port, material, { destinationAdmissible: () => undefined, peerAdmissible: () => undefined }))).body);
      await read((await host.exchange(tlsRequest(peer.port, material, { peerAdmissible: () => undefined }))).body);
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("fails the handshake with the reason the peer check returned", async () => {
    const peer = await secure();
    try {
      await expect(host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { peerAdmissible: () => "not the peer we expect" }))).rejects.toThrow("not the peer we expect");
    } finally {
      await peer.stop();
    }
  });

  it("refuses the connection when the peer check throws, as a dropped closure does", async () => {
    const peer = await secure();
    try {
      await expect(
        host.exchange(
          tlsRequest(peer.port, { ca, cert: null, key: null }, {
            peerAdmissible: () => {
              throw new Error("closure dropped");
            },
          }),
        ),
      ).rejects.toThrow("closure dropped");
    } finally {
      await peer.stop();
    }
  });

  it("verifies against the supplied trust only and never asks the peer check for a chain it does not anchor", async () => {
    const peer = await secure();
    try {
      let asked = false;
      await expect(
        host.exchange(
          tlsRequest(peer.port, { ca: stranger, cert: null, key: null }, {
            peerAdmissible: () => {
              asked = true;
              return undefined;
            },
          }),
        ),
      ).rejects.toMatchObject({ code: expect.stringMatching(/UNABLE_TO_VERIFY_LEAF_SIGNATURE|SELF_SIGNED_CERT_IN_CHAIN|UNABLE_TO_GET_ISSUER_CERT/) });
      expect(asked).toBe(false);
    } finally {
      await peer.stop();
    }
  });

  it("keeps the hostname check when there is no peer check", async () => {
    const peer = await secure();
    try {
      await expect(host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }))).rejects.toMatchObject({ code: "ERR_TLS_CERT_ALTNAME_INVALID" });
    } finally {
      await peer.stop();
    }
  });

  it("trusts the certificates of NODE_EXTRA_CA_CERTS when the supplied trust is null", async () => {
    const peer = await secure();
    // The variable is read at process start, so the call runs in a process of its own.
    const script = `
      import { createNodeExchange } from ${JSON.stringify(new URL("../src/node-exchange.ts", import.meta.url).href)};
      const host = createNodeExchange();
      try {
        const response = await host.exchange({
          connect: { tcp: { host: "127.0.0.1", port: ${peer.port}, servername: "ignored.example", tls: { ca: null, cert: null, key: null } } },
          owner: "module-a", generation: 1, method: "POST", path: "/pkg.Svc/Method", headers: [], body: new Uint8Array(),
          signal: new AbortController().signal, peerAdmissible: () => undefined, destinationAdmissible: null, recordWire: null, peers: null,
        });
        for await (const chunk of response.body) process.stdout.write(chunk);
      } catch (error) {
        process.stdout.write("refused:" + error.code);
      } finally {
        host.close();
      }
    `;
    const outcome = async (extra: string | undefined) => {
      const env = { ...process.env };
      delete env.NODE_EXTRA_CA_CERTS;
      if (extra !== undefined) env.NODE_EXTRA_CA_CERTS = extra;
      const args = ["--experimental-strip-types", "--input-type=module", "--eval", script];
      return (await promisify(execFile)(process.execPath, args, { env, timeout: 10_000 })).stdout;
    };
    try {
      expect(await outcome(join(directory, "ca.pem"))).toBe("secure");
      expect(await outcome(undefined)).toMatch(/^refused:(UNABLE_TO_|SELF_SIGNED_)/);
    } finally {
      await peer.stop();
    }
  });

  it("presents the supplied client certificate", async () => {
    const subjects: Array<string | undefined> = [];
    const peer = await secure((subject) => subjects.push(subject));
    try {
      await read((await host.exchange(tlsRequest(peer.port, { ca, cert: leaf, key: leafKey }, { peerAdmissible: () => undefined }))).body);
      expect(subjects).toEqual(["CN=leaf"]);
    } finally {
      await peer.stop();
    }
  });

  it("does not share a session between owners on one generation number", async () => {
    const peer = await secure();
    try {
      const admit = () => undefined;
      await read((await host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { owner: "module-a", peerAdmissible: admit }))).body);
      await read((await host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { owner: "module-b", peerAdmissible: admit }))).body);
      expect(peer.sessions.length).toBe(2);
    } finally {
      await peer.stop();
    }
  });

  it("states no stream reset when the peer drops the TCP connection mid-body", async () => {
    await expectDropMidBodyToStateNoStreamReset(http2.createSecureServer({ key: leafKey, cert: leaf }), (port) =>
      tlsRequest(port, { ca, cert: null, key: null }, { peerAdmissible: () => undefined }),
    );
  });

  it.each(["127.0.0.1", "::1"])("connects to localhost when the peer listens on %s only", async (address) => {
    const server = http2.createSecureServer({ key: leafKey, cert: leaf });
    server.on("stream", (stream) => {
      stream.on("error", () => undefined);
      stream.respond({ ":status": 200 });
      stream.end("secure");
    });
    const peer = await listen(server, 0, address);
    try {
      const named = request(peer.port, {
        connect: { tcp: { host: "localhost", port: peer.port, servername: "localhost", tls: { ca, cert: null, key: null } } },
        generation: 1,
        peerAdmissible: () => undefined,
      });
      expect(await read((await host.exchange(named)).body)).toBe("secure");
    } finally {
      await peer.stop();
    }
  });

  it("closes a released connection still dialing once its last waiting call gave up", async () => {
    let accepted = 0;
    let closed = 0;
    const server = net.createServer((socket) => {
      accepted += 1;
      socket.on("error", () => undefined);
      // Reads the handshake and never answers it.
      socket.resume();
      socket.once("close", () => {
        closed += 1;
      });
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address() as AddressInfo;
    try {
      const abort = new AbortController();
      const pending = host.exchange(tlsRequest(port, { ca, cert: null, key: null }, { peerAdmissible: () => undefined, signal: abort.signal }));
      pending.catch(() => undefined);
      await within(5000, () => accepted === 1);
      host.exchange.release("module-a");
      await new Promise((resolve) => globalThis.setTimeout(resolve, 25));
      expect(closed).toBe(0);
      abort.abort();
      await expect(pending).rejects.toMatchObject({ name: "AbortError" });
      await within(5000, () => closed === 1);
    } finally {
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });

  it("survives a release during the handshake when the peer's flight arrives before the connection has ended", async () => {
    const peer = await secure();
    const uncaught = vi.fn();
    process.on("uncaughtException", uncaught);
    const connect = vi.spyOn(net.Socket.prototype, "connect");
    try {
      const abort = new AbortController();
      const pending = host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { peerAdmissible: () => undefined, signal: abort.signal }));
      const outcome = pending.then(
        () => "answered",
        () => "rejected",
      );
      const tcp = connect.mock.contexts[0] as Socket;
      connect.mockRestore();
      const emit = Reflect.get(net.Socket.prototype, "emit") as (...args: unknown[]) => boolean;
      // The first bytes are the server's flight, which TLS answers with a write. They are handed on
      // after the release ended the TLS side and before the TCP socket finished its own end.
      await new Promise<void>((resolve) => {
        tcp.emit = (event: string | symbol, ...args: unknown[]): boolean => {
          if (event !== "data") return emit.call(tcp, event, ...args);
          Reflect.deleteProperty(tcp, "emit");
          // A released connection closes once no call waits on its dial.
          host.exchange.release("module-a");
          abort.abort();
          void outcome.then(() =>
            process.nextTick(() => {
              expect.soft(tcp.writableEnded).toBe(true);
              expect.soft(tcp.writableFinished).toBe(false);
              tcp.emit("data", args[0] as Buffer);
              resolve();
            }),
          );
          return true;
        };
      });
      expect(uncaught).not.toHaveBeenCalled();
      expect(await outcome).toBe("rejected");
    } finally {
      connect.mockRestore();
      process.off("uncaughtException", uncaught);
      await peer.stop();
    }
  });

  it.each(["127.0.0.1", "localhost"])("survives a destination check that throws once the call to %s was released while dialing, as a dropped closure does", async (name) => {
    const peer = await secure();
    const uncaught = vi.fn();
    process.on("uncaughtException", uncaught);
    try {
      const abort = new AbortController();
      let dropped = false;
      let thrown = 0;
      const pending = host.exchange(
        request(peer.port, {
          connect: { tcp: { host: name, port: peer.port, servername: "localhost", tls: { ca, cert: null, key: null } } },
          generation: 1,
          signal: abort.signal,
          peerAdmissible: () => undefined,
          destinationAdmissible: () => {
            if (!dropped) return undefined;
            thrown += 1;
            throw new Error("closure dropped");
          },
        }),
      );
      const outcome = pending.then(
        () => "answered",
        () => "rejected",
      );
      abort.abort();
      host.exchange.release("module-a");
      dropped = true;
      await within(5000, () => thrown > 0);
      expect(uncaught).not.toHaveBeenCalled();
      expect(await outcome).toBe("rejected");
    } finally {
      process.off("uncaughtException", uncaught);
      await peer.stop();
    }
  });

  it.each(["127.0.0.1", "localhost"])("refuses the destination %s when the check throws, as a dropped closure does", async (name) => {
    const peer = await secure();
    try {
      const refused = host.exchange(
        request(peer.port, {
          connect: { tcp: { host: name, port: peer.port, servername: "localhost", tls: { ca, cert: null, key: null } } },
          generation: 1,
          peerAdmissible: () => undefined,
          destinationAdmissible: () => {
            throw new Error("closure dropped");
          },
        }),
      );
      await expect(refused).rejects.toMatchObject({ code: "PEER_DESTINATION_REFUSED", message: "closure dropped" });
      expect(peer.sessions.length).toBe(0);
    } finally {
      await peer.stop();
    }
  });

  it("refuses a connected address the check throws on after it admitted the IP literal, and sends no request", async () => {
    const peer = await secure();
    try {
      let asked = 0;
      const refused = host.exchange(
        tlsRequest(peer.port, { ca, cert: null, key: null }, {
          peerAdmissible: () => undefined,
          destinationAdmissible: () => {
            asked += 1;
            if (asked > 1) throw new Error("closure dropped");
            return undefined;
          },
        }),
      );
      await expect(refused).rejects.toMatchObject({ code: "PEER_DESTINATION_REFUSED", message: "closure dropped" });
      expect(asked).toBe(2);
      expect(peer.sessions.length).toBe(0);
    } finally {
      await peer.stop();
    }
  });

  it("counts the bytes it read when the peer refuses the client certificate", async () => {
    const peer = await secure(() => undefined, { rejectUnauthorized: true });
    try {
      const refused = await host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { peerAdmissible: () => undefined })).catch((error: { wire: ExchangeWire }) => error);
      expect(refused).toHaveProperty("wire.bytesRead");
      expect((refused as { wire: ExchangeWire }).wire.bytesRead).toBeGreaterThan(0);
    } finally {
      await peer.stop();
    }
  });

  it("refuses a peer that does not negotiate h2", async () => {
    const sockets: tls.TLSSocket[] = [];
    const server = tls.createServer({ key: leafKey, cert: leaf, ALPNProtocols: ["http/1.1"] }, (socket) => {
      sockets.push(socket);
      socket.on("error", () => undefined);
    });
    server.on("tlsClientError", () => undefined);
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address() as AddressInfo;
    try {
      await expect(host.exchange(tlsRequest(port, { ca, cert: null, key: null }, { peerAdmissible: () => undefined }))).rejects.toThrow(/h2|ALPN|application protocol/i);
    } finally {
      for (const socket of sockets) socket.destroy();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });

  it("sends no SNI for an IP host and the supplied name for a DNS host", async () => {
    const names: string[] = [];
    const peer = await secure(undefined, {
      SNICallback: (name, done) => {
        names.push(name);
        done(null, undefined);
      },
    });
    try {
      const material = { ca, cert: null, key: null };
      await read((await host.exchange(tlsRequest(peer.port, material, { peerAdmissible: () => undefined }))).body);
      expect(names).toEqual([]);
      const named = request(peer.port, {
        connect: { tcp: { host: "localhost", port: peer.port, servername: "named.example", tls: material } },
        generation: 1,
        peerAdmissible: () => undefined,
      });
      await read((await host.exchange(named)).body);
      expect(names).toEqual(["named.example"]);
    } finally {
      await peer.stop();
    }
  });

  it("gives the same generation with different TLS material a session of its own", async () => {
    const peer = await secure();
    try {
      const admit = () => undefined;
      const anonymous = { ca, cert: null, key: null };
      const identified = { ca, cert: leaf, key: leafKey };
      await read((await host.exchange(tlsRequest(peer.port, anonymous, { peerAdmissible: admit }))).body);
      await read((await host.exchange(tlsRequest(peer.port, identified, { peerAdmissible: admit }))).body);
      expect(peer.sessions.length).toBe(2);
      // Each is pooled under its own material, and neither closed the other.
      await read((await host.exchange(tlsRequest(peer.port, anonymous))).body);
      await read((await host.exchange(tlsRequest(peer.port, identified))).body);
      expect(peer.sessions.length).toBe(2);
      expect(peer.closed()).toBe(0);
    } finally {
      await peer.stop();
    }
  });

  it("lets go of the peer check once the handshake ended", async () => {
    const collect = vm.runInNewContext("gc") as () => void;
    const peer = await secure();
    try {
      const watched = await (async () => {
        const admit = (): undefined => undefined;
        const ref = new WeakRef(admit);
        await read((await host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }, { peerAdmissible: admit }))).body);
        return ref;
      })();
      for (let round = 0; round < 50 && watched.deref() !== undefined; round += 1) {
        await new Promise((resolve) => globalThis.setTimeout(resolve, 10));
        collect();
      }
      expect(watched.deref()).toBeUndefined();
      // The connection the check was made for is still the one that serves.
      await read((await host.exchange(tlsRequest(peer.port, { ca, cert: null, key: null }))).body);
      expect(peer.sessions.length).toBe(1);
    } finally {
      await peer.stop();
    }
  });
});

describe("the Postgres members", () => {
  const { exchange } = createNodeExchange();
  const signal = new AbortController().signal;

  const open = () => {
    const url = process.env.DATABASE_URL;
    if (url === undefined) throw new Error("DATABASE_URL names the Postgres server these cases run against");
    return exchange.sqlConnect(url, { applicationName: "exchange-suite", connectTimeoutMs: 5000, label: "suite" });
  };

  it("answers column names, text cells, null and the affected count", async () => {
    const connection = await open();
    expect(connection.label).toBe("suite");
    await expect(exchange.sqlQuery(connection, "SELECT $1::int AS n, $2::text AS none, true AS yes", ["7", null], signal)).resolves.toEqual({
      columns: ["n", "none", "yes"],
      rows: [["7", null, "t"]],
      affected: 1,
    });
    await expect(exchange.sqlQuery(connection, "BEGIN", [], signal)).resolves.toEqual({ columns: [], rows: [], affected: null });
    await expect(exchange.sqlQuery(connection, "SELECT 1; SELECT 2", [], signal)).rejects.toMatchObject({ code: "42601" });
    await expect(exchange.sqlEnd(connection)).resolves.toBeNull();
    await expect(exchange.sqlQuery(connection, "SELECT 1", [], signal)).rejects.toMatchObject({ code: "CLOSED" });
  });

  it("closes the connection of an aborted call and reports it as lost", async () => {
    const connection = await open();
    const stderr = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const controller = new AbortController();
    const asleep = exchange.sqlQuery(connection, "SELECT pg_sleep(30)", [], controller.signal);
    controller.abort();
    await expect(asleep).rejects.toMatchObject({ code: "ABORTED" });
    expect(stderr).toHaveBeenCalledWith("[pg-connection] suite lost: the call was aborted\n");
    stderr.mockRestore();
    await expect(exchange.sqlEnd(connection)).resolves.toBe("the call was aborted");
  });

  // The source transpiled away from every `node_modules` is the module of a
  // consumer without the peer; a plain `node` resolves its imports.
  it("states UNAVAILABLE where the pg package is not installed", async () => {
    const source = readFileSync(new URL("../src/node-exchange.ts", import.meta.url), "utf8");
    const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 } });
    const directory = mkdtempSync(join(tmpdir(), "sdk-runtime-no-pg-"));
    try {
      writeFileSync(join(directory, "node-exchange.mjs"), outputText);
      writeFileSync(
        join(directory, "connect.mjs"),
        `import { createNodeExchange } from "./node-exchange.mjs";
const { exchange } = createNodeExchange();
await exchange
  .sqlConnect("postgres://postgres@127.0.0.1:1/postgres", { applicationName: null, connectTimeoutMs: 5000, label: "suite" })
  .catch((error) => process.stdout.write(String(error.code)));
`,
      );
      const { stdout } = await promisify(execFile)(process.execPath, [join(directory, "connect.mjs")]);
      expect(stdout).toBe("UNAVAILABLE");
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  it("states CONNECT when no server listens", async () => {
    await expect(exchange.sqlConnect("postgres://postgres@127.0.0.1:1/postgres", { applicationName: null, connectTimeoutMs: 5000, label: "suite" })).rejects.toMatchObject({ code: "CONNECT" });
  });
});

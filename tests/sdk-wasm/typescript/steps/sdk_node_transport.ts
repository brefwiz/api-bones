// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-wasm/features/sdk_node_transport.feature`.
 *
 * Every peer here is a real `node:http` or `node:http2` server and every call
 * goes through the generated wrapper of the test service, which runs the wasm
 * core over the host's `fetch` or its Node host exchange.
 */

import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createPrivateKey, randomUUID, X509Certificate } from "node:crypto";
import dns from "node:dns";
import { lstatSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import * as http from "node:http";
import * as http2 from "node:http2";
import * as tls from "node:tls";
import { connect, createServer, type AddressInfo, type Socket } from "node:net";
import { hostname, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { setTimeout as delay } from "node:timers/promises";

import { After, Given, Then, When } from "@cucumber/cucumber";
import { cookieJar } from "@brefwiz/api-bones-sdk-runtime";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";
import { getGlobalDispatcher, ProxyAgent, setGlobalDispatcher, type Dispatcher } from "undici";

import { intermediate, leaf, newAuthority } from "../../../sdk-call/typescript/steps/peer_certificates.ts";
import type { Settled } from "../../../sdk-call/typescript/steps/lane_support.ts";
import { routableAddress } from "../../../sdk-call/typescript/steps/routable_address.ts";
import { defineHostGlobal, restoreHost, withdrawRandomValues } from "./host_globals.ts";
import { settle } from "./sdk_call.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

const PLATFORM_SOCKET = "/var/run/brefwiz/workload-api/default/socket/agent.sock";
const PLATFORM_TOKEN = "/var/run/brefwiz/workload-api/default/token/token";

/** What the scenario changed in the process and must give back. */
const scenario = {
  /** Whether the scenario put the file now at the platform socket path. */
  placedSocket: false,
  /** The token the scenario wrote at the platform token path. */
  token: undefined as string | undefined,
  /** The token header of each request the agent at the platform socket got. */
  agentTokens: [] as (string | string[] | undefined)[],
  servers: [] as (http2.Http2Server | http2.Http2SecureServer)[],
  sessions: [] as http2.ServerHttp2Session[],
  directory: undefined as string | undefined,
  /** Calls the peers saw: the RST_STREAM code of each stream, and whether a response ended. */
  streams: [] as { code: number | undefined; closed: boolean; ended?: boolean }[],
  port: 0,
  connections: 0,
  clientCertificates: [] as (string | undefined)[],
  /** Node's default roots as they were before a Given added a peer's certificate. */
  roots: undefined as string[] | undefined,
  plain: [] as http.Server[],
  requests: 0,
  /** Gives `crypto` back to a host that lost its randomness mid-call. */
  restoreRandom: undefined as (() => void) | undefined,
  /** What kept the process alive before the SDK made its call. */
  baseline: undefined as string[] | undefined,
};

After({ tags: "@node-transport" }, async function (this: SdkCallWorld) {
  if (scenario.placedSocket) rmSync(PLATFORM_SOCKET, { force: true });
  scenario.placedSocket = false;
  if (scenario.token !== undefined) rmSync(PLATFORM_TOKEN, { force: true });
  scenario.token = undefined;
  scenario.agentTokens = [];
  scenario.restoreRandom?.();
  scenario.restoreRandom = undefined;
  restoreHost();
  for (const server of scenario.plain.splice(0)) {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
  scenario.requests = 0;
  scenario.baseline = undefined;
  for (const session of scenario.sessions.splice(0)) session.destroy();
  for (const server of scenario.servers.splice(0)) {
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
  if (scenario.directory !== undefined) rmSync(scenario.directory, { recursive: true, force: true });
  scenario.directory = undefined;
  scenario.streams = [];
  scenario.connections = 0;
  scenario.port = 0;
  scenario.clientCertificates = [];
  if (scenario.roots !== undefined) {
    (tls as unknown as { setDefaultCACertificates(roots: string[]): void }).setDefaultCACertificates(scenario.roots);
    scenario.roots = undefined;
  }
});

/** Refuses to run over a socket this process did not put there. */
function assertNoWorkloadApi(): void {
  assert.equal(lstatSync(PLATFORM_SOCKET, { throwIfNoEntry: false }), undefined, `a real Workload API is present at ${PLATFORM_SOCKET}`);
}

/** Refuses to run over a token this process did not put there. */
function assertNoWorkloadToken(): void {
  assert.ok(lstatSync(PLATFORM_TOKEN, { throwIfNoEntry: false }) === undefined, `a real workload token is present at ${PLATFORM_TOKEN}`);
}

async function listen(server: http2.Http2Server | http2.Http2SecureServer, host = "127.0.0.1"): Promise<number> {
  scenario.servers.push(server);
  server.on("session", (session) => {
    scenario.sessions.push(session);
    session.on("error", () => undefined);
  });
  await new Promise<void>((resolve) => server.listen(0, host, resolve));
  return (server.address() as AddressInfo).port;
}

/** A plaintext HTTP/1.1 peer; resolves to its port. */
async function httpPeer(onRequest: http.RequestListener, configure?: (server: http.Server) => void): Promise<number> {
  const server = http.createServer(onRequest);
  configure?.(server);
  scenario.plain.push(server);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return (server.address() as AddressInfo).port;
}

Given("the SDK is opened at {string}", async function (this: SdkCallWorld, baseUrl: string) {
  this.opened = await apiBonesSdk(this.session(), { baseUrl, defaultPageSize: this.defaultPageSize });
});

/** A port bound and released, so that a dial to it is refused; `127.0.0.1` is no name of the fleet. */
Given("the SDK is opened at a public https address nothing listens on", async function (this: SdkCallWorld) {
  const server = createServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  await new Promise<void>((resolve) => server.close(() => resolve()));
  this.opened = await apiBonesSdk(this.session(), { baseUrl: `https://127.0.0.1:${port}`, defaultPageSize: this.defaultPageSize });
});

Given("there is no Workload API at the platform socket", function () {
  assertNoWorkloadApi();
});

/** A file at the path that accepts no connection; writing it takes a root test runner. */
Given("nothing listens on the platform Workload API socket", function () {
  assertNoWorkloadApi();
  mkdirSync(dirname(PLATFORM_SOCKET), { recursive: true });
  writeFileSync(PLATFORM_SOCKET, "", { flag: "wx" });
  scenario.placedSocket = true;
});

/** An h2c server on the platform socket; binding it takes a root test runner. */
async function agentAtPlatformSocket(onStream: (stream: http2.ServerHttp2Stream, headers: http2.IncomingHttpHeaders) => void): Promise<void> {
  assertNoWorkloadApi();
  mkdirSync(dirname(PLATFORM_SOCKET), { recursive: true });
  const server = http2.createServer();
  server.on("stream", (stream, headers) => {
    stream.on("error", () => undefined);
    onStream(stream, headers);
  });
  server.on("session", (session) => {
    scenario.sessions.push(session);
    session.on("error", () => undefined);
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(PLATFORM_SOCKET, resolve);
  });
  // Closing the server removes the socket it bound.
  scenario.servers.push(server);
}

Given("an agent at the platform Workload API socket that answers 503", async function () {
  await agentAtPlatformSocket((stream, headers) => {
    scenario.agentTokens.push(headers["x-brefwiz-workload-token"]);
    stream.respond({ ":status": 503 }, { endStream: true });
  });
});

/** A gRPC refusal: `grpc-status` 7 with a percent-encoded message, in the headers of a bodiless answer or in the trailers. */
Given(/^an agent at the platform Workload API socket that refuses the stream in its (headers|trailers)$/, async function (place: string) {
  const refusal = { "grpc-status": "7", "grpc-message": "workload%20not%20registered" };
  const head = { ":status": 200, "content-type": "application/grpc" };
  await agentAtPlatformSocket((stream) => {
    if (place === "headers") {
      stream.respond({ ...head, ...refusal }, { endStream: true });
      return;
    }
    stream.respond(head, { waitForTrailers: true });
    stream.once("wantTrailers", () => stream.sendTrailers(refusal));
    stream.end();
  });
});

Given("the platform projects a workload token", function () {
  assertNoWorkloadToken();
  const token = `dummy-${randomUUID()}`;
  mkdirSync(dirname(PLATFORM_TOKEN), { recursive: true });
  writeFileSync(PLATFORM_TOKEN, `${token}\n`, { flag: "wx" });
  scenario.token = token;
});

Given("the platform projects no workload token", function () {
  assertNoWorkloadToken();
});

// The assertions below compare without printing either side.
Then("the refusal does not state the workload token", function (this: SdkCallWorld) {
  assert.ok(scenario.token !== undefined && this.refusal, "a token was projected and the call was refused");
  const refusal = this.refusal as Error;
  assert.ok(![String(refusal), JSON.stringify(refusal)].some((stated) => stated.includes(scenario.token as string)), "the refusal states the token");
});

Then("the agent was sent the projected workload token", function () {
  assert.ok(scenario.token !== undefined && scenario.agentTokens.length > 0, "the agent was asked");
  assert.ok(scenario.agentTokens.every((sent) => sent === scenario.token), "the agent got another token header");
});

Then("the agent was sent no workload token", function () {
  assert.ok(scenario.agentTokens.length > 0, "the agent was asked");
  assert.ok(scenario.agentTokens.every((sent) => sent === undefined), "the agent got a token header");
});

Given("the host defines the global {string}", function (name: string) {
  defineHostGlobal(name);
});

Given("the host has no api-bones exchange", function () {
  const slot = (globalThis as unknown as Record<symbol, unknown>)[Symbol.for("brefwiz.api-bones.node-exchange")];
  assert.notEqual(typeof slot, "function", "the scenario runs in the bare-host profile, whose process holds no exchange");
});

Given("a public HTTP\\/1.1 peer that answers every request with 404", async function (this: SdkCallWorld) {
  const port = await httpPeer((_request, response) => {
    scenario.requests += 1;
    response.writeHead(404).end();
  });
  this.opened = await apiBonesSdk(this.session(), { baseUrl: `http://127.0.0.1:${port}`, defaultPageSize: this.defaultPageSize });
});

Then("the peer served {int} request(s)", function (count: number) {
  assert.equal(scenario.requests, count);
});

type Refusal = { emitter?: string; connectCode?: string; wire?: unknown };

const refusalOf = (world: SdkCallWorld): Refusal => {
  assert.ok(world.refusal, "the call was refused");
  return world.refusal as Refusal;
};

Then("the call is refused by the emitter {string}", function (this: SdkCallWorld, emitter: string) {
  assert.equal(refusalOf(this).emitter, emitter, `refused with ${String(this.refusal)}`);
});

Then("the call is refused with the Connect code {string}", function (this: SdkCallWorld, code: string) {
  assert.equal(refusalOf(this).connectCode, code, `refused with ${String(this.refusal)}`);
});

Then("the refusal carries no socket facts", function (this: SdkCallWorld) {
  assert.equal(refusalOf(this).wire, undefined, `refused with ${String(this.refusal)}`);
});

// --- a host with no randomness ---

/** The host loses `crypto.getRandomValues` after it opened the SDK; the scenario gives `crypto` back. */
Given("the host loses crypto.getRandomValues", function () {
  scenario.restoreRandom ??= withdrawRandomValues();
});

/**
 * The peer answers `unavailable` to its first request, and the host loses its
 * randomness the moment that request arrives, so a retry of the call would
 * need randomness the host no longer has.
 */
Given("a public peer that answers unavailable once and then the host loses its random source", async function (this: SdkCallWorld) {
  const port = await httpPeer((_request, response) => {
    scenario.requests += 1;
    scenario.restoreRandom ??= withdrawRandomValues();
    response.writeHead(503, { "content-type": "application/json" });
    response.end(JSON.stringify({ code: "unavailable", message: "try again" }));
  });
  this.opened = await apiBonesSdk(this.session(), { baseUrl: `http://127.0.0.1:${port}`, defaultPageSize: this.defaultPageSize });
});

// --- the public net: no client certificate ---

Given("a public https peer that asks every client for a certificate", async function (this: SdkCallWorld) {
  const directory = mkdtempSync(join(tmpdir(), "abx-public-"));
  scenario.directory = directory;
  execFileSync(
    "openssl",
    ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-keyout", "peer.key", "-out", "peer.pem", "-subj", "/CN=peer", "-days", "2", "-addext", "subjectAltName=IP:127.0.0.1"],
    { cwd: directory, stdio: "pipe" },
  );
  const read = (name: string): string => readFileSync(join(directory, name), "utf8");
  const server = http2.createSecureServer({ allowHTTP1: true, key: read("peer.key"), cert: read("peer.pem"), requestCert: true, rejectUnauthorized: false });
  server.on("secureConnection", (socket) => {
    scenario.connections += 1;
    const presented = socket.getPeerCertificate().raw;
    scenario.clientCertificates.push(presented === undefined ? undefined : presented.toString("hex"));
  });
  // The host's fetch speaks HTTP/1.1 to this peer.
  server.on("request", (_request, response) => {
    response.writeHead(404).end();
  });
  const port = await listen(server);
  scenario.port = port;
  // The host's fetch asks for Node's default roots, so the peer's certificate joins them for this scenario.
  const roots = tls as unknown as { getCACertificates(kind: string): string[]; setDefaultCACertificates(roots: string[]): void };
  scenario.roots = roots.getCACertificates("default");
  roots.setDefaultCACertificates([...scenario.roots, read("peer.pem")]);
  this.opened = await apiBonesSdk(this.session(), { baseUrl: `https://127.0.0.1:${port}`, defaultPageSize: this.defaultPageSize });
});

Then("the peer served one connection", function () {
  assert.equal(scenario.connections, 1);
});

Then("the peer saw no client certificate", function () {
  assert.deepEqual(scenario.clientCertificates, [undefined]);
});

// --- CSRF tokens never cross callers ---

/** The `x-csrf-token` header of each request the refusing peer saw, and its origin. */
const csrf = { sent: [] as (string | undefined)[], origin: "" };

After({ tags: "@node-transport" }, function () {
  csrf.sent = [];
  csrf.origin = "";
});

/** Each refusal hands over a token the request did not carry, which a page would keep and replay. */
Given("a public peer that refuses every request and hands it a new CSRF token", async function (this: SdkCallWorld) {
  const port = await httpPeer((request, response) => {
    scenario.requests += 1;
    csrf.sent.push(request.headers["x-csrf-token"] as string | undefined);
    response.writeHead(403, { "content-type": "application/json", "x-csrf-token": `t${csrf.sent.length}` });
    response.end(JSON.stringify({ code: "permission_denied", message: "refused" }));
  });
  csrf.origin = `http://127.0.0.1:${port}`;
  this.opened = await apiBonesSdk(this.session(), { baseUrl: csrf.origin, defaultPageSize: this.defaultPageSize });
});

Given("a first caller's call was refused and handed a CSRF token", async function (this: SdkCallWorld) {
  assert.ok(this.opened, "a Given opened the SDK");
  await assert.rejects(this.opened.widgetsClient.getWidget("w1"));
  assert.deepEqual(csrf.sent, [undefined], "the peer refused the first caller's call");
});

/** Another caller of the same process, with an SDK of its own at the same origin. */
When("a second caller gets the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const sdk = await apiBonesSdk({ credential: "anonymous" }, { baseUrl: csrf.origin });
  try {
    this.widget = await sdk.widgetsClient.getWidget(id);
  } catch (error) {
    this.refusal = error;
  }
});

Then("the peer saw no CSRF token", function () {
  assert.deepEqual(csrf.sent, [undefined, undefined]);
});

// --- abort ---

/**
 * An HTTP/2 peer that admits only the caller's client identity and records each
 * stream; resolves to its URL and that identity. Presenting the identity makes a
 * call the Node host exchange's.
 */
async function identityPeer(onStream: (stream: http2.ServerHttp2Stream) => void) {
  const authority = newAuthority("abort");
  scenario.directory = authority.directory;
  const address = routableAddress();
  const served = leaf(authority, "peer", "serverAuth", [`IP:${address}`]);
  const caller = leaf(authority, "caller", "clientAuth", []);
  const server = http2.createSecureServer({ key: served.keyPem, cert: served.certPem, ca: authority.certPem, requestCert: true, rejectUnauthorized: true });
  server.on("stream", (stream) => {
    stream.on("error", () => undefined);
    const seen = { code: undefined as number | undefined, closed: false };
    scenario.streams.push(seen);
    stream.once("close", () => {
      seen.code = stream.rstCode;
      seen.closed = true;
    });
    onStream(stream);
  });
  const port = await listen(server, address);
  const clientIdentity = { chainPem: caller.certPem, keyPem: caller.keyPem, trustPem: authority.certPem };
  return { baseUrl: `https://${address}:${port}`, clientIdentity };
}

Given("a peer that never answers and takes the caller's client identity", async function (this: SdkCallWorld) {
  const { baseUrl, clientIdentity } = await identityPeer(() => undefined);
  this.opened = await apiBonesSdk({ ...this.session(), clientIdentity }, { baseUrl, defaultPageSize: this.defaultPageSize });
});

Given("a public HTTP\\/1.1 peer that never answers", async function (this: SdkCallWorld) {
  const port = await httpPeer((_request, response) => {
    const seen = { code: undefined, closed: false, ended: false };
    scenario.streams.push(seen);
    response.once("close", () => {
      seen.ended = response.writableEnded;
      seen.closed = true;
    });
  });
  this.opened = await apiBonesSdk(this.session(), { baseUrl: `http://127.0.0.1:${port}`, defaultPageSize: this.defaultPageSize });
});

Given("a read of the first page of the list from that peer is pending", async function (this: SdkCallWorld) {
  assert.ok(this.walk, "a Given opened the list");
  this.pending = settle(this.walk.next());
  for (let waited = 0; waited < 500 && scenario.streams.length === 0; waited += 1) await delay(10);
  assert.equal(scenario.streams.length, 1, "the read never reached the peer");
});

/** The identity-bound peer speaks HTTP/2 alone and counts the streams it is served. */
Then("the peer was served {int} HTTP\\/2 stream(s) over the exchange", function (count: number) {
  assert.equal(scenario.streams.length, count);
});

Then("the peer saw its stream reset with CANCEL", async function () {
  const [seen] = scenario.streams;
  assert.ok(seen, "the peer saw a stream");
  for (let waited = 0; waited < 500 && !seen.closed; waited += 1) await delay(10);
  assert.ok(seen.closed, "the peer's stream never closed");
  assert.equal(seen.code, http2.constants.NGHTTP2_CANCEL);
});

Then("the peer saw its request closed before the response ended", async function () {
  const [seen] = scenario.streams;
  assert.ok(seen, "the peer saw a request");
  for (let waited = 0; waited < 500 && !seen.closed; waited += 1) await delay(10);
  assert.ok(seen.closed, "the peer's request never closed");
  assert.equal(seen.ended, false);
});

Then("the abandoned read gives no page", async function (this: SdkCallWorld) {
  assert.ok(this.pending, "a Given started the read");
  assert.ok(this.walk, "a Given opened the list");
  const outcome = await this.pending;
  assert.ok(!outcome.ok || outcome.value.done === true, "the abandoned read gave a page");
  assert.equal((await this.walk.next()).done, true);
});

// --- the SDK never holds its host process ---

/** The kinds of resource that keep a process from exiting while the SDK owns them. */
const HELD = new Set(["Http2Session", "TCPSocketWrap", "TLSWrap", "Timeout", "TCPConnectWrap"]);

/**
 * The scenario's peer lives in this process, so its own sockets are left out of
 * the loop's reference count: only a resource the SDK holds is left to count.
 */
function unrefPeer(server: http.Server): void {
  server.unref();
  server.on("connection", (socket) => socket.unref());
}

/** Opens the SDK at the peer and notes what already keeps the process alive. */
async function openAtPeer(world: SdkCallWorld, port: number): Promise<void> {
  world.opened = await apiBonesSdk(world.session(), { baseUrl: `http://127.0.0.1:${port}`, defaultPageSize: world.defaultPageSize });
  scenario.baseline = process.getActiveResourcesInfo();
}

Given("a public peer that answers every call with a body it never ends", async function (this: SdkCallWorld) {
  const port = await httpPeer((_request, response) => {
    scenario.requests += 1;
    scenario.streams.push({ code: undefined, closed: false });
    response.writeHead(200, { "content-type": "application/json" });
    for (let i = 0; i < 8; i += 1) response.write(Buffer.alloc(16_384, 97));
  }, unrefPeer);
  await openAtPeer(this, port);
});

Given("a public peer that answers every call with 404", async function (this: SdkCallWorld) {
  const port = await httpPeer((_request, response) => {
    scenario.requests += 1;
    response.writeHead(404).end();
  }, unrefPeer);
  await openAtPeer(this, port);
});

Then("the SDK holds no handle that keeps the host process alive", async function () {
  assert.ok(scenario.baseline, "a Given took the baseline");
  const left = (): string[] => {
    const rest = [...scenario.baseline!];
    const added: string[] = [];
    for (const kind of process.getActiveResourcesInfo()) {
      const at = rest.indexOf(kind);
      if (at >= 0) rest.splice(at, 1);
      else if (HELD.has(kind)) added.push(kind);
    }
    return added;
  };
  let added = left();
  for (let waited = 0; waited < 300 && added.length > 0; waited += 1) {
    await delay(10);
    added = left();
  }
  assert.deepEqual(added, [], `the SDK still holds ${added.join(", ")}`);
});

// --- a background watch ---

/** The peer a process of its own watches, and how that process ended. */
const background = {
  peer: undefined as Awaited<ReturnType<typeof identityPeer>> | undefined,
  stdout: "",
  failure: undefined as Error | undefined,
};

After({ tags: "@node-transport" }, function () {
  background.peer = undefined;
  background.stdout = "";
  background.failure = undefined;
});

/** One Connect envelope holding the protobuf `WatchResponse` of the tick 1. */
const ONE_TICK = Buffer.from([0, 0, 0, 0, 4, 0x0a, 0x02, 0x08, 0x01]);

Given("a peer that takes the caller's client identity and sends one tick of a watch it never ends", async function () {
  background.peer = await identityPeer((stream) => {
    stream.respond({ ":status": 200, "content-type": "application/connect+proto" });
    stream.write(ONE_TICK);
  });
});

/**
 * The watch holds nothing, so a timer keeps the process alive until the first
 * tick arrives. Clearing it leaves the pending read of the watch as the only
 * open work.
 */
When("a Node process presenting that identity is left with only a background watch open", { timeout: 40_000 }, async function () {
  assert.ok(background.peer, "a Given started the peer");
  const program = `
    const { apiBonesSdk } = await import("@brefwiz/api-bones-test-service-sdk");
    const { baseUrl, clientIdentity } = JSON.parse(process.env.ABX_PEER);
    const sdk = await apiBonesSdk({ credential: "anonymous", clientIdentity }, { baseUrl });
    const waiting = setTimeout(() => process.exit(2), 10_000);
    const watch = sdk.eventsClient.backgroundWatch(2)[Symbol.asyncIterator]();
    const first = await watch.next();
    console.log(JSON.stringify({ tick: first.value?.sequence }));
    void watch.next();
    clearTimeout(waiting);
  `;
  const env = { ...process.env, ABX_PEER: JSON.stringify(background.peer) };
  try {
    const { stdout } = await promisify(execFile)(process.execPath, ["--import", "tsx", "--input-type=module", "--eval", program], { env, timeout: 20_000 });
    background.stdout = stdout;
  } catch (error) {
    background.failure = error as Error;
    background.stdout = (error as { stdout?: string }).stdout ?? "";
  }
});

Then("the process received the tick {int}", function (sequence: number) {
  const line = background.stdout.trim().split("\n").at(-1);
  assert.ok(line, `the process read no tick: ${String(background.failure)}`);
  assert.deepEqual(JSON.parse(line), { tick: sequence });
});

Then("the process exited on its own", function () {
  assert.equal(background.failure, undefined, `the process did not exit: ${String(background.failure)}`);
});

// --- the application's proxy ---

/** A name no resolver knows: only the forwarding proxy reaches the peer behind it. */
const PROXIED_ORIGIN = "http://widgets.example.test";

const proxied = {
  /** The targets the proxy was asked to forward to. */
  forwarded: [] as string[],
  /** The `cookie` header of each request the peer behind the proxy served. */
  cookies: [] as (string | undefined)[],
  url: "",
  sockets: new Set<Socket>(),
  dispatcher: undefined as Dispatcher | undefined,
  agent: undefined as ProxyAgent | undefined,
};

After({ tags: "@node-transport" }, async function () {
  if (proxied.dispatcher !== undefined) setGlobalDispatcher(proxied.dispatcher);
  proxied.dispatcher = undefined;
  await proxied.agent?.destroy();
  proxied.agent = undefined;
  for (const socket of proxied.sockets) socket.destroy();
  proxied.sockets.clear();
  proxied.forwarded = [];
  proxied.cookies = [];
  proxied.url = "";
});

/**
 * A forwarding proxy, for absolute-form requests and `CONNECT` tunnels alike,
 * that resolves every target to the peer at `port`.
 */
async function forwardingProxy(port: number): Promise<void> {
  const server = http.createServer((request, response) => {
    const target = new URL(request.url ?? "");
    proxied.forwarded.push(target.host);
    const onward = http.request({ host: "127.0.0.1", port, method: request.method, path: target.pathname + target.search, headers: request.headers }, (answer) => {
      response.writeHead(answer.statusCode ?? 502, answer.rawHeaders);
      answer.pipe(response);
    });
    onward.on("error", () => response.destroy());
    request.pipe(onward);
  });
  server.on("connect", (request, client: Socket, head: Buffer) => {
    proxied.forwarded.push(request.url ?? "");
    const onward = connect(port, "127.0.0.1", () => {
      client.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      onward.write(head);
      onward.pipe(client);
      client.pipe(onward);
    });
    for (const socket of [client, onward]) {
      proxied.sockets.add(socket);
      socket.on("error", () => socket.destroy());
    }
  });
  scenario.plain.push(server);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  proxied.url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
}

Given("a public peer behind a forwarding proxy that answers every request with 404 and two cookies", async function (this: SdkCallWorld) {
  const port = await httpPeer((request, response) => {
    scenario.requests += 1;
    proxied.cookies.push(request.headers.cookie);
    response.writeHead(404, { "set-cookie": ["first=1; Path=/", "second=2; Expires=Wed, 21 Oct 2099 07:28:00 GMT"] }).end();
  });
  await forwardingProxy(port);
  this.opened = await apiBonesSdk(this.session(), { baseUrl: PROXIED_ORIGIN, defaultPageSize: this.defaultPageSize });
});

Given("the application sets a proxy agent as its global dispatcher", function () {
  proxied.dispatcher = getGlobalDispatcher();
  proxied.agent = new ProxyAgent(proxied.url);
  setGlobalDispatcher(proxied.agent);
});

Given("the SDK is opened for the peer behind the proxy with a cookie jar", async function (this: SdkCallWorld) {
  this.opened = await apiBonesSdk({ credential: "anonymous", onUnauthenticated: () => {}, cookieJar: cookieJar() }, { baseUrl: PROXIED_ORIGIN });
});

/** The peer answers 404, so the call is refused; the refusal is not the scenario's. */
Given("the caller got the widget {string} once", async function (this: SdkCallWorld, id: string) {
  assert.ok(this.opened, "a Given opened the SDK");
  await assert.rejects(this.opened.widgetsClient.getWidget(id));
  assert.equal(proxied.cookies.length, 1, "the first call never reached the peer");
});

/** Node reads `NODE_USE_ENV_PROXY` when it starts, so the call is made by a process of its own. */
When("a Node process started with NODE_USE_ENV_PROXY naming the proxy gets the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const program = `
    const { apiBonesSdk } = await import("@brefwiz/api-bones-test-service-sdk");
    const sdk = await apiBonesSdk({ credential: "anonymous" }, { baseUrl: ${JSON.stringify(PROXIED_ORIGIN)} });
    try {
      await sdk.widgetsClient.getWidget(${JSON.stringify(id)});
      console.log(JSON.stringify({}));
    } catch (error) {
      console.log(JSON.stringify({ connectCode: error.connectCode, message: String(error) }));
    }
  `;
  const env = { ...process.env, NODE_USE_ENV_PROXY: "1", HTTP_PROXY: proxied.url, http_proxy: proxied.url, NO_PROXY: "", no_proxy: "" };
  const { stdout } = await promisify(execFile)(process.execPath, ["--import", "tsx", "--input-type=module", "--eval", program], { env, timeout: 30_000 });
  this.refusal = JSON.parse(stdout.trim().split("\n").at(-1) ?? "");
});

Then("the proxy forwarded {int} request(s)", function (count: number) {
  assert.equal(proxied.forwarded.length, count, `the proxy forwarded ${proxied.forwarded.join(", ")}`);
});

Then("the proxy forwarded the calls to the peer", function () {
  assert.ok(proxied.forwarded.length > 0, "nothing went through the proxy");
  for (const target of proxied.forwarded) assert.equal(new URL(`http://${target}`).hostname, new URL(PROXIED_ORIGIN).hostname);
});

Then("the peer saw the second request carry both cookies", function () {
  assert.deepEqual(proxied.cookies, [undefined, "first=1; second=2"]);
});

// --- a jarred call the peer never answers ---

/** The `origin` header of each request the dropping peer saw, and the origin it serves. */
const dropped = { origins: [] as (string | undefined)[], origin: "" };

After({ tags: "@node-transport" }, function () {
  dropped.origins = [];
  dropped.origin = "";
});

Given("a public peer that drops every request unanswered, opened with a cookie jar", async function (this: SdkCallWorld) {
  const port = await httpPeer((request) => {
    scenario.requests += 1;
    dropped.origins.push(request.headers.origin);
    request.socket.destroy();
  });
  dropped.origin = `http://127.0.0.1:${port}`;
  this.opened = await apiBonesSdk({ credential: "anonymous", onUnauthenticated: () => {}, cookieJar: cookieJar() }, { baseUrl: dropped.origin });
});

When("the caller tries to open a session through the SDK", async function (this: SdkCallWorld) {
  assert.ok(this.opened, "a Given opened the SDK");
  try {
    await this.opened.sessionClient.openSession();
  } catch (error) {
    this.refusal = error;
  }
});

/** A jar states the page origin of its server on each request it carries. */
Then("the request the peer saw was sent over the jar", function () {
  assert.deepEqual(dropped.origins, [dropped.origin]);
});

// --- a server trust: the bearer under a stated anchor, with no certificate ---

/** The SPIFFE ID the fleet peer's leaf names, and the only name it carries. */
const SERVER_ID = "spiffe://acme.test/widgets";

/** A `contract.v1` `GetWidgetResponse` holding the widget `w1`. */
const WIDGET_W1 = Buffer.from([0x0a, 0x04, 0x0a, 0x02, 0x77, 0x31]);

/** The fleet peer, what it saw of each request, and what a caller trusting it states. */
const fleet = {
  baseUrl: "",
  authorizations: [] as (string | undefined)[],
  /** The `:path` of each request. */
  paths: [] as (string | undefined)[],
  /** The `if-none-match` of each request. */
  revisions: [] as (string | undefined)[],
  authority: undefined as ReturnType<typeof newAuthority> | undefined,
};

After({ tags: "@node-transport" }, function () {
  fleet.baseUrl = "";
  fleet.authorizations = [];
  fleet.paths = [];
  fleet.revisions = [];
  fleet.authority = undefined;
});

/** A `contract.v1` `ListNoSideEffectsResponse` holding the numbers 1 and 2 at the revision `r1`. */
const NUMBERS_PAGE = Buffer.from([0x0a, 0x02, 0x01, 0x02, 0x12, 0x04, 0x12, 0x02, 0x72, 0x31]);

/** This host's own name has the shape of a workload of the fleet and resolves to an address that is not loopback. */
Given("a fleet peer that asks for a client certificate and answers with the widget {string}", async function (id: string) {
  assert.equal(id, "w1", "the peer's answer is the widget w1");
  await startFleetPeer([`URI:${SERVER_ID}`]);
});

Given("a fleet peer whose certificate names its URL host and no SPIFFE ID", async function () {
  await startFleetPeer([`DNS:${hostname().toLowerCase()}`]);
});

Given("a fleet peer whose certificate names its URL host under an intermediate naming a SPIFFE ID", async function () {
  await startFleetPeer([`DNS:${hostname().toLowerCase()}`], ["URI:spiffe://acme.test"]);
});

/** Starts the fleet peer under a leaf carrying `names`, issued by an intermediate where its names are given. */
async function startFleetPeer(names: string[], intermediateNames?: string[]): Promise<void> {
  const authority = newAuthority("fleet");
  scenario.directory = authority.directory;
  fleet.authority = authority;
  const issuer = intermediateNames === undefined ? authority : intermediate(authority, "workloads", intermediateNames);
  const served = leaf(issuer, "peer", "serverAuth", names);
  const cert = issuer === authority ? served.certPem : served.certPem + issuer.certPem;
  if (issuer !== authority) rmSync(issuer.directory, { recursive: true, force: true });
  const server = http2.createSecureServer({ key: served.keyPem, cert, ca: authority.certPem, requestCert: true, rejectUnauthorized: false });
  server.on("secureConnection", (socket) => {
    scenario.connections += 1;
    scenario.clientCertificates.push(socket.getPeerCertificate().raw?.toString("hex"));
  });
  server.on("stream", (stream, headers) => {
    stream.on("error", () => undefined);
    scenario.requests += 1;
    fleet.authorizations.push(headers.authorization);
    fleet.paths.push(headers[":path"]);
    fleet.revisions.push(headers["if-none-match"]);
    stream.respond({ ":status": 200, "content-type": "application/proto" });
    stream.end(headers[":path"]?.includes("/contract.v1.NumbersService/ListNoSideEffects") ? NUMBERS_PAGE : WIDGET_W1);
  });
  const port = await listen(server, "0.0.0.0");
  fleet.baseUrl = `https://${hostname().toLowerCase()}:${port}`;
}

/** Opens an SDK of its own from the session and calls it; a refusal of either is the scenario's. */
async function getUnderTrust(world: SdkCallWorld, id: string, session: object, baseUrl = fleet.baseUrl): Promise<void> {
  try {
    const sdk = await apiBonesSdk({ ...world.session(), ...session }, { baseUrl });
    world.widget = await sdk.widgetsClient.getWidget(id);
  } catch (error) {
    world.refusal = error;
  }
}

/** A credential object that names the fleet peer, as a session client hands it out. */
async function pinnedCredential() {
  const maker = await apiBonesSdk({ credential: "anonymous" }, { baseUrl: "http://127.0.0.1:9" });
  return maker.sessionClient.holdPinnedCredential("ada", "acme", [SERVER_ID]);
}

function serverTrust(serverSpiffeId = SERVER_ID) {
  assert.ok(fleet.authority, "a Given started the fleet peer");
  return { trustPem: fleet.authority.certPem, serverSpiffeId };
}

When("the caller gets the widget {string} through a SDK opened under a server trust", async function (this: SdkCallWorld, id: string) {
  await getUnderTrust(this, id, { serverTrust: serverTrust() });
});

When("the caller gets the widget {string} through a SDK opened under a server trust naming another server", async function (this: SdkCallWorld, id: string) {
  await getUnderTrust(this, id, { serverTrust: serverTrust("spiffe://acme.test/other") });
});

When("the caller gets the widget {string} through a SDK opened under a server trust naming no server ID", async function (this: SdkCallWorld, id: string) {
  assert.ok(fleet.authority, "a Given started the fleet peer");
  await getUnderTrust(this, id, { serverTrust: { trustPem: fleet.authority.certPem } });
});

When("the caller gets the widget {string} through a SDK opened under a server trust of another authority naming no server ID", async function (this: SdkCallWorld, id: string) {
  const other = newAuthority("other");
  rmSync(other.directory, { recursive: true, force: true });
  await getUnderTrust(this, id, { serverTrust: { trustPem: other.certPem } });
});

When("the caller gets the widget {string} through a SDK opened under a server trust misspelling its server ID", async function (this: SdkCallWorld, id: string) {
  assert.ok(fleet.authority, "a Given started the fleet peer");
  await getUnderTrust(this, id, { serverTrust: { trustPem: fleet.authority.certPem, serverSpiffeID: SERVER_ID } });
});

When("the caller gets the widget {string} through a SDK opened under a server trust holding an undefined server ID", async function (this: SdkCallWorld, id: string) {
  assert.ok(fleet.authority, "a Given started the fleet peer");
  await getUnderTrust(this, id, { serverTrust: { trustPem: fleet.authority.certPem, serverSpiffeId: undefined } });
});

When("the caller gets the widget {string} through a SDK opened under a server trust stating an empty server ID", async function (this: SdkCallWorld, id: string) {
  await getUnderTrust(this, id, { serverTrust: serverTrust("") });
});

When(
  /^the caller gets the widget "([^"]*)" through a SDK opened under a server trust beside (a client identity|a cookie jar|a client identity in one member|a credential naming its peers)$/,
  async function (this: SdkCallWorld, id: string, other: string) {
    assert.ok(fleet.authority, "a Given started the fleet peer");
    const caller = leaf(fleet.authority, "caller", "clientAuth", []);
    const clientIdentity = { chainPem: caller.certPem, keyPem: caller.keyPem, trustPem: fleet.authority.certPem };
    const session =
      other === "a cookie jar"
        ? { serverTrust: serverTrust(), cookieJar: cookieJar(), onUnauthenticated: () => {} }
        : other === "a client identity"
          ? { serverTrust: serverTrust(), clientIdentity }
          : other === "a credential naming its peers"
            ? { serverTrust: serverTrust(), credential: await pinnedCredential(), onUnauthenticated: () => {} }
            : // The member the trust travels in, holding both shapes: the core refuses it.
            { clientIdentity: { ...clientIdentity, ...serverTrust() } };
    await getUnderTrust(this, id, session);
  },
);

When(
  "the caller gets the widget {string} through a SDK opened under a server trust at {string}",
  async function (this: SdkCallWorld, id: string, baseUrl: string) {
    await getUnderTrust(this, id, { serverTrust: serverTrust() }, baseUrl);
  },
);

Then("the caller received the widget {string}", function (this: SdkCallWorld, id: string) {
  assert.equal(this.refusal, undefined, `refused with ${String(this.refusal)}`);
  assert.equal(this.widget?.id, id);
});

Then("the peer saw the caller's bearer on {int} requests and no client certificate", function (this: SdkCallWorld, count: number) {
  assert.deepEqual(fleet.authorizations, Array(count).fill(this.caller.authorization));
  assert.ok(scenario.clientCertificates.length > 0 && scenario.clientCertificates.every((presented) => presented === undefined), "the peer saw a client certificate");
});

/** An SDK of its own under the server trust. */
async function sdkUnderTrust(world: SdkCallWorld) {
  return apiBonesSdk({ ...world.session(), serverTrust: serverTrust() }, { baseUrl: fleet.baseUrl });
}

Given("the caller has read the first page of numbers over a client under a server trust", async function (this: SdkCallWorld) {
  this.opened = await sdkUnderTrust(this);
  await this.opened.numbersClient.list().firstPage();
});

When("the caller reads the first page of numbers again over that client", async function (this: SdkCallWorld) {
  assert.ok(this.opened, "a Given read a page over a client");
  this.numbers = (await this.opened.numbersClient.list().firstPage()).items.map((number) => number.value);
});

When("the caller reads the first page of numbers over another client under a server trust", async function (this: SdkCallWorld) {
  const sdk = await sdkUnderTrust(this);
  this.numbers = (await sdk.numbersClient.list().firstPage()).items.map((number) => number.value);
});

Then("the caller read the numbers {string} under a server trust", function (this: SdkCallWorld, numbers: string) {
  assert.equal(this.numbers.join(","), numbers, `the peer was asked ${fleet.paths.join(", ")}`);
});

Then("the fleet peer was last offered a page revision", function () {
  assert.equal(fleet.revisions.at(-1), '"r1"');
});

Then("the fleet peer was last offered no page revision", function () {
  assert.equal(fleet.revisions.at(-1), undefined);
});

// --- a call waiting on its handshake ---

/** The caller's own SPIFFE ID; the peer it reaches is the workload its host names, beside it. */
const CALLER_ID = "spiffe://acme.test/svc/caller";

/** The peer that holds its first handshake, the calls made to it, and the agent that issues the caller's identity. */
const fresh = () => ({
  baseUrl: "",
  serverId: "",
  authority: undefined as ReturnType<typeof newAuthority> | undefined,
  /** Both ends of every connection, to close with the scenario. */
  sockets: [] as Socket[],
  accepted: 0,
  /** The caller's end of the first connection. */
  first: undefined as Socket | undefined,
  /** The peer's half of the first handshake, until it is let through. */
  flight: [] as Buffer[],
  holding: true,
  closed: false,
  calls: [] as { widget: Promise<Settled<{ id: string }>>; abort: AbortController }[],
  issued: 0,
  /** What the caller does once the get it is about to make waits on the handshake. */
  meanwhile: undefined as ((abort: AbortController) => Promise<void>) | undefined,
  /** The open `FetchX509SVID` streams of the agent, and whether the connection of each closed. */
  identities: [] as { stream: http2.ServerHttp2Stream; session: http2.Http2Session; closed: boolean }[],
  uncaught: [] as unknown[],
});
let held = fresh();

const onUncaught = (error: unknown): void => void held.uncaught.push(error);

async function eventually(what: string, holds: () => boolean): Promise<void> {
  for (let waited = 0; waited < 400 && !holds(); waited += 1) await delay(10);
  assert.ok(holds(), what);
}

After({ tags: "@node-transport" }, async function () {
  const { calls, identities, sockets } = held;
  process.off("uncaughtException", onUncaught);
  held = fresh();
  for (const call of calls) call.abort.abort();
  for (const socket of sockets) socket.destroy();
  // The identity is the module's, not the scenario's: the core forgets it once it read the end of the
  // stream, and only then does its side close the connection.
  for (const { stream, session } of identities) {
    stream.end();
    session.close();
  }
  await eventually("the caller kept the Workload API stream", () => identities.every(({ closed }) => closed));
});

/** Lets the peer's half of the held handshake through; the kernel has it when this returns. */
function letThrough(): void {
  held.holding = false;
  for (const bytes of held.flight.splice(0)) held.first?.write(bytes);
}

Given("a fleet peer that holds its first handshake and answers with the widget {string}", async function (id: string) {
  assert.equal(id, "w1", "the peer's answer is the widget w1");
  const authority = newAuthority("held");
  scenario.directory = authority.directory;
  held.authority = authority;
  const name = hostname().toLowerCase();
  held.serverId = `spiffe://acme.test/svc/${name.split(".")[0]}`;
  const served = leaf(authority, "peer", "serverAuth", [`URI:${held.serverId}`]);
  const server = http2.createSecureServer({ key: served.keyPem, cert: served.certPem, ca: authority.certPem, requestCert: true, rejectUnauthorized: false });
  server.on("stream", (stream) => {
    stream.on("error", () => undefined);
    stream.respond({ ":status": 200, "content-type": "application/proto" });
    stream.end(WIDGET_W1);
  });
  const behind = await listen(server);
  // The TLS peer is reached through this relay, which keeps what the peer answers on the first connection.
  const relay = createServer({ allowHalfOpen: true }, (caller) => {
    held.accepted += 1;
    const first = held.accepted === 1;
    if (first) held.first = caller;
    const peer = connect(behind, "127.0.0.1");
    held.sockets.push(caller, peer);
    for (const socket of [caller, peer]) socket.on("error", () => undefined);
    caller.pipe(peer);
    peer.on("data", (bytes: Buffer) => {
      if (first && held.holding) held.flight.push(bytes);
      else if (caller.writable) caller.write(bytes);
    });
    peer.once("end", () => caller.end());
    caller.once("end", () => {
      if (!first) return;
      held.closed = true;
      letThrough();
      caller.end();
    });
  });
  // A listener never holds the process; the scenario's end closes its connections.
  relay.unref();
  await new Promise<void>((resolve) => relay.listen(0, "0.0.0.0", resolve));
  held.baseUrl = `https://${name}:${(relay.address() as AddressInfo).port}`;
});

/** A length-delimited protobuf field. */
function field(number: number, value: Buffer): Buffer {
  const length: number[] = [];
  let rest = value.length;
  for (; rest >= 0x80; rest >>= 7) length.push((rest & 0x7f) | 0x80);
  return Buffer.concat([Buffer.from([(number << 3) | 2, ...length, rest]), value]);
}

/** The gRPC message of an `X509SVIDResponse` holding a new X509-SVID of the caller. */
function nextIdentity(): Buffer {
  assert.ok(held.authority, "a Given started the peer");
  held.issued += 1;
  const issued = leaf(held.authority, `caller-${held.issued}`, "clientAuth", [`URI:${CALLER_ID}`]);
  const svid = Buffer.concat([
    field(1, Buffer.from(CALLER_ID)),
    field(2, new X509Certificate(issued.certPem).raw),
    field(3, createPrivateKey(issued.keyPem).export({ type: "pkcs8", format: "der" })),
    field(4, new X509Certificate(held.authority.certPem).raw),
  ]);
  const message = field(1, svid);
  const prefix = Buffer.alloc(5);
  prefix.writeUInt32BE(message.length, 1);
  return Buffer.concat([prefix, message]);
}

Given("an agent at the platform Workload API socket that issues the caller's identity", async function () {
  const identity = nextIdentity();
  await agentAtPlatformSocket((stream) => {
    const { session } = stream;
    assert.ok(session, "an open stream has a session");
    const opened = { stream, session, closed: false };
    session.once("close", () => {
      opened.closed = true;
    });
    held.identities.push(opened);
    stream.resume();
    stream.respond({ ":status": 200, "content-type": "application/grpc" });
    stream.write(identity);
  });
});

/** A get through an SDK of its own, which nothing but the call keeps. */
async function getUnkept(session: object, baseUrl: string, id: string, signal: AbortSignal) {
  const sdk = await apiBonesSdk(session, { baseUrl });
  return sdk.widgetsClient.getWidget(id, { signal });
}

async function waitOnHandshake(): Promise<void> {
  await eventually("the peer never answered the handshake", () => held.flight.length > 0);
}

Given("a get of the widget {string} with the workload identity is waiting on the handshake", async function (this: SdkCallWorld, id: string) {
  const abort = new AbortController();
  held.calls.push({ widget: settle(getUnkept(this.session(), held.baseUrl, id, abort.signal)), abort });
  await waitOnHandshake();
});

/**
 * The caller has the identity once it acknowledges a ping sent after it: the
 * core takes it up in the microtasks of the read that carries both frames,
 * ahead of the turn that brings the acknowledgement back.
 */
When("the agent rotates the caller's identity", async function () {
  assert.ok(held.identities.length > 0, "the caller asked the agent for its identity");
  const identity = nextIdentity();
  await Promise.all(
    held.identities.map(({ stream, session }) => {
      stream.write(identity);
      return new Promise<void>((resolve, reject) => {
        session.ping((error) => (error ? reject(error) : resolve()));
      });
    }),
  );
});

When("the caller gets the widget {string} with the rotated identity", async function (this: SdkCallWorld, id: string) {
  const sdk = await apiBonesSdk(this.session(), { baseUrl: held.baseUrl });
  this.widget = await sdk.widgetsClient.getWidget(id);
  assert.equal(held.accepted, 2, "the call was not made with the rotated identity");
});

/**
 * The SDK keeps the server trusts stated last, and their connections, for the
 * clients made later: this many others displace the one the waiting call states.
 */
async function openUnderOtherTrusts(session: object, count: number): Promise<void> {
  assert.ok(held.authority, "a Given started the peer");
  const trustPem = held.authority.certPem;
  for (let other = 1; other <= count; other += 1) {
    const serverTrust = { trustPem, serverSpiffeId: `${held.serverId}-${other}` };
    await apiBonesSdk({ ...session, serverTrust }, { baseUrl: held.baseUrl });
  }
}

/** A full collection of the host's garbage; the finalizers of what it freed run on a later turn. */
function garbageCollector(): () => void {
  setFlagsFromString("--expose-gc");
  return runInNewContext("gc") as () => void;
}

When("the peer completes the handshake it held", function () {
  letThrough();
});

Given(
  "once a get waits on the handshake the caller opens SDKs under {int} other server trusts, lets go of its own and lets the handshake complete",
  function (this: SdkCallWorld, count: number) {
    held.meanwhile = async () => {
      await waitOnHandshake();
      await openUnderOtherTrusts(this.session(), count);
      const collect = garbageCollector();
      for (let round = 0; round < 5 && !held.closed; round += 1) {
        collect();
        await delay(20);
      }
      letThrough();
    };
  },
);

Given(
  "once a get waits on the handshake the caller opens SDKs under {int} other server trusts, aborts the get and lets go of its own",
  function (this: SdkCallWorld, count: number) {
    held.meanwhile = async (abort) => {
      await waitOnHandshake();
      await openUnderOtherTrusts(this.session(), count);
      process.on("uncaughtException", onUncaught);
      abort.abort();
    };
  },
);

/**
 * Holds what Node's resolver answers for `name`, the exchange's dial among the
 * askers. `answer` gives each held answer on a turn of its own, as the resolver does.
 */
function holdResolution(name: string): { asked: () => boolean; answer: () => void } {
  const lookup = dns.lookup;
  const answers: (() => void)[] = [];
  const holding = (hostname: string, ...rest: unknown[]): void => {
    const callback = rest.pop() as (...answer: unknown[]) => void;
    const deliver = hostname === name ? (...answer: unknown[]) => void answers.push(() => callback(...answer)) : callback;
    Reflect.apply(lookup, dns, [hostname, ...rest, deliver]);
  };
  dns.lookup = holding as unknown as typeof dns.lookup;
  return {
    asked: () => answers.length > 0,
    answer: () => {
      dns.lookup = lookup;
      for (const each of answers.splice(0)) setImmediate(each);
    },
  };
}

Given(
  "once a get is resolving the peer's name the caller opens SDKs under {int} other server trusts, aborts the get and lets go of its own before the name resolves",
  function (this: SdkCallWorld, count: number) {
    held.meanwhile = async (abort) => {
      const resolution = holdResolution(new URL(held.baseUrl).hostname);
      try {
        await eventually("the peer's name was never resolved", resolution.asked);
        await openUnderOtherTrusts(this.session(), count);
        process.on("uncaughtException", onUncaught);
        abort.abort();
        const collect = garbageCollector();
        for (let round = 0; round < 5; round += 1) {
          collect();
          await delay(20);
        }
      } finally {
        resolution.answer();
      }
    };
  },
);

When("the caller gets the widget {string} under a server trust through a SDK it does not keep", { timeout: 20_000 }, async function (this: SdkCallWorld, id: string) {
  assert.ok(held.authority && held.meanwhile, "a Given started the peer and said what happens meanwhile");
  const serverTrust = { trustPem: held.authority.certPem, serverSpiffeId: held.serverId };
  const abort = new AbortController();
  const meanwhile = held.meanwhile(abort);
  try {
    this.widget = await getUnkept({ ...this.session(), serverTrust }, held.baseUrl, id, abort.signal);
  } catch (error) {
    this.refusal = error;
    // An error keeps what its stack frames ran on, the SDK among them, until its stack is first read.
    for (let each: unknown = error; each instanceof Error; each = each.cause) void each.stack;
  }
  await meanwhile;
});

/** Aborts the calls that wait on the held handshake. */
function abortWaiting(): void {
  const waiting = held.calls.splice(0);
  assert.ok(waiting.length > 0, "a call waits on the handshake");
  process.on("uncaughtException", onUncaught);
  for (const call of waiting) call.abort.abort();
}

When("the peer's half of the handshake arrives as the caller aborts the waiting call", function () {
  // One turn: the bytes wait in the kernel while the abort closes the connection they are for.
  letThrough();
  abortWaiting();
});

Then("the peer saw the held connection close", async function () {
  const collect = garbageCollector();
  await eventually("the held connection stayed open", () => {
    if (!held.closed) collect();
    return held.closed;
  });
});

Then("the process saw no uncaught error", async function () {
  // What the peer sent last reaches the caller on a later turn.
  await delay(50);
  assert.deepEqual(held.uncaught, []);
});

Then("every call the caller kept is answered with the widget {string}", async function (id: string) {
  assert.ok(held.calls.length > 0, "the caller kept a call");
  for (const call of held.calls) {
    const outcome = await call.widget;
    if (!outcome.ok) assert.fail(`refused with ${String(outcome.error)}`);
    assert.equal(outcome.value.id, id);
  }
});

Then("the peer accepted {int} connection(s)", function (count: number) {
  assert.equal(held.accepted, count);
});

// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_credential_peers.feature`:
 * the generated wrapper of the test service over a credential object that names
 * its peers, against HTTP/2 servers that require a client certificate and count
 * connections and requests. Every certificate is made when its scenario runs.
 */

import assert from "node:assert/strict";
import { rmSync } from "node:fs";
import * as http2 from "node:http2";
import type { AddressInfo, Socket } from "node:net";

import { After, Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import type { Sdk } from "./lane_support.ts";
import { leaf, newAuthority, type Authority } from "./peer_certificates.ts";
import { routableAddress } from "./routable_address.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

type PinnedCredential = ReturnType<Sdk["sessionClient"]["holdPinnedCredential"]>;

/** The client identity every session of the scenario presents. */
interface Identity {
  chainPem: string;
  keyPem: string;
  trustPem: string;
  peerSpiffeIds?: readonly string[];
}

/** One server, and what reached it. */
interface Server {
  baseUrl: string;
  connections: number;
  /** The `authorization` header of each request. */
  requests: (string | undefined)[];
  /** The `brefwiz-relayed-credential` header of each request. */
  relayed: (string | undefined)[];
  close(): void;
}

interface PeerScenario {
  authorities: Map<string, Authority>;
  servers: Map<string, Server>;
  identity: Identity | undefined;
  held: Map<string, PinnedCredential>;
  /** The SDK the last credential opened. */
  session: Sdk | undefined;
}

const scenarios = new WeakMap<SdkCallWorld, PeerScenario>();

function scenarioOf(world: SdkCallWorld): PeerScenario {
  let scenario = scenarios.get(world);
  if (scenario === undefined) {
    scenario = { authorities: new Map(), servers: new Map(), identity: undefined, held: new Map(), session: undefined };
    scenarios.set(world, scenario);
  }
  return scenario;
}

function found<T>(map: Map<string, T>, name: string, kind: string): T {
  const value = map.get(name);
  assert.ok(value !== undefined, `the contract names no ${kind} "${name}"`);
  return value;
}

After({ tags: "@sdk-call" }, function (this: SdkCallWorld) {
  const scenario = scenarios.get(this);
  if (scenario === undefined) return;
  for (const server of scenario.servers.values()) server.close();
  for (const authority of scenario.authorities.values()) rmSync(authority.directory, { recursive: true, force: true });
  scenarios.delete(this);
});

/** Gives the scenario's sessions a certificate of `issuer` that trusts `trust`. */
function admit(world: SdkCallWorld, issuer: string, trust: string, peers: string[]): void {
  const scenario = scenarioOf(world);
  const issued = leaf(found(scenario.authorities, issuer, "authority"), "caller", "clientAuth", []);
  scenario.identity = {
    chainPem: issued.certPem,
    keyPem: issued.keyPem,
    trustPem: found(scenario.authorities, trust, "authority").certPem,
    ...(peers.length === 0 ? {} : { peerSpiffeIds: peers }),
  };
}

// --- servers ---

/** A `contract.v1.WhoAmIResponse` naming `session`, in the encoding the request used. */
function whoAmIResponse(contentType: string, session: string): Buffer {
  if (contentType.includes("json")) return Buffer.from(JSON.stringify({ session }));
  const value = Buffer.from(session);
  assert.ok(value.length < 128, "the server name fits a one-byte length");
  return Buffer.concat([Buffer.from([0x0a, value.length]), value]);
}

/** Serves the session service of the server `name`, requiring a certificate of "callers". */
async function serve(world: SdkCallWorld, name: string, issuer: string, id: string | undefined): Promise<void> {
  const scenario = scenarioOf(world);
  const address = routableAddress();
  const names = [`IP:${address}`, ...(id === undefined ? [] : [`URI:${id}`])];
  const issued = leaf(found(scenario.authorities, issuer, "authority"), name, "serverAuth", names);
  const listener = http2.createSecureServer({
    key: issued.keyPem,
    cert: issued.certPem,
    ca: found(scenario.authorities, "callers", "authority").certPem,
    requestCert: true,
    rejectUnauthorized: true,
  });
  const sockets = new Set<Socket>();
  const server: Server = {
    baseUrl: "",
    connections: 0,
    requests: [],
    relayed: [],
    close: () => {
      for (const socket of sockets) socket.destroy();
      listener.close();
    },
  };
  // Counts every accepted TCP connection, whether or not its handshake completes.
  listener.on("connection", (socket: Socket) => {
    server.connections += 1;
    sockets.add(socket);
    socket.once("close", () => sockets.delete(socket));
  });
  listener.on("tlsClientError", () => undefined);
  listener.on("sessionError", () => undefined);
  listener.on("stream", (stream, headers) => {
    server.requests.push(headers.authorization);
    const relayed = headers["brefwiz-relayed-credential"];
    server.relayed.push(Array.isArray(relayed) ? relayed.join(", ") : relayed);
    stream.on("error", () => undefined);
    stream.resume();
    stream.once("end", () => {
      const contentType = headers["content-type"] ?? "application/proto";
      stream.respond({ ":status": 200, "content-type": contentType });
      stream.end(whoAmIResponse(contentType, name));
    });
  });
  await new Promise<void>((resolve, reject) => {
    listener.once("error", reject);
    listener.listen(0, address, resolve);
  });
  server.baseUrl = `https://${address}:${(listener.address() as AddressInfo).port}`;
  scenario.servers.set(name, server);
}

Given("the peer authorities {string} and {string}", function (this: SdkCallWorld, first: string, second: string) {
  const scenario = scenarioOf(this);
  for (const name of [first, second]) scenario.authorities.set(name, newAuthority(name));
});

Given("the peer session holds a certificate of {string} and trusts {string}", function (this: SdkCallWorld, issuer: string, trust: string) {
  admit(this, issuer, trust, []);
});

Given(
  "the peer session holds a certificate of {string}, trusts {string} and expects {string}",
  function (this: SdkCallWorld, issuer: string, trust: string, peer: string) {
    admit(this, issuer, trust, [peer]);
  },
);

Given("the peer session holds no certificate", function (this: SdkCallWorld) {
  scenarioOf(this).identity = undefined;
});

Given("the peer server {string} of {string} identified as {string}", async function (this: SdkCallWorld, name: string, issuer: string, id: string) {
  await serve(this, name, issuer, id);
});

Given("the peer server {string} of {string} named by its address alone", async function (this: SdkCallWorld, name: string, issuer: string) {
  await serve(this, name, issuer, undefined);
});

// --- the credential object ---

/** Holds the pinned credential object of `subject`, as a session client hands it out. */
async function hold(world: SdkCallWorld, subject: string, org: string, peers: string[], name = subject): Promise<void> {
  const maker = await apiBonesSdk({ credential: "anonymous" }, { baseUrl: "http://127.0.0.1:9" });
  scenarioOf(world).held.set(name, maker.sessionClient.holdPinnedCredential(subject, org, peers));
}

Given("the pinned credential of {string} in {string} names {string}", async function (this: SdkCallWorld, subject: string, org: string, peer: string) {
  await hold(this, subject, org, [peer]);
});

Given("the pinned credential of {string} in {string} names no SPIFFE ID", async function (this: SdkCallWorld, subject: string, org: string) {
  await hold(this, subject, org, []);
});

Given(
  "the pinned credential of {string} in {string} names {string} and relays the credential of {string}",
  async function (this: SdkCallWorld, subject: string, org: string, peer: string, other: string) {
    await hold(this, `${subject}+${other}`, org, [peer], subject);
  },
);

Given(
  "the pinned credential of {string} in {string} names {string} and relays the credential of {string} with no authorization of its own",
  async function (this: SdkCallWorld, subject: string, org: string, peer: string, other: string) {
    await hold(this, `+${other}`, org, [peer], subject);
  },
);

When("the pinned credential of {string} is repinned to {string}", function (this: SdkCallWorld, subject: string, peer: string) {
  found(scenarioOf(this).held, subject, "credential of").repin([peer]);
});

// --- the calls ---

When(
  "a session over the pinned credential of {string} asks {string} who the caller is through the SDK",
  async function (this: SdkCallWorld, subject: string, server: string) {
    const scenario = scenarioOf(this);
    const credential = found(scenario.held, subject, "credential of");
    const { baseUrl } = found(scenario.servers, server, "server");
    const identity = scenario.identity === undefined ? {} : { clientIdentity: scenario.identity };
    this.answeredSession = undefined;
    this.refusal = undefined;
    try {
      const sdk = await apiBonesSdk({ credential, onUnauthenticated: () => {}, ...identity }, { baseUrl });
      scenario.session = sdk;
      this.answeredSession = await sdk.sessionClient.whoAmI();
    } catch (error) {
      this.refusal = error;
    }
  },
);

When("the session over the pinned credential of {string} asks again through the SDK", async function (this: SdkCallWorld, subject: string) {
  const scenario = scenarioOf(this);
  assert.ok(scenario.held.has(subject), `the caller holds no credential of "${subject}"`);
  assert.ok(scenario.session, "a session is open");
  this.answeredSession = undefined;
  this.refusal = undefined;
  try {
    this.answeredSession = await scenario.session.sessionClient.whoAmI();
  } catch (error) {
    this.refusal = error;
  }
});

// --- what came of them ---

Then("the pinned session is answered by {string}", function (this: SdkCallWorld, server: string) {
  assert.equal(this.answeredSession, server, `refused with ${String(this.refusal)}`);
});

Then("the pinned session is refused with {string}", function (this: SdkCallWorld, code: string) {
  assert.ok(this.refusal, "the session was refused");
  assert.equal((this.refusal as { code?: string }).code, code, `refused with ${String(this.refusal)}`);
});

Then("the peer server {string} saw {int} request(s)", function (this: SdkCallWorld, server: string, count: number) {
  assert.equal(found(scenarioOf(this).servers, server, "server").requests.length, count);
});

Then("the peer server {string} accepted {int} connection(s)", function (this: SdkCallWorld, server: string, count: number) {
  assert.equal(found(scenarioOf(this).servers, server, "server").connections, count);
});

Then(
  "the peer server {string} saw the bearer of {string} in {string} on its last request",
  function (this: SdkCallWorld, server: string, subject: string, org: string) {
    const last = found(scenarioOf(this).servers, server, "server").requests.at(-1);
    // The header is compared without being rendered into the failure.
    assert.ok(last === `Bearer bones:${subject}:${org}:0`, `the last request carried the bearer of "${subject}" in "${org}"`);
  },
);

Then(
  "the peer server {string} saw the relayed credential of {string} in {string} on its last request",
  function (this: SdkCallWorld, server: string, other: string, org: string) {
    const last = found(scenarioOf(this).servers, server, "server").relayed.at(-1);
    assert.ok(last === `bones:${other}:${org}:0`, `the last request relayed the credential of "${other}" in "${org}"`);
  },
);

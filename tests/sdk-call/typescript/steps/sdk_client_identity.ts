// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_client_identity.feature`
 * and `sdk_client_identity_fault.feature`: each caller is an SDK of the generated wrapper whose session holds a client
 * certificate, against servers that require one. Every certificate is made when
 * its scenario runs.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import * as http2 from "node:http2";
import type { AddressInfo } from "node:net";
import { networkInterfaces, tmpdir } from "node:os";
import { join } from "node:path";
import type { TLSSocket } from "node:tls";

import { After, Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import type { SdkCallWorld } from "./sdk_call.ts";

interface Authority {
  cert: string;
  certPath: string;
  keyPath: string;
}

interface Server {
  address: string;
  seen: { leaf: string; credentialHeader: boolean }[];
  close(): void;
}

interface Holds {
  authority: string;
  trust?: string;
  peers?: readonly string[];
  undeclared?: Readonly<Record<string, string>>;
  ownKey: boolean;
}

interface Refusal {
  code?: string;
  connectCode?: string;
  message?: string;
}

/** One session of a caller: a new certificate is a new one. */
interface Caller {
  chainPem: string;
  keyPem: string;
  trustPem: string;
  peerSpiffeIds?: readonly string[];
  undeclared?: Readonly<Record<string, string>>;
  trust: string;
}

class Scenario {
  readonly directory = mkdtempSync(join(tmpdir(), "client-identity-"));
  readonly authorities = new Map<string, Authority>();
  readonly servers = new Map<string, Server>();
  readonly callers = new Map<string, Caller>();
  #files = 0;

  file(suffix: string): string {
    this.#files += 1;
    return join(this.directory, `${this.#files}.${suffix}`);
  }
}

const held = new WeakMap<SdkCallWorld, Scenario>();

function scenarioOf(world: SdkCallWorld): Scenario {
  const found = held.get(world) ?? new Scenario();
  held.set(world, found);
  return found;
}

function named<T>(map: Map<string, T>, name: string): T {
  const found = map.get(name);
  assert.ok(found, `the scenario names ${name}`);
  return found;
}

function openssl(...args: string[]): void {
  execFileSync("openssl", args, { stdio: "pipe", timeout: 30_000 });
}

const NEW_KEY = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];

function authority(scenario: Scenario, name: string): Authority {
  const keyPath = scenario.file("key");
  const certPath = scenario.file("crt");
  openssl("req", "-x509", ...NEW_KEY, "-keyout", keyPath, "-out", certPath, "-days", "1", "-subj", `/CN=${name}`, "-addext", "basicConstraints=critical,CA:TRUE");
  return { cert: readFileSync(certPath, "utf8"), certPath, keyPath };
}

function issue(scenario: Scenario, issuer: Authority, name: string, usage: "serverAuth" | "clientAuth", names: readonly string[]): { cert: string; key: string } {
  const keyPath = scenario.file("key");
  const request = scenario.file("csr");
  const certPath = scenario.file("crt");
  const extensions = scenario.file("ext");
  openssl("req", "-new", ...NEW_KEY, "-keyout", keyPath, "-out", request, "-subj", `/CN=${name}`);
  const lines = ["basicConstraints=CA:FALSE", "keyUsage=digitalSignature", `extendedKeyUsage=${usage}`];
  if (names.length > 0) lines.push(`subjectAltName=${names.join(",")}`);
  writeFileSync(extensions, `${lines.join("\n")}\n`);
  openssl("x509", "-req", "-in", request, "-CA", issuer.certPath, "-CAkey", issuer.keyPath, "-CAcreateserial", "-out", certPath, "-days", "1", "-extfile", extensions);
  return { cert: readFileSync(certPath, "utf8"), key: readFileSync(keyPath, "utf8") };
}

/** An address a certificate may be presented to: loopback is never dialed. */
function routableAddress(): string {
  const found = Object.values(networkInterfaces())
    .flatMap((addresses) => addresses ?? [])
    .find((address) => address.family === "IPv4" && !address.internal && !address.address.startsWith("169.254."));
  assert.ok(found, "the host has a routable address");
  return found.address;
}

/** A `WhoAmIResponse` whose session is `session`, in its protobuf encoding. */
function sessionMessage(session: string): Buffer {
  const text = Buffer.from(session, "utf8");
  assert.ok(text.length < 128, "a one-byte length");
  return Buffer.concat([Buffer.from([0x0a, text.length]), text]);
}

/** Serves `name`, answering every call with that name, to callers `callers` vouches for. */
async function serve(world: SdkCallWorld, name: string, issuer: string, callers: string, id?: string): Promise<void> {
  const scenario = scenarioOf(world);
  const ip = routableAddress();
  const leaf = issue(scenario, named(scenario.authorities, issuer), name, "serverAuth", [`IP:${ip}`, ...(id === undefined ? [] : [`URI:${id}`])]);
  const seen: Server["seen"] = [];
  const server = http2.createSecureServer(
    { key: leaf.key, cert: leaf.cert, ca: named(scenario.authorities, callers).cert, requestCert: true, rejectUnauthorized: true },
    (request, response) => {
      const presented = (request.stream.session!.socket as TLSSocket).getPeerCertificate();
      seen.push({ leaf: presented.raw.toString("base64"), credentialHeader: "authorization" in request.headers || "cookie" in request.headers });
      request.resume();
      response.writeHead(200, { "content-type": "application/proto" });
      response.end(sessionMessage(name));
    },
  );
  const sessions = new Set<http2.ServerHttp2Session>();
  server.on("session", (session) => sessions.add(session));
  server.on("tlsClientError", () => undefined);
  await new Promise<void>((resolve) => server.listen(0, ip, resolve));
  scenario.servers.set(name, {
    address: `${ip}:${(server.address() as AddressInfo).port}`,
    seen,
    close: () => {
      for (const session of sessions) session.destroy();
      server.close();
    },
  });
}

/** Gives `name` a new session over a new certificate, as `holds` says. */
function admit(world: SdkCallWorld, name: string, holds: Holds): void {
  const scenario = scenarioOf(world);
  const issuer = named(scenario.authorities, holds.authority);
  const leaf = issue(scenario, issuer, name, "clientAuth", []);
  scenario.callers.set(name, {
    chainPem: leaf.cert,
    keyPem: holds.ownKey ? leaf.key : issue(scenario, issuer, "another", "clientAuth", []).key,
    trustPem: holds.trust === undefined ? "" : named(scenario.authorities, holds.trust).cert,
    ...(holds.peers === undefined ? {} : { peerSpiffeIds: holds.peers }),
    ...(holds.undeclared === undefined ? {} : { undeclared: holds.undeclared }),
    trust: holds.trust ?? "",
  });
}

function serverOf(world: SdkCallWorld, name: string): Server {
  return named(scenarioOf(world).servers, name);
}

After({ tags: "@sdk-call" }, function (this: SdkCallWorld) {
  const scenario = held.get(this);
  if (scenario === undefined) return;
  for (const server of scenario.servers.values()) server.close();
  rmSync(scenario.directory, { recursive: true, force: true });
});

Given("the authorities {string}, {string} and {string}", function (this: SdkCallWorld, first: string, second: string, third: string) {
  const scenario = scenarioOf(this);
  for (const name of [first, second, third]) scenario.authorities.set(name, authority(scenario, name));
});

Given("the server {string} of {string} requires a client certificate of {string}", async function (this: SdkCallWorld, name: string, issuer: string, callers: string) {
  await serve(this, name, issuer, callers);
});

Given("the server {string} of {string} identified as {string} requires a client certificate of {string}", async function (this: SdkCallWorld, name: string, issuer: string, id: string, callers: string) {
  await serve(this, name, issuer, callers, id);
});

Given("the caller {string} holds a certificate of {string} and trusts {string}", function (this: SdkCallWorld, name: string, issuer: string, trust: string) {
  admit(this, name, { authority: issuer, trust, ownKey: true });
});

Given("the caller {string} holds a certificate of {string}, trusts {string} and expects {string}", function (this: SdkCallWorld, name: string, issuer: string, trust: string, peer: string) {
  admit(this, name, { authority: issuer, trust, peers: [peer], ownKey: true });
});

Given("the caller {string} holds a certificate of {string}, trusts {string} and expects {string} or {string}", function (this: SdkCallWorld, name: string, issuer: string, trust: string, first: string, second: string) {
  admit(this, name, { authority: issuer, trust, peers: [first, second], ownKey: true });
});

Given("the caller {string} holds a certificate of {string}, trusts {string} and expects an empty set of SPIFFE IDs", function (this: SdkCallWorld, name: string, issuer: string, trust: string) {
  admit(this, name, { authority: issuer, trust, peers: [], ownKey: true });
});

Given("the caller {string} holds a certificate of {string}, trusts {string} and states {string} as {string}", function (this: SdkCallWorld, name: string, issuer: string, trust: string, value: string, member: string) {
  admit(this, name, { authority: issuer, trust, undeclared: { [member]: value }, ownKey: true });
});

Given("the caller {string} holds a certificate of {string} with the key of another and trusts {string}", function (this: SdkCallWorld, name: string, issuer: string, trust: string) {
  admit(this, name, { authority: issuer, trust, ownKey: false });
});

Given("the caller {string} holds a certificate of {string} and trusts no authority", function (this: SdkCallWorld, name: string, issuer: string) {
  admit(this, name, { authority: issuer, ownKey: true });
});

// One `WhoAmI` of an SDK; the session's credential offers a header a session
// with a certificate never sends.
When(/^"([^"]*)" asks "([^"]*)" (over plain HTTP )?who they are through the SDK$/, async function (this: SdkCallWorld, name: string, server: string, clear: string | null | undefined) {
  const scenario = scenarioOf(this);
  const { chainPem, keyPem, trustPem, peerSpiffeIds, undeclared } = named(scenario.callers, name);
  const baseUrl = `${clear ? "http" : "https"}://${named(scenario.servers, server).address}`;
  this.answeredSession = undefined;
  this.refusal = undefined;
  try {
    const sdk = await apiBonesSdk(
      {
        credential: async () => ({ subject: name, org: "acme", headers: { authorization: "Bearer of-someone" } }),
        onUnauthenticated: () => {},
        clientIdentity: { chainPem, keyPem, trustPem, ...(peerSpiffeIds === undefined ? {} : { peerSpiffeIds }), ...undeclared },
      },
      { baseUrl },
    );
    this.answeredSession = await sdk.sessionClient.whoAmI();
  } catch (error) {
    this.refusal = error;
  }
});

When("{string} opens a new session with a new certificate of {string}", function (this: SdkCallWorld, name: string, issuer: string) {
  admit(this, name, { authority: issuer, trust: named(scenarioOf(this).callers, name).trust, ownKey: true });
});

Then("{string} is answered by {string}", function (this: SdkCallWorld, _name: string, server: string) {
  assert.equal(this.answeredSession, server, String(this.refusal));
});

Then("{string} is refused with {string}", function (this: SdkCallWorld, name: string, code: string) {
  const refused = this.refusal as Refusal | undefined;
  assert.ok(`${refused?.code} ${refused?.message}`.includes(code), `${name}: ${refused?.code} ${refused?.message}`);
});

Then("{string} is refused as invalid_argument", function (this: SdkCallWorld, name: string) {
  assert.equal((this.refusal as Refusal | undefined)?.connectCode, "invalid_argument", name);
});

Then("the refusal given to {string} quotes no PEM text", function (this: SdkCallWorld, name: string) {
  const said = `${String(this.refusal)} ${(this.refusal as Refusal | undefined)?.message}`;
  assert.ok(this.refusal !== undefined && !said.includes("-----BEGIN"), said);
  for (const line of named(scenarioOf(this).callers, name).keyPem.split("\n")) {
    if (line !== "" && !line.startsWith("-")) assert.ok(!said.includes(line), "the refusal quotes the key");
  }
});

Then("the server {string} saw the certificate of {string} on its last request", function (this: SdkCallWorld, server: string, name: string) {
  const expected = new X509Certificate(named(scenarioOf(this).callers, name).chainPem).raw.toString("base64");
  assert.equal(serverOf(this, server).seen.at(-1)?.leaf, expected);
});

Then("the server {string} saw no authorization or cookie header", function (this: SdkCallWorld, server: string) {
  const { seen } = serverOf(this, server);
  assert.ok(seen.length > 0);
  assert.ok(seen.every((request) => !request.credentialHeader));
});

Then("the server {string} saw {int} requests", function (this: SdkCallWorld, server: string, count: number) {
  assert.equal(serverOf(this, server).seen.length, count);
});

Then("the server {string} saw {int} different certificates", function (this: SdkCallWorld, server: string, count: number) {
  assert.equal(new Set(serverOf(this, server).seen.map((request) => request.leaf)).size, count);
});

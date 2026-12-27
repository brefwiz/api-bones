// SPDX-License-Identifier: MIT
/**
 * `tests/features/connect_operator_peer.feature`, answered through the Node
 * entry of `@brefwiz/api-bones-connect`: a real Connect unary call over
 * `configureNodeConnectTransport({ operatorPeer })` to a real TLS listener,
 * under a fleet host name resolving to an address of this host that is not
 * loopback unless a scenario states another. Nothing about the handshake or the admission is stubbed.
 */

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import type { IncomingHttpHeaders } from "node:http";
import { createSecureServer, type Http2ServerRequest, type ServerHttp2Session } from "node:http2";
import type { AddressInfo } from "node:net";
import { networkInterfaces, tmpdir } from "node:os";
import { join } from "node:path";
import type { TLSSocket } from "node:tls";

import type { DescMethodUnary } from "@bufbuild/protobuf";
import { EmptySchema, StringValueSchema } from "@bufbuild/protobuf/wkt";
import { Code, ConnectError } from "@connectrpc/connect";
import { After, Given, Then, When, World } from "@cucumber/cucumber";

import {
  configureNodeConnectTransport,
  type NodeConnectTransportOptions,
  type OperatorPeer,
} from "@brefwiz/api-bones-connect/node";

import {
  authority,
  bareCertificate,
  expiredAuthority,
  faultyHostLeaf,
  intermediate,
  leaf,
  resolveToLoopback,
  type Authority,
  type Leaf,
} from "./pinned_peer_fixtures.ts";

const FLEET = "origin";
const PATH = "/test.v1.Echo/Call";
const CALL_TIMEOUT_MS = 8000;

const echo = {
  kind: "rpc",
  name: "Call",
  localName: "call",
  parent: { typeName: "test.v1.Echo" },
  methodKind: "unary",
  input: StringValueSchema,
  output: EmptySchema,
  idempotency: 0,
  deprecated: false,
} as unknown as DescMethodUnary<typeof StringValueSchema, typeof EmptySchema>;

/** A CA and what a server under it presents after its leaf. */
type Ca = Authority & { chain: string };

interface Peer {
  port: number;
  connections: number;
  requests: IncomingHttpHeaders[];
  httpVersions: string[];
  fullHandshakes: number;
  resumedHandshakes: number;
  closeAfterCall: boolean;
  close(): void;
}

interface OperatorWorld extends World {
  dir?: string;
  cas?: Map<string, Ca>;
  peers?: Map<string, Peer>;
  operatorPeer?: OperatorPeer;
  httpVersion?: "1.1" | "2";
  unresolve?: () => void;
  transport?: Awaited<ReturnType<typeof configureNodeConnectTransport>>;
  identity?: Leaf;
  calls?: number;
  answers?: string[];
  error?: unknown;
}

function localAddress(): string {
  const found = Object.values(networkInterfaces())
    .flat()
    .find((nic) => nic !== undefined && !nic.internal && nic.family === "IPv4" && !nic.address.startsWith("169.254."));
  assert.ok(found, "this host has no IPv4 address a peer may be reached at");
  return found.address;
}

function workDir(world: OperatorWorld): string {
  world.dir ??= mkdtempSync(join(tmpdir(), "operator-peer-"));
  return world.dir;
}

function cas(world: OperatorWorld): Map<string, Ca> {
  return (world.cas ??= new Map());
}

function ca(world: OperatorWorld, name: string): Ca {
  const found = cas(world).get(name);
  assert.ok(found, `no CA named ${name}`);
  return found;
}

function peer(world: OperatorWorld, name: string): Peer {
  const found = world.peers?.get(name);
  assert.ok(found, `no peer named ${name}`);
  return found;
}

After(function (this: OperatorWorld) {
  this.transport?.close();
  this.unresolve?.();
  for (const running of this.peers?.values() ?? []) running.close();
  if (this.dir !== undefined) rmSync(this.dir, { recursive: true, force: true });
});

Given("the CA {string}", function (this: OperatorWorld, name: string) {
  cas(this).set(name, { ...authority(workDir(this)), chain: "" });
});

function addIntermediate(world: OperatorWorld, name: string, issuer: string, uri?: string, holding?: Ca): void {
  const parent = ca(world, issuer);
  const issued = intermediate(workDir(world), parent, uri, holding);
  cas(world).set(name, { ...issued, chain: readFileSync(issued.cert, "utf8") + parent.chain });
}

Given(
  "an intermediate CA {string} issued by the CA {string}",
  function (this: OperatorWorld, name: string, issuer: string) {
    addIntermediate(this, name, issuer);
  },
);

Given(
  "an intermediate CA {string} naming {string} issued by the CA {string}",
  function (this: OperatorWorld, name: string, uri: string, issuer: string) {
    addIntermediate(this, name, issuer, uri);
  },
);

Given(
  "an intermediate CA {string} holding the name and key of the CA {string}, issued by the CA {string}",
  function (this: OperatorWorld, name: string, of: string, issuer: string) {
    addIntermediate(this, name, issuer, undefined, ca(this, of));
  },
);

async function listen(server: Leaf): Promise<Peer> {
  const https = createSecureServer({ ...server, allowHTTP1: true }, (request, response) => {
    running.requests.push(request.headers);
    running.httpVersions.push(request.httpVersion);
    response.writeHead(200, {
      "content-type": "application/proto",
      ...(running.closeAfterCall && request.httpVersion === "1.1" ? { connection: "close" } : {}),
    });
    response.end();
    if (running.closeAfterCall && request.httpVersion === "2.0") (request as Http2ServerRequest).stream.session?.close();
  });
  const sockets = new Set<TLSSocket>();
  const sessions = new Set<ServerHttp2Session>();
  const running: Peer = {
    port: 0,
    connections: 0,
    requests: [],
    httpVersions: [],
    fullHandshakes: 0,
    resumedHandshakes: 0,
    closeAfterCall: false,
    close: () => {
      https.close();
      for (const session of sessions) session.destroy();
      for (const socket of sockets) socket.destroy();
    },
  };
  https.on("connection", () => {
    running.connections += 1;
  });
  https.on("secureConnection", (socket) => {
    sockets.add(socket);
    if (socket.isSessionReused()) running.resumedHandshakes += 1;
    else running.fullHandshakes += 1;
  });
  https.on("session", (session) => sessions.add(session));
  https.on("tlsClientError", () => {});
  await new Promise<void>((resolve) => https.listen(0, "0.0.0.0", resolve));
  running.port = (https.address() as AddressInfo).port;
  return running;
}

async function start(world: OperatorWorld, name: string, issuer: string, uris: string[], dns: string[]) {
  const signer = ca(world, issuer);
  const issued = leaf(workDir(world), signer, uris, false, dns);
  (world.peers ??= new Map()).set(name, await listen({ cert: issued.cert + signer.chain, key: issued.key }));
}

Given(
  "a fleet peer {string} presenting a certificate for its host name and then the CAs {string}",
  async function (this: OperatorWorld, name: string, offered: string) {
    const authorities = offered.split(",").map((each) => ca(this, each));
    const [signer] = authorities;
    assert.ok(signer, "no CA is offered");
    const issued = leaf(workDir(this), signer, [], false, [FLEET]);
    const cert = issued.cert + authorities.map((each) => readFileSync(each.cert, "utf8")).join("");
    (this.peers ??= new Map()).set(name, await listen({ cert, key: issued.key }));
  },
);

Given(
  "a fleet peer {string} presenting the SPIFFE IDs {string} issued by the CA {string}",
  async function (this: OperatorWorld, name: string, ids: string, issuer: string) {
    await start(this, name, issuer, ids.split(","), []);
  },
);

Given(
  "a fleet peer {string} presenting a certificate for its host name issued by the CA {string}",
  async function (this: OperatorWorld, name: string, issuer: string) {
    await start(this, name, issuer, [], [FLEET]);
  },
);

Given(
  "a fleet peer {string} presenting a host name certificate that {string} under the CA {string}",
  async function (this: OperatorWorld, name: string, fault: string, issuer: string) {
    const served = faultyHostLeaf(workDir(this), ca(this, issuer), fault, FLEET);
    (this.peers ??= new Map()).set(name, await listen(served));
  },
);

function bundleOf(world: OperatorWorld, names: string): string {
  return names
    .split(",")
    .map((name) => readFileSync(ca(world, name).cert, "utf8"))
    .join("");
}

Given(
  "an operator transport for {string} on the server anchor of the CAs {string}",
  function (this: OperatorWorld, serverId: string, names: string) {
    this.operatorPeer = { bundle: bundleOf(this, names), serverId };
  },
);

Given(
  "an operator transport with no server ID on the server anchor of the CAs {string}",
  function (this: OperatorWorld, names: string) {
    this.operatorPeer = { bundle: bundleOf(this, names) };
  },
);

Given(
  "a fleet peer {string} presenting a certificate for the host name {string} issued by the CA {string}",
  async function (this: OperatorWorld, name: string, host: string, issuer: string) {
    await start(this, name, issuer, [], [host]);
  },
);

Given("the operator speaks HTTP {string}", function (this: OperatorWorld, version: string) {
  assert.ok(version === "1.1" || version === "2", `no HTTP version ${version}`);
  this.httpVersion = version;
});

/** How a call is made; an omitted `httpVersion` is the transport's default. */
interface CallShape {
  httpVersion?: "1.1" | "2";
  /** A second identity configured beside `operatorPeer`. */
  second?: Pick<NodeConnectTransportOptions, "tls" | "pinnedPeer">;
}

/** Declares the call replayable, so only the client's own mark holds a refusal to one attempt. */
const REPLAYABLE = {
  schemaVersion: 1,
  methods: [
    {
      rpc: PATH,
      procedure: "unary",
      idempotency: "NO_SIDE_EFFECTS",
      browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
      sensitivity: "SENSITIVE",
      maxEncodedUrlBytes: 0,
    },
  ],
};

/** One call over the scenario's one transport, composed by its first call. */
async function call(
  world: OperatorWorld,
  baseUrl: string,
  headers: Record<string, string>,
  { httpVersion, second }: CallShape = { httpVersion: world.httpVersion },
): Promise<void> {
  assert.ok(world.operatorPeer, "no operator transport given");
  world.unresolve ??= resolveToLoopback(FLEET, localAddress());
  world.calls = (world.calls ?? 0) + 1;
  world.answers ??= [];
  try {
    const transport = world.transport ?? (await configureNodeConnectTransport({
      baseUrl,
      profile: "service",
      ...(httpVersion === undefined ? {} : { httpVersion }),
      ...second,
      policy: REPLAYABLE,
      retry: { initialDelayMs: 0, maxDelayMs: 0 },
      operatorPeer: world.operatorPeer,
    }));
    world.transport = transport;
    const answer = await transport.unary(echo, undefined, CALL_TIMEOUT_MS, headers, { value: "x" });
    world.answers.push(answer.message.$typeName);
  } catch (error) {
    world.error = error;
  }
}

Given("the peer {string} closes each connection after one call", function (this: OperatorWorld, name: string) {
  peer(this, name).closeAfterCall = true;
});

When(
  "the workload calls the fleet peer {string} carrying {string} on the default HTTP version",
  async function (this: OperatorWorld, name: string, header: string) {
    await call(this, `https://${FLEET}:${peer(this, name).port}`, { [header]: "opaque-test-value" }, {});
  },
);

Given(
  "the workload has called the fleet peer {string} {int} times",
  async function (this: OperatorWorld, name: string, times: number) {
    for (let made = 0; made < times; made += 1) {
      await call(this, `https://${FLEET}:${peer(this, name).port}`);
    }
    assert.equal(this.error, undefined, `an earlier call failed: ${String(this.error)}`);
    // The call under test is judged alone; the transport and the handshake counts stay.
    this.calls = 0;
    this.answers = [];
  },
);

Given("the client identity {string}", function (this: OperatorWorld, _name: string) {
  this.identity = leaf(workDir(this), ca(this, "root"), ["spiffe://prod/ns/auth/svc/caller"], false, []);
});

When(
  "the workload calls the peer {string} at a fleet name resolving only to {string}",
  async function (this: OperatorWorld, name: string, address: string) {
    this.unresolve = resolveToLoopback(FLEET, address);
    await call(this, `https://${FLEET}:${peer(this, name).port}`, {});
  },
);

Then("the peer {string} was reached over h2", function (this: OperatorWorld, name: string) {
  assert.deepEqual(peer(this, name).httpVersions, ["2.0"]);
});

Then(
  "the peer {string} completed at least {int} full handshakes and no resumed one",
  function (this: OperatorWorld, name: string, full: number) {
    const { fullHandshakes, resumedHandshakes } = peer(this, name);
    assert.ok(fullHandshakes >= full, `the peer completed ${fullHandshakes} full handshakes`);
    assert.equal(resumedHandshakes, 0);
  },
);

When(
  "the workload calls the fleet peer {string} carrying {string}",
  async function (this: OperatorWorld, name: string, header: string) {
    const url = `https://${FLEET}:${peer(this, name).port}`;
    if (header === "a client presentation") {
      assert.ok(this.identity, "no client identity given");
      const tls = { cert: this.identity.cert, key: this.identity.key, ca: readFileSync(ca(this, "root").cert, "utf8") };
      await call(this, url, {}, { httpVersion: this.httpVersion, second: { tls } });
    } else if (header === "a pinned peer set") {
      assert.ok(this.operatorPeer, "no operator transport given");
      const { bundle, serverId } = this.operatorPeer;
      const pathRule = () => undefined;
      assert.ok(serverId, "a pinned peer set needs the server ID");
      const pinnedPeer = { bundle, peer: serverId, pathRule };
      await call(this, url, {}, { httpVersion: this.httpVersion, second: { pinnedPeer } });
    } else {
      await call(this, url, { [header]: "opaque-test-value" });
    }
  },
);

When(
  "the workload calls the fleet peer {string} over {string}",
  async function (this: OperatorWorld, name: string, scheme: string) {
    await call(this, `${scheme}://${FLEET}:${peer(this, name).port}`, {});
  },
);

When(
  "the workload calls the peer {string} at {string} carrying {string}",
  async function (this: OperatorWorld, name: string, url: string, header: string) {
    const target = url.replace("$PORT", String(peer(this, name).port)).replace(PATH, "");
    await call(this, target, { [header]: "opaque-test-value" });
  },
);

When(
  "the workload calls the peer {string} at {string}",
  async function (this: OperatorWorld, name: string, url: string) {
    const target = url
      .replace("$FLEET", FLEET)
      .replace("$IP", localAddress())
      .replace("$PORT", String(peer(this, name).port))
      .replace(PATH, "");
    await call(this, target, {});
  },
);

Then("every call succeeds", function (this: OperatorWorld) {
  assert.ok(this.calls, "no call was made");
  assert.equal(this.error, undefined, `the call failed: ${String(this.error)}`);
  assert.deepEqual(this.answers, Array(this.calls).fill(EmptySchema.typeName));
});

Then(
  "the peer {string} received the authorization {string} and no other",
  function (this: OperatorWorld, name: string, value: string) {
    const [headers, ...rest] = peer(this, name).requests;
    assert.ok(headers && rest.length === 0, "the peer received exactly one request");
    assert.equal(headers.authorization, value);
    for (const other of ["cookie", "brefwiz-relayed-credential", "x-csrf-token", "proxy-authorization"]) {
      assert.equal(headers[other], undefined, `the peer received ${other}`);
    }
  },
);

const CODES: Record<string, Code> = {
  unavailable: Code.Unavailable,
  failed_precondition: Code.FailedPrecondition,
};

Then(
  "the call is refused with {string} as {string}",
  function (this: OperatorWorld, code: string, status: string) {
    assert.ok(this.error, "the call succeeded, a refusal was expected");
    const error = ConnectError.from(this.error);
    const seen = `${String(error)} (cause codes ${JSON.stringify(causeCodes(error))})`;
    assert.equal(error.code, CODES[status], seen);
    assert.ok(error.rawMessage.startsWith(`${code}:`), seen);
  },
);

/** The `code` of `error` and of each cause under it. */
function causeCodes(error: unknown): unknown[] {
  const codes: unknown[] = [];
  for (let node = error; node instanceof Error && codes.length < 10; node = node.cause) {
    codes.push((node as NodeJS.ErrnoException).code);
  }
  return codes;
}

// Node hands the rule the one chain that follows the first offered issuer.
Then(
  "a host judging every path admits the call and a host judging one path refuses it with {string}",
  function (this: OperatorWorld, code: string) {
    assert.ok(this.error, "the call succeeded, a refusal was expected");
    const error = ConnectError.from(this.error);
    assert.equal(error.code, Code.Unavailable, String(error));
    assert.ok(error.rawMessage.startsWith(`${code}:`), String(error));
    assert.equal(peer(this, "the peer").requests.length, 0);
  },
);

// The chain refusal is the TLS stack's own: OpenSSL names an issuer it could
// not reach.
Then("the call is refused because the anchor does not vouch for the peer", function (this: OperatorWorld) {
  assert.ok(this.error, "the call succeeded, a refusal was expected");
  const error = ConnectError.from(this.error);
  assert.equal(error.code, Code.Unavailable, String(error));
  assert.ok(error.rawMessage.startsWith("PEER_ANCHOR_REFUSED:"), String(error));
  const codes = causeCodes(error);
  assert.ok(
    codes.some((code) => code === "UNABLE_TO_VERIFY_LEAF_SIGNATURE" || code === "UNABLE_TO_GET_ISSUER_CERT_LOCALLY"),
    `expected an unknown-issuer code, got ${JSON.stringify(codes)}: ${String(error)}`,
  );
});

/** This transport judges a second identity when it is composed. */
Then("the second identity is refused", function (this: OperatorWorld) {
  assert.match(String(this.error), /`operatorPeer`, `pinnedPeer` and `tls` are exclusive identity modes/);
});

Then("the call is refused as the client's own verdict", function (this: OperatorWorld) {
  assert.ok(this.error, "the call succeeded, a refusal was expected");
  const error = ConnectError.from(this.error);
  assert.equal(error.code, Code.FailedPrecondition, String(error));
  assert.match(error.rawMessage, /^an operator transport sends no credential but authorization/, String(error));
  assert.equal(error.details.length, 0, "the client's own verdict carries no code");
});

Then("the peer {string} handled no request", function (this: OperatorWorld, name: string) {
  assert.equal(peer(this, name).requests.length, 0);
});

Then(
  "the peer {string} accepted {int} connection(s)",
  function (this: OperatorWorld, name: string, connections: number) {
    assert.equal(peer(this, name).connections, connections);
  },
);

When(
  "the workload builds an operator transport on a server anchor from a bundle holding {string}",
  async function (this: OperatorWorld, content: string) {
    const root = ca(this, "root");
    const certificate = () => leaf(workDir(this), root, ["spiffe://prod/ns/auth/svc/origin"]).cert;
    const bundles: Record<string, () => string> = {
      nothing: () => "",
      "only a leaf certificate": certificate,
      "the CA and a leaf certificate": () => readFileSync(root.cert, "utf8") + certificate(),
      "a certificate with no basicConstraints": () => bareCertificate(workDir(this)),
      "seventeen certificates": () =>
        Array.from({ length: 17 }, () => readFileSync(authority(workDir(this)).cert, "utf8")).join(""),
      "more than 64 KiB": () => readFileSync(root.cert, "utf8") + "#\n".repeat(33 * 1024),
      "the CA and a private key block": () => readFileSync(root.cert, "utf8") + readFileSync(root.key, "utf8"),
      "the CA and a truncated block": () => {
        const pem = readFileSync(root.cert, "utf8");
        return pem + pem.slice(0, pem.length / 2);
      },
      "an intermediate CA without its root": () => readFileSync(intermediate(workDir(this), root).cert, "utf8"),
    };
    const bundle = bundles[content];
    assert.ok(bundle, `the contract names a bundle this step cannot make: ${content}`);
    const operatorPeer = { bundle: bundle(), serverId: "spiffe://prod/ns/auth/svc/origin" };
    try {
      this.transport = await configureNodeConnectTransport({
        baseUrl: `https://${FLEET}`,
        profile: "service",
        operatorPeer,
      });
    } catch (error) {
      this.error = error;
    }
  },
);

Given("the CA {string} that expired in 2001", function (this: OperatorWorld, name: string) {
  cas(this).set(name, { ...expiredAuthority(workDir(this)), chain: "" });
});

Then("the operator's bundle is refused", function (this: OperatorWorld) {
  const error = ConnectError.from(this.error);
  assert.equal(error.code, Code.FailedPrecondition, String(this.error));
  assert.ok(error.rawMessage.startsWith("UNUSABLE_ANCHOR:"), String(this.error));
});

Then("the operator's SPIFFE ID is refused", function (this: OperatorWorld) {
  const refused = this.error as { name?: string; kind?: string } | undefined;
  assert.equal(refused?.name, "SpiffeError", String(this.error));
  assert.equal(refused?.kind, "invalid_peer_id", String(this.error));
});

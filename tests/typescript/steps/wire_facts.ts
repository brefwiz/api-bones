// SPDX-License-Identifier: MIT
/**
 * The TypeScript half of `tests/features/connect_wire_facts.feature`.
 *
 * Every call goes through the generated test-service SDK over its Node
 * exchange, and the facts are read from `BonesError.wire`. The peers are the
 * `fault-peer` program named by `FAULT_PEER`, one process per scenario that
 * needs one; their certificates are minted when it starts.
 */

import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { createServer, type AddressInfo } from "node:net";
import { createInterface } from "node:readline";

import { After, Given, Then, When, World, type DataTable } from "@cucumber/cucumber";
import { BonesError, wireFactsLine, type WireErrorCode, type WireFacts, type WireStage } from "@brefwiz/api-bones-sdk-runtime";
import { apiBonesSdk, type ApiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

import { routableAddress } from "../../sdk-call/typescript/steps/routable_address.ts";

const CALLER_SPIFFE_ID = "spiffe://test.local/caller";

/** A call that has not finished by now never will. */
const STEP = { timeout: 30_000 };

interface WireWorld extends World {
  /** Whether the last call succeeded. */
  succeeded?: boolean;
  /** Read by the lane's shared "the call is refused as {string}" step. */
  refusedAs?: string;
  /** The `ErrorInfo` details of the aborted call. */
  readInfos?: BonesError["call"]["infos"];
  /** What the call to a peer the caller cannot authenticate raised. */
  unauthenticated?: unknown;
}

/** What a running `fault-peer` stated, and the requests its peers have read. */
interface Peers {
  child: ChildProcess;
  caPem: string;
  /** A CA that issued nothing. */
  strangerPem: string;
  certPem: string;
  keyPem: string;
  notAfter: number;
  ports: ReadonlyMap<string, number>;
  /** Resolves when the peer failing as `fault` has read a request to its end. */
  requestRead(fault: string): Promise<void>;
}

interface State {
  peers?: Peers;
  baseUrl?: string;
  address?: string;
  port?: number;
  /** Whether the caller trusts only the CA that issued nothing. */
  distrusting?: boolean;
  /** The fault of the peer under call. */
  fault?: string;
  sdk?: ApiBonesSdk;
  stream?: AsyncIterator<unknown>;
  failure?: BonesError;
  given?: WireFacts;
  /** The log line rendered from `given`. */
  line?: string;
}

const states = new WeakMap<World, State>();

function stateOf(world: World): State {
  const state = states.get(world) ?? {};
  states.set(world, state);
  return state;
}

After(function (this: World) {
  states.get(this)?.peers?.child.kill();
});

async function startPeers(address: string): Promise<Peers> {
  const program = process.env.FAULT_PEER;
  assert.ok(program, "FAULT_PEER names the fault-peer program");
  const child = spawn(program, [address], { stdio: ["ignore", "pipe", "inherit"] });
  const pems = new Map<string, string>();
  const ports = new Map<string, number>();
  const unclaimed = new Map<string, number>();
  const waiting = new Map<string, (() => void)[]>();
  let notAfter: number | undefined;
  let block: { name: string; lines: string[] } | undefined;

  await new Promise<void>((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code, signal) => reject(new Error(`fault-peer stopped before it was ready: ${code ?? signal}`)));
    createInterface({ input: child.stdout }).on("line", (line) => {
      if (block !== undefined) {
        block.lines.push(line);
        if (line.startsWith("-----END ")) {
          pems.set(block.name, `${block.lines.join("\n")}\n`);
          block = undefined;
        }
        return;
      }
      const [word, first = "", second = ""] = line.split(" ");
      if (word === "ca_pem" || word === "stranger_pem" || word === "caller_cert_pem" || word === "caller_key_pem") block = { name: word, lines: [] };
      else if (word === "caller_not_after") notAfter = Number(first);
      else if (word === "port") ports.set(first, Number(second));
      else if (word === "ready") resolve();
      else if (word === "read") {
        const next = waiting.get(first)?.shift();
        if (next === undefined) unclaimed.set(first, (unclaimed.get(first) ?? 0) + 1);
        else next();
      }
    });
  });

  const pem = (name: string): string => {
    const found = pems.get(name);
    assert.ok(found, `fault-peer printed ${name}`);
    return found;
  };
  assert.ok(notAfter !== undefined, "fault-peer printed caller_not_after");
  return {
    child,
    caPem: pem("ca_pem"),
    strangerPem: pem("stranger_pem"),
    certPem: pem("caller_cert_pem"),
    keyPem: pem("caller_key_pem"),
    notAfter,
    ports,
    requestRead: (fault) => {
      const count = unclaimed.get(fault) ?? 0;
      if (count > 0) {
        unclaimed.set(fault, count - 1);
        return Promise.resolve();
      }
      return new Promise((resolve) => waiting.set(fault, [...(waiting.get(fault) ?? []), resolve]));
    },
  };
}

function dial(state: State, scheme: string, address: string, port: number): void {
  state.address = address;
  state.port = port;
  state.baseUrl = `${scheme}://${address}:${port}`;
}

/** A step that serves `fault` and points the caller at it. */
function peer(fault: string) {
  return async function (this: World): Promise<void> {
    const state = stateOf(this);
    const address = routableAddress();
    state.peers = await startPeers(address);
    const port = state.peers.ports.get(fault);
    assert.ok(port, `fault-peer serves ${fault}`);
    state.fault = fault;
    dial(state, "https", address, port);
  };
}

Given("a TLS 1.3 peer that resets the connection once it has read the request", STEP, peer("reset"));
Given("a TLS 1.3 peer that answers one call and resets the connection on the next", STEP, peer("reset-second"));
Given("a TLS 1.2 peer that refuses the client certificate during the handshake", STEP, peer("refuse-tls12"));
Given("a TLS 1.3 peer that refuses the client certificate after its own Finished", STEP, peer("refuse-tls13"));
Given("a TLS 1.3 peer that sends one stream item and then resets the stream", STEP, peer("reset-after-item"));
Given("a TLS 1.3 peer that sends a response head and then resets the stream", STEP, peer("reset-after-head"));
Given("a TLS 1.3 peer that denies every call", STEP, peer("deny"));
Given("a TLS 1.3 peer behind a gateway that times out with HTTP 504", STEP, async function (this: World) {
  await peer("gateway-timeout").call(this);
});
Given("a TLS 1.3 peer that reads the request and never answers", STEP, async function (this: World) {
  await peer("hang").call(this);
});

Given("a TLS 1.3 peer whose issuer the caller does not trust", STEP, async function (this: World) {
  stateOf(this).distrusting = true;
  await peer("deny").call(this);
});
Given("a TLS 1.3 peer whose certificate names another address", STEP, async function (this: World) {
  await peer("misnamed").call(this);
});

// The caller holds its identity, as for every peer: a public call without one is
// the host's `fetch`, which states no socket facts.
Given("a port nothing listens on", STEP, async function (this: World) {
  const state = stateOf(this);
  const address = routableAddress();
  state.peers = await startPeers(address);
  const server = createServer();
  await new Promise<void>((resolve) => server.listen(0, address, resolve));
  const { port } = server.address() as AddressInfo;
  await new Promise((resolve) => server.close(resolve));
  dial(state, "https", address, port);
});

Given("an in-fleet peer named over cleartext HTTP", function (this: World) {
  stateOf(this).baseUrl = "http://billing.prod.svc:8080";
});

/** The SDK of this scenario, so a second call can ride the first's connection. */
async function sdkOf(state: State): Promise<ApiBonesSdk> {
  assert.ok(state.baseUrl, "a Given named the peer");
  const { peers } = state;
  state.sdk ??= await apiBonesSdk(
    {
      credential: async () => ({ subject: "caller", org: "acme", headers: {} }),
      onUnauthenticated: () => {},
      ...(peers === undefined ? {} : { clientIdentity: { chainPem: peers.certPem, keyPem: peers.keyPem, trustPem: state.distrusting ? peers.strangerPem : peers.caPem } }),
    },
    { baseUrl: state.baseUrl },
  );
  return state.sdk;
}

/** Records how `work` ended; a failure that is not a `BonesError` fails the step. */
async function outcome(world: WireWorld, work: () => Promise<unknown>): Promise<void> {
  const state = stateOf(world);
  try {
    await work();
    state.failure = undefined;
    world.succeeded = true;
    world.refusedAs = undefined;
  } catch (error) {
    assert.ok(error instanceof BonesError, String(error));
    state.failure = error;
    world.succeeded = false;
    world.refusedAs = error.code;
  }
}

// `OpenSession` states no idempotency, so the SDK never replays a request the
// peer has read.
When("the caller calls the peer", STEP, async function (this: WireWorld) {
  await outcome(this, async () => (await sdkOf(stateOf(this))).sessionClient.openSession());
});

When("the caller calls a peer it cannot authenticate", STEP, async function (this: WireWorld) {
  const sdk = await sdkOf(stateOf(this));
  try {
    this.unauthenticated = await sdk.sessionClient.openSession();
  } catch (error) {
    this.unauthenticated = error;
  }
});

Then("the certificate is refused as {string}", function (this: WireWorld, fault: string) {
  const { wire } = this.unauthenticated as BonesError;
  assert.ok(wire, String(this.unauthenticated));
  const line = wireFactsLine(wire);
  assert.equal(wire.certificate, fault, line);
  assert.ok(line.split(" ").includes(`certificate=${fault}`), line);
});

Given("the caller's first call to the peer succeeded", STEP, async function (this: WireWorld) {
  await outcome(this, async () => (await sdkOf(stateOf(this))).sessionClient.openSession());
  assert.equal(this.succeeded, true, `the first call succeeds: ${stateOf(this).failure?.message}`);
});

When("the caller calls the peer and aborts once the peer has read the request", STEP, async function (this: WireWorld) {
  const state = stateOf(this);
  const { peers, fault } = state;
  assert.ok(peers && fault, "a Given started the peer");
  const sdk = await sdkOf(state);
  const abort = new AbortController();
  const call = outcome(this, () => sdk.sessionClient.openSession({ signal: abort.signal }));
  await peers.requestRead(fault);
  abort.abort();
  await call;
  this.readInfos = stateOf(this).failure?.call.infos;
});

Given("the caller opens a server stream to the peer", STEP, async function (this: World) {
  const state = stateOf(this);
  state.stream = (await sdkOf(state)).eventsClient.watch(2)[Symbol.asyncIterator]();
});

// The stream opens with its first read.
Given("the caller reads one item", STEP, async function (this: World) {
  const { stream } = stateOf(this);
  assert.ok(stream, "a stream was opened");
  assert.equal((await stream.next()).done, false);
});

When("the caller reads past it", STEP, async function (this: WireWorld) {
  const { stream } = stateOf(this);
  assert.ok(stream, "a stream was opened");
  await outcome(this, () => stream.next());
  assert.equal(this.succeeded, false, "the stream did not fail");
});

function failureOf(world: World): BonesError {
  const { failure } = stateOf(world);
  assert.ok(failure, "the call did not fail");
  return failure;
}

Then("the call fails with the Connect code {string}", function (this: World, code: string) {
  const failure = failureOf(this);
  assert.equal(failure.connectCode, code, `${failure.code} ${failure.message}`);
});

Then("the call's ErrorInfo details have codes {string}", function (this: WireWorld, codes: string) {
  assert.equal(this.readInfos?.map((info) => info.code).join(","), codes);
});

Then("the failure message is {string}", function (this: World, message: string) {
  assert.equal(failureOf(this).message, message);
});

Then("the failure carries no socket facts", function (this: World) {
  assert.equal(failureOf(this).wire, undefined);
});

Then("the failure's hop headers are exactly", function (this: World, table: DataTable) {
  const failure = failureOf(this);
  const stated = Object.fromEntries((failure.wire?.hopHeaders ?? []).map(({ name, value }) => [name, value]));
  assert.deepEqual(stated, table.rowsHash(), `${failure.code} ${failure.message}`);
  for (const secret of ["authorization", "cookie", "set-cookie"]) assert.ok(!(secret in stated), `${secret} is a hop header`);
});

/** The `| name | value |` rows of a step. */
function rows(table: DataTable): Record<string, string> {
  const found = table.rowsHash();
  assert.equal(Object.keys(found).length, table.raw().length, "a fact is listed twice");
  return found;
}

function callerIdentity(peers: Peers) {
  return {
    spiffeId: CALLER_SPIFFE_ID,
    leafSha256: createHash("sha256").update(new X509Certificate(peers.certPem).raw).digest("hex"),
    notAfter: new Date(peers.notAfter * 1000),
  };
}

/** The members of `WireFacts` each listed fact stands for. */
const MEMBERS: Readonly<Record<string, readonly (keyof WireFacts)[]>> = {
  remote: ["remoteAddress", "remotePort"],
  stage: ["stage"],
  tls_version: ["tlsVersion"],
  alpn: ["alpn"],
  bytes_written: ["bytesWritten"],
  bytes_read: ["bytesRead"],
  error_code: ["errorCode"],
  presented: ["presented"],
  certificate: ["certificate"],
};

Then("the socket facts are exactly", function (this: World, table: DataTable) {
  const expected = rows(table);
  const state = stateOf(this);
  const failure = failureOf(this);
  const { wire } = failure;
  assert.ok(wire, `the failure carries no socket facts: ${failure.code} ${failure.message}`);

  const listed = Object.keys(expected).flatMap((name) => {
    const members = MEMBERS[name];
    assert.ok(members, `an unknown fact: ${name}`);
    return members;
  });
  const stated = Object.entries(wire)
    .filter(([, value]) => value !== undefined)
    .map(([member]) => member);
  assert.deepEqual(stated.sort(), [...listed].sort(), wireFactsLine(wire));

  if (expected.remote !== undefined) {
    assert.equal(expected.remote, "the peer");
    assert.deepEqual([wire.remoteAddress, wire.remotePort], [state.address, state.port]);
  }
  assert.ok(expected.stage?.split(" or ").includes(wire.stage), wireFactsLine(wire));
  assert.equal(wire.tlsVersion, expected.tls_version);
  assert.equal(wire.alpn, expected.alpn);
  for (const [name, bytes] of [["bytes_written", wire.bytesWritten], ["bytes_read", wire.bytesRead]] as const) {
    if (expected[name] === undefined) continue;
    assert.equal(expected[name], "positive");
    assert.ok(bytes !== undefined && bytes > 0, `${name}: ${bytes}`);
  }
  assert.equal(wire.errorCode, expected.error_code, wireFactsLine(wire));
  if (expected.presented !== undefined) {
    assert.equal(expected.presented, "the caller identity");
    assert.ok(state.peers, "a Given started the peer");
    assert.deepEqual({ ...wire.presented }, callerIdentity(state.peers));
  }
});

Given("the socket facts", function (this: World, table: DataTable) {
  const row = rows(table);
  const text = (name: string): string => {
    const found = row[name];
    assert.ok(found !== undefined, `the fact ${name} is stated`);
    return found;
  };
  const remote = text("remote");
  const colon = remote.lastIndexOf(":");
  stateOf(this).given = {
    remoteAddress: remote.slice(0, colon),
    remotePort: Number(remote.slice(colon + 1)),
    stage: text("stage") as WireStage,
    tlsVersion: text("tls_version") as "TLSv1.3",
    alpn: text("alpn"),
    bytesWritten: Number(text("bytes_written")),
    bytesRead: Number(text("bytes_read")),
    errorCode: text("error_code") as WireErrorCode,
    presented: { spiffeId: text("spiffe_id"), leafSha256: text("leaf_sha256"), notAfter: new Date(text("not_after")) },
  };
});

When("the facts are rendered as a log line", function (this: World) {
  const state = stateOf(this);
  assert.ok(state.given, "no facts given");
  state.line = wireFactsLine(state.given);
});

Then("their log line is", function (this: World, line: string) {
  assert.equal(stateOf(this).line, line.trim());
});

Then("the log line of the failure states its facts in the same order", function (this: World) {
  const state = stateOf(this);
  const { wire } = failureOf(this);
  assert.ok(wire && state.peers, "the failure carries socket facts");
  const expected = [
    `remote=${state.address}:${state.port}`,
    "stage=after_request_write",
    "tls_version=TLSv1.3",
    "alpn=h2",
    `bytes_written=${wire.bytesWritten}`,
    `bytes_read=${wire.bytesRead}`,
    "error_code=connection_reset",
    `spiffe_id=${CALLER_SPIFFE_ID}`,
    `leaf_sha256=${callerIdentity(state.peers).leafSha256}`,
    "not_after=2090-01-01T00:00:00Z",
  ].join(" ");
  assert.equal(wireFactsLine(wire), expected);
});

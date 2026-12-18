// SPDX-License-Identifier: MIT
/**
 * `tests/features/connect_public_write.feature`, answered through the browser
 * entry of `@brefwiz/api-bones-connect`, where the public write transport lives.
 */

import assert from "node:assert/strict";

import { create, createFileRegistry, type DescMethodUnary } from "@bufbuild/protobuf";
import { FieldDescriptorProto_Type, FileDescriptorProtoSchema } from "@bufbuild/protobuf/wkt";
import { Code, ConnectError } from "@connectrpc/connect";
import { Given, Then, When, World } from "@cucumber/cucumber";

import { publicWriteProof } from "@brefwiz/api-bones-connect";
import { createPlatformClient, createPublicWriteTransport } from "@brefwiz/api-bones-connect/web";

/** One request as the lane received it. */
interface Sent {
  url: string;
  method: string;
  credentials: string;
  headers: Headers;
  body: Record<string, string>;
}

const JOIN = "/pkg.v1.PublicService/Join";
const ORGANIZATION = "acme";
/** The width of the time bucket a proof names. */
const BUCKET_SECONDS = 300;

interface WriteWorld extends World {
  base: string;
  policy: unknown;
  /** Headers the caller sets on the call, whatever the lane should see. */
  callerHeaders: Record<string, string>;
  /** What the lane answers to each request, in order; the last answer repeats. */
  answers: Array<() => Response>;
  unreachable: boolean;
  sent: Sent[];
  /** The organization the caller's request names; empty names none. */
  organization: string;
  /** The idempotency key the caller puts in its request, if any. */
  callerKey: string | undefined;
  failure: ConnectError | undefined;
  /** The call goes through a platform client built over the transport, not the transport itself. */
  platform: boolean;
}

const file = createFileRegistry(
  create(FileDescriptorProtoSchema, {
    name: "pkg/v1/public.proto",
    package: "pkg.v1",
    syntax: "proto3",
    messageType: [
      {
        name: "JoinRequest",
        field: ["organization_id", "idempotency_key"].map((name, index) => ({
          name,
          number: index + 1,
          jsonName: name.replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase()),
          type: FieldDescriptorProto_Type.STRING,
          label: 1,
        })),
      },
      { name: "JoinResponse" },
    ],
    service: [
      {
        name: "PublicService",
        method: ["Join", "Status"].map((name) => ({
          name,
          inputType: ".pkg.v1.JoinRequest",
          outputType: ".pkg.v1.JoinResponse",
        })),
      },
    ],
  }),
);
const service = file.getService("pkg.v1.PublicService")!;

const CODES: Record<string, Code> = {
  permission_denied: Code.PermissionDenied,
  invalid_argument: Code.InvalidArgument,
  unavailable: Code.Unavailable,
  failed_precondition: Code.FailedPrecondition,
};

function method(name: string): DescMethodUnary {
  return service.method[name.charAt(0).toLowerCase() + name.slice(1)] as DescMethodUnary;
}

function entry(rpc: string, publicWrite?: Record<string, unknown>) {
  return {
    rpc,
    procedure: "unary",
    idempotency: "NON_IDEMPOTENT",
    browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
    sensitivity: "SENSITIVE",
    maxEncodedUrlBytes: 4096,
    ...(publicWrite ? { publicWrite } : {}),
  };
}

function policy(publicWrite?: Record<string, unknown>, beside: unknown[] = [], schemaVersion = 3): unknown {
  return { schemaVersion, methods: [entry(JOIN, publicWrite), ...beside] };
}

const orgField = { name: "organization_id", jsonName: "organizationId", number: 1 };
const idempotencyKeyField = { name: "idempotency_key", jsonName: "idempotencyKey", number: 2 };

const trusted = { kind: "SIGNAL", orgField, idempotencyKeyField, difficultyBits: 4 };
const tokenRead = { kind: "TOKEN_READ", orgField };

const ok = (): Response =>
  new Response("{}", { status: 200, headers: { "content-type": "application/json" } });

/** `PublicWriteProofRequired { difficulty_bits: bits, server_time_unix: 600 }` as a Connect error body. */
const demand = (bits = 4): Response =>
  new Response(
    JSON.stringify({
      code: "failed_precondition",
      message: "proof required",
      details: [
        {
          type: "envelope.v1.PublicWriteProofRequired",
          value: Buffer.from([0x08, bits, 0x10, 0xd8, 0x04]).toString("base64").replace(/=+$/, ""),
        },
      ],
    }),
    { status: 400, headers: { "content-type": "application/json" } },
  );

const refusal = (code: string): Response =>
  new Response(JSON.stringify({ code, message: "refused" }), {
    status: 403,
    headers: { "content-type": "application/json" },
  });

function serve(world: WriteWorld): typeof fetch {
  return async (input, init) => {
    if (world.unreachable) throw new TypeError("Failed to fetch");
    world.sent.push({
      url: typeof input === "string" ? input : input instanceof URL ? input.href : input.url,
      method: init?.method ?? "GET",
      credentials: init?.credentials ?? "",
      headers: new Headers(init?.headers),
      // The transport hands fetch its JSON body as encoded bytes.
      body: JSON.parse(new TextDecoder().decode(init?.body as Uint8Array)) as Record<string, string>,
    });
    return world.answers[Math.min(world.sent.length, world.answers.length) - 1]!();
  };
}

function lane(world: WriteWorld, base: string, publicWrite?: Record<string, unknown>): void {
  world.base = base;
  world.policy = policy(publicWrite);
  world.callerHeaders = {};
  world.answers = [ok];
  world.unreachable = false;
  world.sent = [];
  world.failure = undefined;
  world.platform = false;
  world.callerKey = undefined;
  world.organization = ORGANIZATION;
}

Given(
  "a public write transport for {string} whose caller also sets a session credential",
  function (this: WriteWorld, base: string) {
    lane(this, base, trusted);
    this.callerHeaders = {
      authorization: "Bearer session-bearer",
      cookie: "session=secret",
      "proxy-authorization": "Basic secret",
      "x-csrf-token": "csrf",
      "brefwiz-relayed-credential": "relayed",
    };
  },
);

Given("the caller also sets the header {string} to {string}", function (this: WriteWorld, name: string, value: string) {
  this.callerHeaders[name] = value;
});

Given(
  "a public write transport for {string} whose caller chose the idempotency key {string}",
  function (this: WriteWorld, base: string, key: string) {
    lane(this, base, trusted);
    this.callerKey = key;
  },
);

Given(
  "a public write transport for {string} whose caller names no organization",
  function (this: WriteWorld, base: string) {
    lane(this, base, trusted);
    this.organization = "";
  },
);

Given(
  "a public write transport for {string} whose policy declares {string} as an ordinary write",
  function (this: WriteWorld, base: string, name: string) {
    assert.equal(name, "Join", "the contract calls one method");
    lane(this, base);
  },
);

Given(
  "a public write transport for {string} whose policy declares schema version {int}",
  function (this: WriteWorld, base: string, version: number) {
    lane(this, base, trusted);
    this.policy = policy(trusted, [], version);
  },
);

Given(
  "a public write transport for {string} whose lane demands a proof the first time",
  function (this: WriteWorld, base: string) {
    lane(this, base, trusted);
    this.answers = [() => demand(), ok];
  },
);

// A third attempt would succeed, so a second retry cannot pass unnoticed.
Given(
  "a public write transport for {string} whose lane demands a proof the first two times",
  function (this: WriteWorld, base: string) {
    lane(this, base, trusted);
    this.answers = [() => demand(), () => demand(), ok];
  },
);

Given(
  "a public write transport for {string} whose lane demands a proof of {int} bits at unix time {int}",
  function (this: WriteWorld, base: string, bits: number, at: number) {
    assert.equal(at, 600, "the scripted demands name unix time 600");
    lane(this, base, trusted);
    this.answers = [() => demand(bits), ok];
  },
);

Given(
  "a public write transport for {string} whose public write is a token read",
  function (this: WriteWorld, base: string) {
    lane(this, base, tokenRead);
  },
);

Given(
  "a public write transport for {string} whose token read is demanded a proof the first time",
  function (this: WriteWorld, base: string) {
    lane(this, base, tokenRead);
    this.answers = [() => demand(), ok];
  },
);

Given(
  "a public write transport for {string} whose public write declares {int} bits",
  function (this: WriteWorld, base: string, bits: number) {
    lane(this, base, { ...trusted, difficultyBits: bits });
  },
);

Given(
  "a public write transport for {string} whose {string} public write declares no idempotency key",
  function (this: WriteWorld, base: string, kind: string) {
    lane(this, base, { kind, orgField, difficultyBits: 4 });
  },
);

Given(
  "a public write transport for {string} whose policy also declares the token read {string}",
  function (this: WriteWorld, base: string, name: string) {
    lane(this, base, trusted);
    this.policy = policy(trusted, [entry(`/pkg.v1.PublicService/${name}`, tokenRead)]);
  },
);

Given(
  "a public write transport for {string} whose lane refuses with {string}",
  function (this: WriteWorld, base: string, code: string) {
    lane(this, base, trusted);
    this.answers = [() => refusal(code)];
  },
);

Given(
  "a public write transport for {string} whose public write names no organization",
  function (this: WriteWorld, base: string) {
    lane(this, base, { kind: "SIGNAL", idempotencyKeyField, difficultyBits: 4 });
  },
);

Given(
  "a public write transport for {string} whose lane is unreachable",
  function (this: WriteWorld, base: string) {
    lane(this, base, trusted);
    this.unreachable = true;
  },
);

Given("it is used through a platform client", function (this: WriteWorld) {
  this.platform = true;
});

async function call(world: WriteWorld, name: string): Promise<void> {
  const transport = createPublicWriteTransport({
    baseUrl: world.base,
    policy: world.policy,
    fetch: serve(world),
  });
  const key = world.callerKey === undefined ? {} : { idempotencyKey: world.callerKey };
  try {
    if (world.platform) {
      const client = createPlatformClient(service, transport, world.policy as never) as unknown as Record<
        string,
        (request: unknown, options: { headers: Record<string, string> }) => Promise<unknown>
      >;
      await client[name.charAt(0).toLowerCase() + name.slice(1)]!(
        { organizationId: world.organization, ...key },
        { headers: world.callerHeaders },
      );
    } else {
      await transport.unary(
        method(name),
        undefined,
        undefined,
        new Headers(world.callerHeaders),
        create(method(name).input, { organizationId: world.organization, ...key }),
      );
    }
  } catch (error) {
    world.failure = ConnectError.from(error);
  }
}

function first(world: WriteWorld): Sent {
  const request = world.sent[0];
  assert.ok(request, "the lane saw no request");
  return request;
}

When("it calls {string}", async function (this: WriteWorld, name: string) {
  await call(this, name);
});

// The browser transport reads its policy on the first call, so building it includes one.
When("it builds the public write transport", async function (this: WriteWorld) {
  await call(this, "Join");
});

Then("the transport is refused for an unsupported schema", function (this: WriteWorld) {
  assert.ok(this.failure, "the transport was not refused");
  assert.equal((this.failure.cause as { code?: unknown } | undefined)?.code, "UNSUPPORTED_POLICY_SCHEMA");
});

Then("the write request carries the header {string} set to {string}", function (this: WriteWorld, name: string, value: string) {
  assert.equal(first(this).headers.get(name), value);
});

Then("the write request carries no {string} header", function (this: WriteWorld, name: string) {
  assert.ok(!first(this).headers.has(name), `${name} was sent`);
});

Then("the write request is a POST to {string}", function (this: WriteWorld, url: string) {
  assert.equal(first(this).method, "POST");
  assert.equal(first(this).url, url);
});

Then("the write request sends no credentials", function (this: WriteWorld) {
  assert.equal(first(this).credentials, "omit");
  for (const name of ["cookie", "proxy-authorization"]) {
    assert.ok(name in this.callerHeaders, `the caller set no ${name}`);
    assert.ok(!first(this).headers.has(name), `${name} was sent`);
  }
});

Then("the write request carries a proof of work", async function (this: WriteWorld) {
  const sent = first(this);
  const proof = sent.headers.get("public-write-proof") ?? "";
  assert.match(proof, /^v1\.\d+\.[A-Za-z0-9_-]+\.$/);
  const expected = await publicWriteProof({
    rpc: JOIN,
    organization: ORGANIZATION,
    idempotencyKey: sent.body.idempotencyKey ?? "",
    // What `trusted` declares.
    difficultyBits: trusted.difficultyBits,
    nowUnix: Number(proof.split(".")[1]) * BUCKET_SECONDS,
  });
  assert.equal(proof, expected);
});

Then("the write request carries no proof of work", function (this: WriteWorld) {
  assert.ok(!first(this).headers.has("public-write-proof"));
});

Then("the write request carries no idempotency key", function (this: WriteWorld) {
  assert.equal(first(this).body.idempotencyKey, undefined);
});

Then("the write request carries the idempotency key {string}", function (this: WriteWorld, key: string) {
  assert.equal(first(this).body.idempotencyKey, key);
});

Then(
  "the retried request carries the core's proof of {int} bits at unix time {int}",
  async function (this: WriteWorld, bits: number, at: number) {
    const retried = this.sent[1];
    assert.ok(retried, "the request was not retried");
    const expected = await publicWriteProof({
      rpc: JOIN,
      organization: ORGANIZATION,
      idempotencyKey: retried.body.idempotencyKey ?? "",
      difficultyBits: bits,
      nowUnix: at,
    });
    assert.equal(retried.headers.get("public-write-proof"), expected);
  },
);

Then(
  "the write request carries no {string}, {string} or {string} header",
  function (this: WriteWorld, one: string, two: string, three: string) {
    for (const name of [one, two, three]) {
      assert.ok(!first(this).headers.has(name), `${name} was sent`);
    }
  },
);

Then(
  "the lane saw the request {int} times with one idempotency key",
  function (this: WriteWorld, times: number) {
    assert.equal(this.sent.length, times);
    const keys = new Set(this.sent.map((request) => request.body.idempotencyKey));
    assert.equal(keys.size, 1);
    assert.match([...keys][0] ?? "", /^[A-Za-z0-9_-]{22}$/);
  },
);

Then(
  "the lane saw the request {int} times with no idempotency key",
  function (this: WriteWorld, times: number) {
    assert.equal(this.sent.length, times);
    for (const request of this.sent) assert.equal(request.body.idempotencyKey, undefined);
  },
);

Then("the lane saw no request", function (this: WriteWorld) {
  assert.equal(this.sent.length, 0);
});

Then("the write call succeeded", function (this: WriteWorld) {
  assert.equal(this.failure, undefined);
});

Then("the write call failed with {string}", function (this: WriteWorld, code: string) {
  assert.ok(this.failure, "the call did not fail");
  assert.equal(this.failure.code, CODES[code]);
});

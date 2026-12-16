// SPDX-License-Identifier: MIT
/**
 * The TypeScript half of `tests/features/connect_public_write_core.feature`.
 *
 * Every answer comes from the Rust core, through the wasm the package ships.
 */

import assert from "node:assert/strict";

import { Given, Then, When, World } from "@cucumber/cucumber";

import {
  publicWriteKey,
  publicWritePolicy,
  publicWriteProof,
  publicWriteProofDemand,
  type PublicWritePolicyIndex,
} from "@brefwiz/api-bones-connect";

interface PublicWriteWorld extends World {
  submission?: { rpc: string; organization: string; key: string };
  header?: string;
  refusal?: { connectCode: string; type: string; value: Uint8Array };
  clock?: { before: number; after: number };
  demand?: { difficultyBits: number; serverTimeUnix: number };
  keys?: string[];
  policyMethods?: Array<{ rpc: string; procedure: string; publicWrite: Record<string, unknown> }>;
  policySchema?: number;
  policyIndex?: PublicWritePolicyIndex;
  policyRefusal?: unknown;
}

const BOOK = "/x.v1.Public/Book";

function field(jsonName: string, number: number) {
  return { name: jsonName, jsonName, number };
}

Given(
  "a public write to {string} for organization {string} with key {string}",
  function (this: PublicWriteWorld, rpc: string, organization: string, key: string) {
    this.submission = { rpc, organization, key };
  },
);

When("the core proves it with {int} bits at unix time {int}", async function (this: PublicWriteWorld, bits: number, now: number) {
  assert.ok(this.submission, "no public write given");
  this.header = await publicWriteProof({
    rpc: this.submission.rpc,
    organization: this.submission.organization,
    idempotencyKey: this.submission.key,
    difficultyBits: bits,
    nowUnix: now,
  });
});

When("the core proves it with {int} bits and no time", async function (this: PublicWriteWorld, bits: number) {
  assert.ok(this.submission, "no public write given");
  const before = Math.floor(Date.now() / 1000);
  this.header = await publicWriteProof({
    rpc: this.submission.rpc,
    organization: this.submission.organization,
    idempotencyKey: this.submission.key,
    difficultyBits: bits,
  });
  this.clock = { before, after: Math.floor(Date.now() / 1000) };
});

Then("there is no proof header", function (this: PublicWriteWorld) {
  assert.equal(this.header, "");
});

Then("the proof header names the current bucket of {int} seconds", function (this: PublicWriteWorld, seconds: number) {
  assert.ok(this.clock, "no proof was made against the clock");
  const bucket = Number(this.header?.split(".")[1]);
  assert.ok(bucket >= Math.floor(this.clock.before / seconds) && bucket <= Math.floor(this.clock.after / seconds), this.header);
});

Then("the proof header is {string}", function (this: PublicWriteWorld, expected: string) {
  assert.equal(this.header, expected);
});

Given("a refusal detail of bytes {string}", function (this: PublicWriteWorld, hex: string) {
  this.refusal = {
    connectCode: "failed_precondition",
    type: "envelope.v1.PublicWriteProofRequired",
    value: new Uint8Array(Buffer.from(hex, "hex")),
  };
});

Given(
  "a refusal with code {string} and a detail of type {string} of bytes {string}",
  function (this: PublicWriteWorld, connectCode: string, type: string, hex: string) {
    this.refusal = { connectCode, type, value: new Uint8Array(Buffer.from(hex, "hex")) };
  },
);

When("the core reads the proof demand", async function (this: PublicWriteWorld) {
  assert.ok(this.refusal, "no refusal given");
  this.demand = await publicWriteProofDemand(this.refusal);
});

Then("the demand is {int} bits at unix time {int}", function (this: PublicWriteWorld, bits: number, at: number) {
  assert.deepEqual(this.demand, { difficultyBits: bits, serverTimeUnix: at });
});

Then("there is no proof demand", function (this: PublicWriteWorld) {
  assert.equal(this.demand, undefined);
});

Given("the core minted an idempotency key", async function (this: PublicWriteWorld) {
  this.keys = [await publicWriteKey()];
});

When("the core mints another idempotency key", async function (this: PublicWriteWorld) {
  assert.ok(this.keys, "no key was minted");
  this.keys.push(await publicWriteKey());
});

Then("each key is {int} URL-safe characters", function (this: PublicWriteWorld, length: number) {
  for (const key of this.keys ?? []) assert.match(key, new RegExp(`^[A-Za-z0-9_-]{${length}}$`));
});

Then("the two keys differ", function (this: PublicWriteWorld) {
  assert.equal(this.keys?.length, 2);
  assert.notEqual(this.keys?.[0], this.keys?.[1]);
});

Given(
  "a method policy declaring a {string} public write with organization field {string} and idempotency key field {string}",
  function (this: PublicWriteWorld, kind: string, organization: string, key: string) {
    this.policyMethods = [
      {
        rpc: BOOK,
        procedure: "unary",
        publicWrite: {
          kind,
          orgField: field(organization, 1),
          ...(key === "" ? {} : { idempotencyKeyField: field(key, 2) }),
        },
      },
    ];
  },
);

Given("the declaration names {int} bits of work", function (this: PublicWriteWorld, bits: number) {
  const declared = this.policyMethods?.[0];
  assert.ok(declared, "no public write declared");
  declared.publicWrite.difficultyBits = bits;
});

Given("the policy also declares a trusted public write", function (this: PublicWriteWorld) {
  assert.ok(this.policyMethods, "no public write declared");
  this.policyMethods.push({
    rpc: "/x.v1.Public/Join",
    procedure: "unary",
    publicWrite: {
      kind: "SIGNAL",
      orgField: field("orgId", 1),
      idempotencyKeyField: field("requestKey", 2),
    },
  });
});

Given("a method policy at schema version {int}", function (this: PublicWriteWorld, version: number) {
  this.policySchema = version;
});

When("the core reads the public write policy", async function (this: PublicWriteWorld) {
  const document = { schemaVersion: this.policySchema ?? 3, methods: this.policyMethods ?? [] };
  try {
    this.policyIndex = await publicWritePolicy(document);
  } catch (error) {
    this.policyRefusal = error;
  }
});

Then("the method needs {int} bits of work", function (this: PublicWriteWorld, bits: number) {
  assert.equal(this.policyRefusal, undefined);
  assert.equal(this.policyIndex?.methods[BOOK]?.difficultyBits, bits);
});

Then("the method's organization field is {string}", function (this: PublicWriteWorld, name: string) {
  assert.equal(this.policyRefusal, undefined);
  assert.equal(this.policyIndex?.methods[BOOK]?.organizationJsonName, name);
});

Then("the method's idempotency key field is {string}", function (this: PublicWriteWorld, name: string) {
  assert.equal(this.policyRefusal, undefined);
  assert.equal(this.policyIndex?.methods[BOOK]?.idempotencyKeyJsonName, name);
});

Then("the policy grants no method", function (this: PublicWriteWorld) {
  assert.equal(this.policyRefusal, undefined);
  assert.deepEqual(this.policyIndex, { methods: {} });
});

Then("the policy is refused for an unsupported schema", function (this: PublicWriteWorld) {
  assert.equal((this.policyRefusal as { code?: unknown } | undefined)?.code, "UNSUPPORTED_POLICY_SCHEMA");
});

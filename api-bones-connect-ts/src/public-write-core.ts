// SPDX-License-Identifier: MIT
//
// The caller's half of an anonymous public write, answered by the Rust core
// through the wasm this package ships in `dist/core/web`. Only loading and the
// `bones.sdk.v1` field encoding live here.

import { BinaryReader, BinaryWriter } from "@bufbuild/protobuf/wire";

type Core = (typeof import("./core/web/api_bones_connect_l2.js"))["api_bones__public_write"];

let loading: Promise<Core> | undefined;

function load(): Promise<Core> {
  loading ??= (async () => {
    const module = await import("./core/web/api_bones_connect_l2.js");
    if (typeof process !== "undefined" && process.versions?.node) {
      // A variable specifier, so a browser bundle does not resolve a Node module.
      const specifier = "node:fs/promises";
      const fs: { readFile(path: URL): Promise<Uint8Array> } = await import(
        /* @vite-ignore */ /* webpackIgnore: true */ specifier
      );
      await module.default({
        module_or_path: await fs.readFile(new URL("./core/web/api_bones_connect_l2_bg.wasm", import.meta.url)),
      });
    } else {
      await module.default();
    }
    return module.api_bones__public_write;
  })().catch((error: unknown) => {
    loading = undefined;
    throw error;
  });
  return loading;
}

/** Field 1 of a message whose field 1 is a string; empty when it is unset. */
function firstString(bytes: Uint8Array): string {
  const reader = new BinaryReader(bytes);
  let value = "";
  while (reader.pos < reader.len) {
    const [field, wireType] = reader.tag();
    if (field === 1) value = reader.string();
    else reader.skip(wireType);
  }
  return value;
}

/** What a caller needs to send one public write. */
export interface PublicWriteMethod {
  /** The JSON name of the request field holding the organization. */
  organizationJsonName: string;
  /** The JSON name of the request field holding the idempotency key; empty when the method is keyless. */
  idempotencyKeyJsonName: string;
  /** Leading zero bits of the proof the method is first sent with; 0 means it is sent without one. */
  difficultyBits: number;
}

/** The methods a method policy declares as public writes, by RPC path with its leading slash. */
export interface PublicWritePolicyIndex {
  methods: Record<string, PublicWriteMethod>;
}

function readPublicWriteMethod(bytes: Uint8Array): PublicWriteMethod {
  const reader = new BinaryReader(bytes);
  const method = { organizationJsonName: "", idempotencyKeyJsonName: "", difficultyBits: 0 };
  while (reader.pos < reader.len) {
    const [field, wireType] = reader.tag();
    if (field === 1) method.organizationJsonName = reader.string();
    else if (field === 2) method.idempotencyKeyJsonName = reader.string();
    else if (field === 3) method.difficultyBits = reader.uint32();
    else reader.skip(wireType);
  }
  return method;
}

/** The typed code of the `bones.sdk.v1.CallError` an export threw. */
function coded(thrown: unknown): unknown {
  if (!(thrown instanceof Uint8Array)) return thrown;
  const reader = new BinaryReader(thrown);
  let code = "";
  let message = "";
  while (reader.pos < reader.len) {
    const [field, wireType] = reader.tag();
    if (field === 1) code = reader.string();
    else if (field === 5) message = reader.string();
    else reader.skip(wireType);
  }
  return Object.assign(new Error(message || code), { code });
}

/**
 * The public writes a generated method policy (`connect-method-policy.json`, as
 * text or as the parsed document) declares, with defaults and the difficulty cap
 * applied. A document with a declaration that cannot be trusted grants none.
 * Rejects with `code` `UNSUPPORTED_POLICY_SCHEMA` when its `schemaVersion` is
 * missing or unknown.
 */
export async function publicWritePolicy(policy: unknown): Promise<PublicWritePolicyIndex> {
  const core = await load();
  const document = typeof policy === "string" ? policy : (JSON.stringify(policy) ?? "null");
  const writer = new BinaryWriter();
  writer.tag(1, 2).string(document);
  let answer: Uint8Array;
  try {
    answer = core.api_bones__public_write__public_write_policy(writer.finish());
  } catch (thrown) {
    throw coded(thrown);
  }
  const reader = new BinaryReader(answer);
  const methods: Record<string, PublicWriteMethod> = {};
  while (reader.pos < reader.len) {
    const [field, wireType] = reader.tag();
    if (field !== 1) {
      reader.skip(wireType);
      continue;
    }
    const entry = new BinaryReader(reader.bytes());
    let rpc = "";
    let method = readPublicWriteMethod(new Uint8Array());
    while (entry.pos < entry.len) {
      const [entryField, entryType] = entry.tag();
      if (entryField === 1) rpc = entry.string();
      else if (entryField === 2) method = readPublicWriteMethod(entry.bytes());
      else entry.skip(entryType);
    }
    methods[rpc] = method;
  }
  return { methods };
}

/** A new idempotency key. One per submission, kept across retries. */
export async function publicWriteKey(): Promise<string> {
  const core = await load();
  return firstString(core.api_bones__public_write__public_write_key(new Uint8Array()));
}

/**
 * The `public-write-proof` header of one submission, solved against `nowUnix`,
 * or the host's clock without it. Empty when the work asked for is more than
 * any lane may ask.
 */
export async function publicWriteProof(input: {
  rpc: string;
  organization: string;
  idempotencyKey: string;
  difficultyBits: number;
  nowUnix?: number;
}): Promise<string> {
  const core = await load();
  const writer = new BinaryWriter();
  writer.tag(1, 2).string(input.rpc);
  writer.tag(2, 2).string(input.organization);
  writer.tag(3, 2).string(input.idempotencyKey);
  writer.tag(4, 0).uint32(input.difficultyBits);
  writer.tag(5, 0).uint64(input.nowUnix ?? 0);
  return firstString(core.api_bones__public_write__public_write_proof(writer.finish()));
}

/** The work and clock a refusal's detail asks for; `undefined` when it asks for no proof. */
export async function publicWriteProofDemand(detail: {
  connectCode: string;
  type: string;
  value: Uint8Array;
}): Promise<{ difficultyBits: number; serverTimeUnix: number } | undefined> {
  const core = await load();
  const writer = new BinaryWriter();
  writer.tag(1, 2).string(detail.connectCode);
  writer.tag(2, 2).string(detail.type);
  writer.tag(3, 2).bytes(detail.value);
  const reader = new BinaryReader(core.api_bones__public_write__public_write_proof_demand(writer.finish()));
  let required = false;
  let difficultyBits = 0;
  let serverTimeUnix = 0;
  while (reader.pos < reader.len) {
    const [field, wireType] = reader.tag();
    if (field === 1) required = reader.bool();
    else if (field === 2) difficultyBits = reader.uint32();
    else if (field === 3) serverTimeUnix = Number(reader.uint64());
    else reader.skip(wireType);
  }
  return required ? { difficultyBits, serverTimeUnix } : undefined;
}

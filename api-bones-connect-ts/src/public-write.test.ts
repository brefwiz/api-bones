// SPDX-License-Identifier: MIT
//
// Runs against the built module: the transport's key, proof and demand come from the Rust
// core, whose wasm exists only in `dist/core`.
import { create, createFileRegistry, type DescMethod } from "@bufbuild/protobuf";
import { FieldDescriptorProto_Type, FileDescriptorProtoSchema } from "@bufbuild/protobuf/wkt";
import { Code, ConnectError, createClient } from "@connectrpc/connect";
import { describe, expect, it, vi } from "vitest";

import {
  publicWriteKey,
  publicWriteProof,
} from "../dist/index.js";
import { createPublicWriteTransport } from "../dist/web.js";

const registry = createFileRegistry(
  create(FileDescriptorProtoSchema, {
    name: "test/public/v1/public.proto",
    package: "test.public.v1",
    syntax: "proto3",
    messageType: [
      {
        name: "JoinRequest",
        field: [
          ["organization_id", 1],
          ["idempotency_key", 2],
          ["address", 3],
        ].map(([name, number]) => ({
          name: name as string,
          number: number as number,
          jsonName: (name as string).replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase()),
          type: FieldDescriptorProto_Type.STRING,
          label: 1,
        })),
      },
      { name: "JoinResponse" },
    ],
    service: [
      {
        name: "Public",
        method: [
          {
            name: "Join",
            inputType: ".test.public.v1.JoinRequest",
            outputType: ".test.public.v1.JoinResponse",
          },
          {
            name: "Other",
            inputType: ".test.public.v1.JoinRequest",
            outputType: ".test.public.v1.JoinResponse",
          },
        ],
      },
    ],
  }),
);
const service = registry.getService("test.public.v1.Public")!;
const join = service.method.join as DescMethod;
const RPC = "/test.public.v1.Public/Join";
const lane = "https://lane.test/shop";

const methodPolicy = (rpc: string, publicWrite?: Record<string, unknown>) => ({
  rpc,
  procedure: "unary",
  idempotency: "NON_IDEMPOTENT",
  browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
  sensitivity: "SENSITIVE",
  maxEncodedUrlBytes: 4096,
  ...(publicWrite ? { publicWrite } : {}),
});

const orgField = { name: "organization_id", jsonName: "organizationId", number: 1 };
const idempotencyKeyField = { name: "idempotency_key", jsonName: "idempotencyKey", number: 2 };

const policy = {
  schemaVersion: 3,
  methods: [
    methodPolicy(RPC, { kind: "SUBMISSION", orgField, idempotencyKeyField, difficultyBits: 6 }),
    methodPolicy("/test.public.v1.Public/Other"),
  ],
};

function policyWith(publicWrite: Record<string, unknown>) {
  return {
    schemaVersion: 3,
    methods: [
      methodPolicy(RPC, { kind: "SUBMISSION", orgField, idempotencyKeyField, ...publicWrite }),
    ],
  };
}

function client(send: typeof fetch, document: unknown = policy) {
  return createClient(
    service,
    createPublicWriteTransport({ baseUrl: lane, policy: document, fetch: send }),
  );
}

/** The error a `join` through the public-write transport ends with. */
function joinError(send: typeof fetch): Promise<unknown> {
  return client(send)
    .join({ organizationId: "org-1" })
    .catch((caught: unknown) => caught);
}

/** The JSON object a request carried: the Connect transport hands `fetch` its body as encoded bytes. */
function bodyOf(init: RequestInit): Record<string, string> {
  return JSON.parse(new TextDecoder().decode(init.body as Uint8Array)) as Record<string, string>;
}

function initsOf(send: ReturnType<typeof vi.fn>): RequestInit[] {
  return send.mock.calls.map((call) => call[1] as RequestInit);
}

function proofOf(init: RequestInit): string | null {
  return new Headers(init.headers).get("public-write-proof");
}

/** The header the core gives for `key` at `bits` bits, in the bucket `proof` names. */
function coreProof(proof: string, key: string, bits: number): Promise<string> {
  return publicWriteProof({
    rpc: RPC,
    organization: "org-1",
    idempotencyKey: key,
    difficultyBits: bits,
    nowUnix: Number(proof.split(".")[1]) * 300,
  });
}

/** A Connect refusal carrying one detail. */
function refusalResponse(code: string, type: string, bytes: number[]): Response {
  return new Response(
    JSON.stringify({
      code,
      message: "refused",
      details: [{ type, value: Buffer.from(bytes).toString("base64").replace(/=+$/, "") }],
    }),
    { status: 400, headers: { "content-type": "application/json" } },
  );
}

const PROOF_TYPE = "envelope.v1.PublicWriteProofRequired";

/** `PublicWriteProofRequired { difficulty_bits, server_time_unix }`. */
function demandBytes(difficultyBits: number, serverTimeUnix: number): number[] {
  const bytes: number[] = [0x08, difficultyBits, 0x10];
  let rest = serverTimeUnix;
  while (rest >= 0x80) {
    bytes.push((rest & 0x7f) | 0x80);
    rest = Math.floor(rest / 128);
  }
  bytes.push(rest);
  return bytes;
}

function demandResponse(difficultyBits: number, serverTimeUnix: number): Response {
  return refusalResponse("failed_precondition", PROOF_TYPE, demandBytes(difficultyBits, serverTimeUnix));
}

function okResponse(): Response {
  return new Response("{}", { status: 200, headers: { "content-type": "application/json" } });
}

describe("createPublicWriteTransport", () => {
  it("posts anonymously: JSON, the core's proof, no credentials and no authorization", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());

    await client(send).join({ organizationId: "org-1", address: "a@b.test" });

    expect(send).toHaveBeenCalledTimes(1);
    const [url, init] = send.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("https://lane.test/public/shop/test.public.v1.Public/Join");
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("omit");
    const headers = new Headers(init.headers);
    expect(headers.get("content-type")).toBe("application/json");
    expect(headers.has("authorization")).toBe(false);
    expect(headers.has("cookie")).toBe(false);
    const body = bodyOf(init);
    expect(body.organizationId).toBe("org-1");
    expect(body.idempotencyKey).toMatch(/^[A-Za-z0-9_-]{22}$/);
    const proof = proofOf(init)!;
    expect(proof).toBe(await coreProof(proof, body.idempotencyKey!, 6));
  });

  it("keeps a key the caller supplied", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    const key = await publicWriteKey();
    await client(send).join({ organizationId: "org-1", idempotencyKey: key });
    expect(bodyOf(initsOf(send)[0]!).idempotencyKey).toBe(key);
  });

  it.each([
    ["SIGNAL", 16],
    ["SUBMISSION", 18],
  ])("proves a %s at %i bits when the policy names no difficulty", async (kind, bits) => {
    const send = vi.fn().mockResolvedValue(okResponse());
    const key = "AAAAAAAAAAAAAAAAAAAAAA";
    await client(send, policyWith({ kind })).join({ organizationId: "org-1", idempotencyKey: key });
    const proof = proofOf(initsOf(send)[0]!)!;
    expect(proof).toBe(await coreProof(proof, key, bits));
  });

  it("sends a token read with no key and no proof", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    await client(send, policyWith({ kind: "TOKEN_READ", idempotencyKeyField: undefined })).join({
      organizationId: "org-1",
    });
    const init = initsOf(send)[0]!;
    expect(bodyOf(init)).toEqual({ organizationId: "org-1" });
    expect(proofOf(init)).toBeNull();
  });

  it("answers a token read's demand with a proof bound to no key", async () => {
    const send = vi
      .fn()
      .mockResolvedValueOnce(demandResponse(4, 600))
      .mockResolvedValueOnce(okResponse());
    await client(send, policyWith({ kind: "TOKEN_READ", idempotencyKeyField: undefined })).join({
      organizationId: "org-1",
    });
    expect(send).toHaveBeenCalledTimes(2);
    const retried = initsOf(send)[1]!;
    expect(bodyOf(retried)).toEqual({ organizationId: "org-1" });
    const proof = proofOf(retried)!;
    expect(proof).toBe(await coreProof(proof, "", 4));
  });

  it("sends no proof when the policy declares 0 bits", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    await client(send, policyWith({ difficultyBits: 0 })).join({ organizationId: "org-1" });
    expect(send).toHaveBeenCalledTimes(1);
    expect(proofOf(initsOf(send)[0]!)).toBeNull();
  });

  it.each([
    ["more than 24 bits of work", { difficultyBits: 25 }],
    ["no idempotency key field", { idempotencyKeyField: undefined }],
    ["a token read with an idempotency key field", { kind: "TOKEN_READ" }],
    ["an unknown kind", { kind: "OTHER" }],
    ["an organization field without a name", { orgField: { jsonName: "organizationId" } }],
  ])("sends nothing for a declaration with %s", async (_name, publicWrite) => {
    const send = vi.fn();
    const error = await client(send, policyWith(publicWrite))
      .join({ organizationId: "org-1" })
      .catch((caught: unknown) => caught);
    expect((error as ConnectError).code).toBe(Code.InvalidArgument);
    expect(send).not.toHaveBeenCalled();
  });

  it("answers a demand once, against the lane's clock and difficulty, with the same key", async () => {
    const send = vi
      .fn()
      .mockResolvedValueOnce(demandResponse(9, 600))
      .mockResolvedValueOnce(okResponse());
    await client(send).join({ organizationId: "org-1" });

    expect(send).toHaveBeenCalledTimes(2);
    const [first, second] = initsOf(send);
    const key = bodyOf(first!).idempotencyKey!;
    expect(bodyOf(second!).idempotencyKey).toBe(key);
    const proof = proofOf(second!)!;
    expect(proof.startsWith("v1.2.")).toBe(true);
    expect(proof).toBe(await coreProof(proof, key, 9));
  });

  it("does not retry a second refusal and surfaces it as a Connect error", async () => {
    const send = vi.fn().mockImplementation(() => Promise.resolve(demandResponse(8, 600)));
    const error = await joinError(send);
    expect(send).toHaveBeenCalledTimes(2);
    expect(error).toBeInstanceOf(ConnectError);
    expect((error as ConnectError).code).toBe(Code.FailedPrecondition);
  });

  it("rethrows the refusal, without a second send, when the demand is too much work", async () => {
    const send = vi.fn().mockImplementation(() => Promise.resolve(demandResponse(25, 600)));
    const error = await joinError(send);
    expect(send).toHaveBeenCalledTimes(1);
    expect((error as ConnectError).code).toBe(Code.FailedPrecondition);
  });

  it.each([
    ["another code", "resource_exhausted", PROOF_TYPE, demandBytes(8, 600)],
    ["another detail type", "failed_precondition", "other.v1.Thing", demandBytes(8, 600)],
    ["a detail cut short", "failed_precondition", PROOF_TYPE, [0x08, 8, 0x10, 0x80]],
    ["a detail without the lane's clock", "failed_precondition", PROOF_TYPE, [0x08, 8]],
  ])("does not retry a refusal with %s", async (_name, code, type, bytes) => {
    const send = vi.fn().mockImplementation(() => Promise.resolve(refusalResponse(code, type, bytes)));
    const error = await joinError(send);
    expect(send).toHaveBeenCalledTimes(1);
    expect(error).toBeInstanceOf(ConnectError);
  });

  it("surfaces any other refusal untouched, without a retry", async () => {
    const send = vi.fn().mockResolvedValue(
      new Response(JSON.stringify({ code: "permission_denied", message: "origin not confirmed" }), {
        status: 403,
        headers: { "content-type": "application/json" },
      }),
    );
    const error = await joinError(send);
    expect(send).toHaveBeenCalledTimes(1);
    expect((error as ConnectError).code).toBe(Code.PermissionDenied);
    expect((error as ConnectError).rawMessage).toBe("origin not confirmed");
  });

  it("refuses a method the policy does not declare public_write before sending", async () => {
    const send = vi.fn();
    const error = await client(send)
      .other({ organizationId: "org-1" })
      .catch((caught: unknown) => caught);
    expect((error as ConnectError).code).toBe(Code.InvalidArgument);
    expect(send).not.toHaveBeenCalled();
  });

  it("refuses a request with no organization before sending", async () => {
    const send = vi.fn();
    const error = await client(send)
      .join({})
      .catch((caught: unknown) => caught);
    expect((error as ConnectError).code).toBe(Code.InvalidArgument);
    expect(send).not.toHaveBeenCalled();
  });

  it("has no streaming call", () => {
    const transport = createPublicWriteTransport({ baseUrl: lane, policy, fetch: vi.fn() });
    expect(() =>
      transport.stream(join, undefined, undefined, undefined, (async function* () {})(), undefined),
    ).toThrow(ConnectError);
  });

  it("keeps only the lane's headers next to the proof", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    await client(send).join(
      { organizationId: "org-1" },
      {
        headers: {
          "Accept-Language": "fr",
          "x-product-flag": "1",
          Authorization: "Bearer secret",
          "Proxy-Authorization": "Basic secret",
          Cookie: "session=secret",
        },
      },
    );
    const headers = new Headers(initsOf(send)[0]!.headers);
    expect(headers.get("accept-language")).toBe("fr");
    expect(headers.has("x-product-flag")).toBe(false);
    expect(headers.has("public-write-proof")).toBe(true);
    expect(headers.has("authorization")).toBe(false);
    expect(headers.has("proxy-authorization")).toBe(false);
    expect(headers.has("cookie")).toBe(false);
  });

  it("never lets a relayed credential or CSRF token reach the lane", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    await createClient(
      service,
      createPublicWriteTransport({ baseUrl: lane, policy, fetch: send }),
      {
        interceptors: [
          (next) => (req) => {
            req.header.set("X-CSRF-Token", "csrf-secret");
            return next(req);
          },
        ],
      },
    ).join({ organizationId: "org-1" }, { headers: { "brefwiz-relayed-credential": "relayed" } });
    const headers = new Headers(initsOf(send)[0]!.headers);
    expect(headers.has("brefwiz-relayed-credential")).toBe(false);
    expect(headers.has("x-csrf-token")).toBe(false);
    expect(headers.has("public-write-proof")).toBe(true);
  });

  it("surfaces a network failure as the normalized Connect error, without a retry", async () => {
    const send = vi.fn().mockRejectedValue(new TypeError("Failed to fetch"));
    const error = await joinError(send);
    expect(send).toHaveBeenCalledTimes(1);
    expect(error).toBeInstanceOf(ConnectError);
    expect((error as ConnectError).code).toBe(Code.Unavailable);
  });

  it("surfaces an abort as a canceled Connect error", async () => {
    const aborted = Object.assign(new Error("aborted"), { name: "AbortError" });
    const send = vi.fn().mockRejectedValue(aborted);
    const error = await joinError(send);
    expect((error as ConnectError).code).toBe(Code.Canceled);
  });

  it("uses the global fetch when none is given", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    vi.stubGlobal("fetch", send);
    try {
      await createClient(service, createPublicWriteTransport({ baseUrl: lane, policy })).join({
        organizationId: "org-1",
      });
    } finally {
      vi.unstubAllGlobals();
    }
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("refuses every call under a policy document of a schema version it does not understand", async () => {
    const send = vi.fn();
    const error = await client(send, { ...policy, schemaVersion: 99 })
      .join({ organizationId: "org-1" })
      .catch((caught: unknown) => caught);
    expect((error as ConnectError).code).toBe(Code.InvalidArgument);
    expect((error as ConnectError).cause).toMatchObject({ code: "UNSUPPORTED_POLICY_SCHEMA" });
    expect(send).not.toHaveBeenCalled();
  });

  it("drops an authorization an interceptor adds", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    await createClient(
      service,
      createPublicWriteTransport({ baseUrl: lane, policy, fetch: send }),
      {
        interceptors: [
          (next) => (req) => {
            req.header.set("authorization", "Bearer secret");
            return next(req);
          },
        ],
      },
    ).join({ organizationId: "org-1" });
    expect(new Headers(initsOf(send)[0]!.headers).has("authorization")).toBe(false);
  });
});

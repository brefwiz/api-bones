// SPDX-License-Identifier: MIT
//
// Runs against the built module: the transport's key, proof and demand come from the Rust
// core, whose wasm exists only in `dist/core`.
import { create, createFileRegistry, type DescMethod } from "@bufbuild/protobuf";
import { FieldDescriptorProto_Type, FileDescriptorProtoSchema, FileDescriptorSetSchema } from "@bufbuild/protobuf/wkt";
import { Code, ConnectError, createClient } from "@connectrpc/connect";
import { describe, expect, it, vi } from "vitest";

import {
  createPlatformClient,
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

const widgetField = (name: string, number = 1, extra: Record<string, unknown> = {}) => ({ name, number, type: 9, ...extra });
const widgetMessage = (name: string, field: Array<ReturnType<typeof widgetField>>) => ({ name, field });
const widgetRegistry = createFileRegistry(
  create(FileDescriptorSetSchema, {
    file: [
      { name: "errors.proto", package: "bones.v1", syntax: "proto3", messageType: [{ name: "ItemError" }] },
      {
        name: "pages.proto",
        package: "bones.v1",
        syntax: "proto3",
        messageType: [
          widgetMessage("PageRequest", [widgetField("cursor"), widgetField("page_size", 2, { type: 5 })]),
          widgetMessage("PageResponse", [widgetField("next_cursor"), widgetField("revision", 2)]),
        ],
      },
      {
        name: "widgets.proto",
        package: "widgets.v1",
        syntax: "proto3",
        dependency: ["errors.proto", "pages.proto"],
        messageType: [
          widgetMessage("Widget", [widgetField("id")]),
          widgetMessage("GetRequest", [widgetField("id")]),
          widgetMessage("BatchRequest", [widgetField("ids", 1, { label: 3 })]),
          {
            ...widgetMessage("Result", [
              widgetField("id"),
              widgetField("item", 2, { type: 11, typeName: ".widgets.v1.Widget", oneofIndex: 0 }),
              widgetField("error", 3, { type: 11, typeName: ".bones.v1.ItemError", oneofIndex: 0 }),
            ]),
            oneofDecl: [{ name: "outcome" }],
          },
          widgetMessage("ListRequest", [widgetField("page", 1, { type: 11, typeName: ".bones.v1.PageRequest" })]),
          widgetMessage("ListResponse", [
            widgetField("widgets", 1, { type: 11, typeName: ".widgets.v1.Widget", label: 3 }),
            widgetField("page", 2, { type: 11, typeName: ".bones.v1.PageResponse" }),
          ]),
          widgetMessage("BatchResponse", [
            widgetField("results", 1, { type: 11, typeName: ".widgets.v1.Result", label: 3 }),
          ]),
        ],
        service: [
          {
            name: "Widgets",
            method: [
              ["GetWidget", "GetRequest", "Widget"],
              ["BatchGetWidgets", "BatchRequest", "BatchResponse"],
              ["List", "ListRequest", "ListResponse"],
            ].map(([name, input, output]) => ({
              name,
              inputType: `.widgets.v1.${input}`,
              outputType: `.widgets.v1.${output}`,
              ...(name === "List" ? { options: { idempotencyLevel: 1 } } : {}),
            })),
          },
        ],
      },
    ],
  }),
);
const widgets = widgetRegistry.getService("widgets.v1.Widgets")!;
const widgetRead = (name: string, extra: Record<string, unknown> = {}) => ({
  rpc: `/widgets.v1.Widgets/${name}`,
  procedure: "unary",
  idempotency: "NO_SIDE_EFFECTS",
  browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
  sensitivity: "NON_SENSITIVE",
  maxEncodedUrlBytes: 0,
  ...extra,
});
const batchRelation = { kind: "get", method: "BatchGetWidgets", keyField: "id", keysField: "ids", resultsField: "results" };
/** `GetWidget` declared a `public_write` token read whose batch sibling would prepare it by calling it. */
const batchedWritePolicy = {
  schemaVersion: 3,
  methods: [
    widgetRead("GetWidget", {
      batch: batchRelation,
      publicWrite: { kind: "TOKEN_READ", orgField: { name: "id", jsonName: "id", number: 1 } },
    }),
    widgetRead("BatchGetWidgets"),
    widgetRead("List", {
      paging: { kind: "unary", itemField: "widgets", pageField: "page", requestPageField: "page" },
    }),
  ],
};
/** Reads only: a policy declaring no `public_write` method, with a batch relation and a paged list. */
const widgetPolicy = {
  schemaVersion: 3,
  methods: [
    widgetRead("GetWidget", { batch: batchRelation }),
    widgetRead("BatchGetWidgets"),
    widgetRead("List", {
      paging: { kind: "unary", itemField: "widgets", pageField: "page", requestPageField: "page" },
    }),
  ],
};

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

  it("serves a platform client: one anonymous keyed POST on the lane, locale kept", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    const transport = createPublicWriteTransport({ baseUrl: lane, policy, fetch: send });
    await createPlatformClient(service, transport, policy as never).join(
      { organizationId: "org-1" },
      { headers: { "Accept-Language": "fr", Authorization: "Bearer secret", Cookie: "session=secret" } },
    );
    expect(send).toHaveBeenCalledTimes(1);
    const init = initsOf(send)[0]!;
    expect(init.method).toBe("POST");
    expect(String(send.mock.calls[0]![0])).toContain("/test.public.v1.Public/Join");
    const headers = new Headers(init.headers);
    const key = bodyOf(init).idempotencyKey ?? "";
    expect(key).not.toBe("");
    const proof = headers.get("public-write-proof") ?? "";
    expect(proof).toBe(await coreProof(proof, key, 6));
    expect(headers.has("authorization")).toBe(false);
    expect(headers.has("cookie")).toBe(false);
    expect(headers.get("accept-language")).toBe("fr");
  });

  it("refuses a non-public_write call through a platform client without sending", async () => {
    const send = vi.fn();
    const transport = createPublicWriteTransport({ baseUrl: lane, policy, fetch: send });
    const error = await createPlatformClient(service, transport, policy as never)
      .other({ organizationId: "org-1" })
      .catch((caught: unknown) => caught);
    expect((error as ConnectError).code).toBe(Code.InvalidArgument);
    expect(send).not.toHaveBeenCalled();
  });

  /** The error of the one item a refused batch resolves with. */
  async function refusedBatchItem(batched: { batchGetWidgets(ids: string[]): Promise<unknown> }): Promise<ConnectError> {
    const results = (await batched.batchGetWidgets(["w-1"])) as Array<{ ok: boolean; error?: unknown }>;
    expect(results).toHaveLength(1);
    expect(results[0]!.ok).toBe(false);
    expect(results[0]!.error).toBeInstanceOf(ConnectError);
    return results[0]!.error as ConnectError;
  }

  /** The platform client of the widgets service over a public-write transport, batched and paged by `document`. */
  function widgetClient(send: typeof fetch, document: unknown) {
    const transport = createPublicWriteTransport({ baseUrl: lane, policy: document, fetch: send });
    return createPlatformClient(widgets, transport, document as never) as unknown as {
      batchGetWidgets(ids: string[]): Promise<unknown>;
      list(request: object): { pages(): AsyncIterable<unknown> };
    };
  }

  it("never prepares a batch by sending a public_write call", async () => {
    const send = vi.fn().mockResolvedValue(okResponse());
    const error = await refusedBatchItem(widgetClient(send, batchedWritePolicy));
    expect(error.code).toBe(Code.Unimplemented);
    expect(error.rawMessage).toContain("cannot be batch-prepared");
    expect(send).not.toHaveBeenCalled();
  });

  it("refuses a batch call through a platform client before anything is sent", async () => {
    const send = vi.fn();
    const error = await refusedBatchItem(widgetClient(send, widgetPolicy));
    expect(error.code).toBe(Code.Unimplemented);
    expect(error.rawMessage).toContain("cannot be batch-prepared");
    expect(send).not.toHaveBeenCalled();
  });

  it("refuses a paged call through a platform client before anything is sent", async () => {
    const send = vi.fn();
    const error = await (async () => {
      for await (const _page of widgetClient(send, widgetPolicy).list({}).pages()) {
        // drained
      }
    })().catch((caught: unknown) => caught);
    const cause = (error as { cause?: ConnectError }).cause;
    expect(cause?.code).toBe(Code.InvalidArgument);
    expect(cause?.rawMessage).toContain("is not a public_write method");
    expect(send).not.toHaveBeenCalled();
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

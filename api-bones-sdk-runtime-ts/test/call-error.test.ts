// SPDX-License-Identifier: MIT
import { describe, expect, it } from "vitest";
import { timestampFromMs } from "@bufbuild/protobuf/wkt";
import { BonesError, PageError, isCursorRejected, mapCallError, wireFactsLine } from "../src/index.js";
import { PageFailure_Kind, WireFacts_CertificateFault, WireFacts_ErrorCode, WireFacts_Stage } from "../src/generated/bones/sdk/v1/boundary_pb.js";
import { PlanRequirementKind } from "../src/generated/bones/v1/plan_requirement_pb.js";
import { callErrorBytes } from "./wire.js";

const wire = { code: "GRANT_MISSING", emitter: "example", platform: "FORBIDDEN", connectCode: "permission_denied", message: "denied" };

describe("mapCallError", () => {
  it("revives each violation in order with its arguments, and none as an empty list", () => {
    const error = mapCallError(
      callErrorBytes({
        ...wire,
        violations: [
          { field: "/name", message: "too short", rule: "min_length", args: { min: { value: { case: "int64", value: 3n } } } },
          { field: "/parts/0", rule: "format" },
        ],
      }),
    ) as BonesError;
    expect(error.violations).toEqual([
      { field: "/name", message: "too short", rule: "min_length", args: { min: 3n } },
      { field: "/parts/0", message: "", rule: "format", args: {} },
    ]);
    expect((mapCallError(callErrorBytes(wire)) as BonesError).violations).toEqual([]);
  });

  it("carries the CallError it was revived from, with every ErrorInfo, outside the enumerable fields", () => {
    const error = mapCallError(callErrorBytes({ ...wire, infos: [{ code: "GRANT_MISSING" }, { code: "QUOTA_SPENT" }], retryAfter: { seconds: 2n } })) as BonesError;
    expect(error.call.infos.map((info) => info.code)).toEqual(["GRANT_MISSING", "QUOTA_SPENT"]);
    expect(Object.keys(error)).not.toContain("call");
  });

  it("gives an error built in TypeScript a CallError of its identity and message", () => {
    expect(new BonesError(wire).call).toMatchObject(wire);
    expect(new BonesError(wire).call.infos).toEqual([]);
  });

  it("is never retryable when the refusal carried a PlanRequirement", () => {
    const throttle = { ...wire, connectCode: "resource_exhausted" };
    const planRequirement = { productCode: "scheduling", item: "seats", kind: PlanRequirementKind.LIMIT_REACHED, used: 5n, allowed: 5n };
    expect((mapCallError(callErrorBytes(throttle)) as BonesError).retryable).toBe(true);
    expect((mapCallError(callErrorBytes({ ...throttle, planRequirement })) as BonesError).retryable).toBe(false);
    const unreadable = mapCallError(callErrorBytes({ ...throttle, planRequirement: {} })) as BonesError;
    expect(unreadable.retryable).toBe(false);
    expect(unreadable.call.planRequirement).toBeUndefined();
  });

  it("revives each typed argument to its plain value", () => {
    const error = mapCallError(
      callErrorBytes({
        ...wire,
        args: {
          s: { value: { case: "string", value: "x" } },
          n: { value: { case: "int64", value: 9007199254740993n } },
          d: { value: { case: "double", value: 1.5 } },
          nan: { value: { case: "double", value: NaN } },
          inf: { value: { case: "double", value: Infinity } },
          ninf: { value: { case: "double", value: -Infinity } },
          t: { value: { case: "timestamp", value: timestampFromMs(Date.UTC(2026, 0, 2, 3, 4, 5, 123)) } },
        },
      }),
    ) as BonesError;
    expect(error).toBeInstanceOf(BonesError);
    expect(error).not.toBeInstanceOf(PageError);
    expect(error.message).toBe("denied");
    expect([error.code, error.emitter, error.platform, error.connectCode]).toEqual(["GRANT_MISSING", "example", "FORBIDDEN", "permission_denied"]);
    expect(error.args["s"]).toBe("x");
    expect(error.args["n"]).toBe(9007199254740993n);
    expect(error.args["d"]).toBe(1.5);
    expect(error.args["nan"]).toBeNaN();
    expect(error.args["inf"]).toBe(Infinity);
    expect(error.args["ninf"]).toBe(-Infinity);
    expect((error.args["t"] as Date).toISOString()).toBe("2026-01-02T03:04:05.123Z");
  });

  it("reads the wait a refusal named in whole milliseconds, and null when it named none", () => {
    const named = mapCallError(callErrorBytes({ ...wire, retryAfter: { seconds: 7n, nanos: 500_900_000 } })) as BonesError;
    expect(named.retryAfterMs).toBe(7500);
    expect((mapCallError(callErrorBytes(wire)) as BonesError).retryAfterMs).toBeNull();
  });

  it("drops an argument that names no member of its oneof and keeps the error", () => {
    const error = mapCallError(callErrorBytes({ ...wire, args: { m: {}, s: { value: { case: "string", value: "x" } } } })) as BonesError;
    expect(error.args).toEqual({ s: "x" });
    expect(error.code).toBe("GRANT_MISSING");
  });

  it("keeps an argument named __proto__ as an own property and the prototype intact", () => {
    const error = mapCallError(
      callErrorBytes({ ...wire, args: { ["__proto__"]: { value: { case: "timestamp", value: timestampFromMs(Date.UTC(2026, 0, 2, 3, 4, 5)) } } } }),
    ) as BonesError;
    expect(Object.getPrototypeOf(error.args)).toBe(Object.prototype);
    expect(Object.prototype.hasOwnProperty.call(error.args, "__proto__")).toBe(true);
    expect((Object.getOwnPropertyDescriptor(error.args, "__proto__")?.value as Date).toISOString()).toBe("2026-01-02T03:04:05.000Z");
  });

  it.each([
    [PageFailure_Kind.CURSOR_INVALID, "cursor_invalid"],
    [PageFailure_Kind.CURSOR_EXPIRED, "cursor_expired"],
    [PageFailure_Kind.CURSOR_QUERY_MISMATCH, "cursor_query_mismatch"],
    [PageFailure_Kind.RPC, "rpc"],
    [PageFailure_Kind.UNSPECIFIED, "rpc"],
  ] as const)("revives a list failure of kind %s as a page error of kind %s", (kind, expected) => {
    const error = mapCallError(callErrorBytes({ ...wire, page: { kind, deliveredPages: 2, deliveredItems: 100n } }));
    expect(error).toBeInstanceOf(PageError);
    expect(error).toMatchObject({ kind: expected, deliveredPages: 2, deliveredItems: 100 });
    expect(isCursorRejected(error)).toBe(expected !== "rpc");
  });

  it("hands anything but bytes back unchanged", () => {
    const failure = new Error("the host failed");
    expect(mapCallError(failure)).toBe(failure);
    expect(mapCallError("text")).toBe("text");
    expect(mapCallError(undefined)).toBeUndefined();
  });

  it("does not mistake an abort reason for a call error", () => {
    const abort = new AbortController();
    abort.abort();
    expect(mapCallError(abort.signal.reason)).toBe(abort.signal.reason);
  });

  const socket = { remoteAddress: "127.0.0.1", remotePort: 443, stage: WireFacts_Stage.AFTER_REQUEST_WRITE, errorCode: WireFacts_ErrorCode.CANCELED };
  const identity = { leafSha256: "0f".repeat(32), notAfter: timestampFromMs(Date.UTC(2026, 0, 2)) };

  it("revives the socket facts of a failed call", () => {
    const error = mapCallError(callErrorBytes({ ...wire, wire: { ...socket, bytesWritten: 12n, presented: identity } })) as BonesError;
    expect(error.wire).toEqual({
      remoteAddress: "127.0.0.1",
      remotePort: 443,
      stage: "after_request_write",
      bytesWritten: 12,
      errorCode: "canceled",
      presented: { leafSha256: identity.leafSha256, notAfter: new Date(Date.UTC(2026, 0, 2)) },
    });
  });

  it("revives the certificate fault and renders it last", () => {
    const refused = { ...socket, errorCode: WireFacts_ErrorCode.CERTIFICATE_REFUSED, certificate: WireFacts_CertificateFault.UNKNOWN_ISSUER };
    const error = mapCallError(callErrorBytes({ ...wire, wire: refused })) as BonesError;
    expect(error.wire?.certificate).toBe("unknown_issuer");
    expect(wireFactsLine(error.wire!).endsWith("not_after=unknown certificate=unknown_issuer")).toBe(true);
  });

  it.each([
    ["an unknown certificate fault", { certificate: 99 as number as WireFacts_CertificateFault }],
    ["an unspecified stage", { stage: WireFacts_Stage.UNSPECIFIED }],
    ["an unspecified error code", { errorCode: WireFacts_ErrorCode.UNSPECIFIED }],
    ["an unknown error code", { errorCode: 99 as number as WireFacts_ErrorCode }],
    ["an unknown TLS version", { tlsVersion: "TLSv1.1" }],
    ["an address without a port", { remotePort: undefined }],
    ["an address that is no IP literal", { remoteAddress: "localhost" }],
    ["a port past 65535", { remotePort: 65536 }],
    ["a short fingerprint", { presented: { ...identity, leafSha256: "0f" } }],
    ["an identity without an expiry", { presented: { leafSha256: identity.leafSha256 } }],
  ] as const)("drops the socket facts whole for %s and keeps the error", (_name, broken) => {
    const error = mapCallError(callErrorBytes({ ...wire, wire: { ...socket, ...broken } })) as BonesError;
    expect(error.wire).toBeUndefined();
    expect(error.code).toBe("GRANT_MISSING");
  });
});

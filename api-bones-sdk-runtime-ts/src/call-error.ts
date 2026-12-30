// SPDX-License-Identifier: MIT
import { create, fromBinary } from "@bufbuild/protobuf";
import { DurationSchema, timestampDate, timestampFromDate, type Duration } from "@bufbuild/protobuf/wkt";
import { ErrorArgSchema, ValidationFailureSchema, type ErrorArg as ErrorArgMessage } from "./generated/bones/v1/errors_pb.js";
import { PlanRequirementSchema } from "./generated/bones/v1/plan_requirement_pb.js";
import { CallErrorSchema, PageFailure_Kind, WireFacts_CertificateFault, WireFacts_ErrorCode, WireFacts_Stage, type CallError, type PresentedIdentity as PresentedIdentityMessage, type WireFacts as WireFactsMessage } from "./generated/bones/sdk/v1/boundary_pb.js";
import { BonesError, PageError, type CertificateFault, type ErrorArg, type PageErrorKind, type PresentedIdentity, type WireErrorCode, type WireFacts, type WireStage } from "./errors.js";

/** The argument a `bones.v1.ErrorArg` carries; an argument that names no member of its oneof gives `undefined`. */
function reviveArg(arg: ErrorArgMessage): ErrorArg | undefined {
  switch (arg.value.case) {
    case "string":
    case "int64":
    case "double":
      return arg.value.value;
    case "timestamp":
      return timestampDate(arg.value.value);
    default:
      return undefined;
  }
}

/** The arguments of a message, keyed by placeholder name; one that names no member of its oneof is dropped. */
function reviveArgs(source: Readonly<Record<string, ErrorArgMessage>>): Record<string, ErrorArg> {
  const args: Record<string, ErrorArg> = {};
  for (const [name, arg] of Object.entries(source)) {
    const value = reviveArg(arg);
    if (value !== undefined) Object.defineProperty(args, name, { value, enumerable: true, writable: true, configurable: true });
  }
  return args;
}

const PAGE_KINDS = new Map<PageFailure_Kind, PageErrorKind>([
  [PageFailure_Kind.CURSOR_INVALID, "cursor_invalid"],
  [PageFailure_Kind.CURSOR_EXPIRED, "cursor_expired"],
  [PageFailure_Kind.CURSOR_QUERY_MISMATCH, "cursor_query_mismatch"],
  [PageFailure_Kind.RPC, "rpc"],
]);

const WIRE_STAGES = new Map<WireFacts_Stage, WireStage>([
  [WireFacts_Stage.DNS, "dns"],
  [WireFacts_Stage.TCP_CONNECT, "tcp_connect"],
  [WireFacts_Stage.TLS_HANDSHAKE, "tls_handshake"],
  [WireFacts_Stage.BEFORE_REQUEST_WRITE, "before_request_write"],
  [WireFacts_Stage.AFTER_REQUEST_WRITE, "after_request_write"],
  [WireFacts_Stage.AFTER_RESPONSE_HEAD, "after_response_head"],
  [WireFacts_Stage.REUSED_BEFORE_REQUEST_WRITE, "reused_before_request_write"],
  [WireFacts_Stage.REUSED_AFTER_REQUEST_WRITE, "reused_after_request_write"],
  [WireFacts_Stage.REUSED_AFTER_RESPONSE_HEAD, "reused_after_response_head"],
]);

/** Each generated `ErrorCode` but `UNSPECIFIED`, under the core's name for it. */
const WIRE_ERROR_CODES: ReadonlyMap<WireFacts_ErrorCode, WireErrorCode> = new Map(
  Object.values(WireFacts_ErrorCode)
    .filter((code): code is WireFacts_ErrorCode => typeof code === "number" && code !== WireFacts_ErrorCode.UNSPECIFIED)
    .map((code) => [code, WireFacts_ErrorCode[code].toLowerCase() as WireErrorCode]),
);

/** Each generated `CertificateFault` but `UNSPECIFIED`, under the core's name for it. */
const CERTIFICATE_FAULTS: ReadonlyMap<WireFacts_CertificateFault, CertificateFault> = new Map(
  Object.values(WireFacts_CertificateFault)
    .filter((fault): fault is WireFacts_CertificateFault => typeof fault === "number" && fault !== WireFacts_CertificateFault.UNSPECIFIED)
    .map((fault) => [fault, WireFacts_CertificateFault[fault].toLowerCase() as CertificateFault]),
);

/** Whether `address` is an IPv4 or IPv6 literal as Rust parses one: no brackets, zone or leading zeros. */
function isIpLiteral(address: string): boolean {
  if (/^((25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(?!$)|$)){4}$/.test(address)) return true;
  if (!address.includes(":") || !/^[0-9a-fA-F:.]+$/.test(address)) return false;
  try {
    new URL(`http://[${address}]`);
    return true;
  } catch {
    return false;
  }
}

/** The identity `wire` names; `undefined` without a fingerprint of 64 lower-case hex characters and an expiry. */
function presentedOf(wire: PresentedIdentityMessage): PresentedIdentity | undefined {
  const { spiffeId, leafSha256, notAfter } = wire;
  if (!/^[0-9a-f]{64}$/.test(leafSha256) || notAfter === undefined || notAfter.nanos < 0 || notAfter.nanos > 999_999_999) return undefined;
  const at = timestampDate(notAfter);
  if (Number.isNaN(at.getTime())) return undefined;
  return { ...(spiffeId === undefined ? {} : { spiffeId }), leafSha256, notAfter: at };
}

/** The facts `wire` holds; `undefined` when a member is unknown or malformed, so partial facts are never handed on. */
function wireOf(wire: WireFactsMessage): WireFacts | undefined {
  const { remoteAddress, remotePort, tlsVersion, alpn, bytesWritten, bytesRead } = wire;
  if ((remoteAddress === undefined) !== (remotePort === undefined)) return undefined;
  if (remoteAddress !== undefined && !isIpLiteral(remoteAddress)) return undefined;
  if (remotePort !== undefined && remotePort > 0xffff) return undefined;
  if (tlsVersion !== undefined && tlsVersion !== "TLSv1.2" && tlsVersion !== "TLSv1.3") return undefined;
  const stage = WIRE_STAGES.get(wire.stage);
  const errorCode = WIRE_ERROR_CODES.get(wire.errorCode);
  if (stage === undefined || errorCode === undefined) return undefined;
  const presented = wire.presented === undefined ? undefined : presentedOf(wire.presented);
  if (wire.presented !== undefined && presented === undefined) return undefined;
  const certificate = CERTIFICATE_FAULTS.get(wire.certificate);
  if (wire.certificate !== WireFacts_CertificateFault.UNSPECIFIED && certificate === undefined) return undefined;
  return {
    ...(remoteAddress === undefined ? {} : { remoteAddress, remotePort }),
    stage,
    ...(tlsVersion === undefined ? {} : { tlsVersion }),
    ...(alpn === undefined ? {} : { alpn }),
    ...(bytesWritten === undefined ? {} : { bytesWritten: Number(bytesWritten) }),
    ...(bytesRead === undefined ? {} : { bytesRead: Number(bytesRead) }),
    errorCode,
    ...(presented === undefined ? {} : { presented }),
    ...(certificate === undefined ? {} : { certificate }),
    ...(wire.hopHeaders.length === 0 ? {} : { hopHeaders: wire.hopHeaders.map(({ name, value }) => ({ name, value })) }),
  };
}

/**
 * The error a decoded `bones.sdk.v1.CallError` stands for: a {@link PageError}
 * when it names a page failure, else a {@link BonesError}. An argument that
 * names no member of its oneof is dropped and the error kept; a page failure
 * of an unknown kind is read as a failed call (`rpc`).
 */
export function errorOf(message: CallError): BonesError | PageError {
  const wire = message.wire === undefined ? undefined : wireOf(message.wire);
  const init = {
    ...(wire === undefined ? {} : { wire }),
    call: message,
    code: message.code,
    emitter: message.emitter,
    platform: message.platform,
    connectCode: message.connectCode,
    message: message.message,
    args: reviveArgs(message.args),
    violations: message.violations.map((violation) => ({ field: violation.field, message: violation.message, rule: violation.rule, args: reviveArgs(violation.args) })),
    ...(message.retryAfter === undefined ? {} : { retryAfterMs: Number(message.retryAfter.seconds) * 1000 + Math.trunc(message.retryAfter.nanos / 1_000_000) }),
  };
  if (message.page === undefined) return new BonesError(init);
  return new PageError(init, {
    kind: PAGE_KINDS.get(message.page.kind) ?? "rpc",
    deliveredPages: message.page.deliveredPages,
    deliveredItems: Number(message.page.deliveredItems),
  });
}

/** The `bones.v1.ErrorArg` that revives to `value`. */
function argMessage(value: ErrorArg): ErrorArgMessage {
  if (typeof value === "string") return create(ErrorArgSchema, { value: { case: "string", value } });
  if (typeof value === "bigint") return create(ErrorArgSchema, { value: { case: "int64", value } });
  if (typeof value === "number") return create(ErrorArgSchema, { value: { case: "double", value } });
  return create(ErrorArgSchema, { value: { case: "timestamp", value: timestampFromDate(value) } });
}

function argMessages(args: Readonly<Record<string, ErrorArg>>): Record<string, ErrorArgMessage> {
  return Object.fromEntries(Object.entries(args).map(([name, value]) => [name, argMessage(value)]));
}

/** `milliseconds` as a `google.protobuf.Duration`; `undefined` when it names no wait. */
function durationOf(milliseconds: number | null): Duration | undefined {
  if (milliseconds === null || !Number.isFinite(milliseconds) || milliseconds < 0) return undefined;
  return create(DurationSchema, { seconds: BigInt(Math.trunc(milliseconds / 1000)), nanos: Math.trunc((milliseconds % 1000) * 1_000_000) });
}

/**
 * The `bones.sdk.v1.CallError` that states `error` to the core: its `call`,
 * with the arguments, violations and wait that an error built in TypeScript
 * holds beside it. The page failure and the socket facts are left out. A plan
 * requirement that could not be read is stated as an unreadable one, so the
 * refusal stays one that no wait cures.
 */
export function callErrorOf(error: BonesError): CallError {
  const { call } = error;
  const waitable = error.connectCode === "unavailable" || error.connectCode === "resource_exhausted";
  const unreadablePlan = call.planRequirement === undefined && waitable && !error.retryable;
  return {
    ...call,
    page: undefined,
    wire: undefined,
    args: Object.keys(call.args).length > 0 ? call.args : argMessages(error.args),
    violations:
      call.violations.length > 0
        ? call.violations
        : error.violations.map(({ field, message, rule, args }) => create(ValidationFailureSchema, { field, message, rule, args: argMessages(args) })),
    retryAfter: call.retryAfter ?? durationOf(error.retryAfterMs),
    planRequirement: unreadablePlan ? create(PlanRequirementSchema) : call.planRequirement,
  };
}

/**
 * The error a caller sees for what a Rust export rejected with. The core
 * rejects with `bones.sdk.v1.CallError` bytes only: those are revived into
 * their error class, and anything else (a host failure, an abort) is given
 * back unchanged.
 */
export function mapCallError(rejection: unknown): unknown {
  return rejection instanceof Uint8Array ? errorOf(fromBinary(CallErrorSchema, rejection)) : rejection;
}

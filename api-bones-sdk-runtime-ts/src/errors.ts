// SPDX-License-Identifier: MIT
/**
 * The error model a generated wrapper raises. The Rust core sorts every
 * failure into these fields; the runtime only revives them into classes.
 */
import { create } from "@bufbuild/protobuf";
import { CallErrorSchema, type CallError, type WireFacts_CertificateFault, type WireFacts_ErrorCode } from "./generated/bones/sdk/v1/boundary_pb.js";
import { PlanRequirementKind } from "./generated/bones/v1/plan_requirement_pb.js";

/** One typed argument of an error message, as the wrapper revives it. */
export type ErrorArg = string | bigint | number | Date;

/** One field violation of a refused request. */
export interface Violation {
  /** The JSON Pointer (RFC 6901) to the offending field; empty for the request as a whole. */
  readonly field: string;
  /** The diagnostic text, for logs. Clients render `formatError` instead. */
  readonly message: string;
  /** The machine-readable rule that failed, such as `min_length`; empty when it names none. */
  readonly rule: string;
  /** The arguments of the message for `rule`, keyed by placeholder name. */
  readonly args: Readonly<Record<string, ErrorArg>>;
}

/** How far an attempt got on its connection; `reused_*` rode a connection that already existed. */
export type WireStage =
  | "dns"
  | "tcp_connect"
  | "tls_handshake"
  | "before_request_write"
  | "after_request_write"
  | "after_response_head"
  | "reused_before_request_write"
  | "reused_after_request_write"
  | "reused_after_response_head";

/** The closed vocabulary the Rust core names a socket failure with. */
export type WireErrorCode = Lowercase<Exclude<keyof typeof WireFacts_ErrorCode, "UNSPECIFIED">>;

/** Why a certificate was refused, as the Rust core names it. */
export type CertificateFault = Lowercase<Exclude<keyof typeof WireFacts_CertificateFault, "UNSPECIFIED">>;

/** The client certificate a handshake sent. */
export interface PresentedIdentity {
  /** The `spiffe://` URI SAN of the leaf; absent when it names none. */
  readonly spiffeId?: string;
  /** SHA-256 of the leaf DER, 64 lower-case hex characters. */
  readonly leafSha256: string;
  readonly notAfter: Date;
}

/** A response header naming a hop on the path. */
export interface HopHeader {
  readonly name: string;
  readonly value: string;
}

/**
 * The socket facts of a failed call. Only the Node transport states them: a
 * browser's `fetch` exposes no socket, so there they are present only for a
 * non-Connect HTTP 5xx.
 */
export interface WireFacts {
  /** An IP literal without brackets; present exactly with `remotePort`. */
  readonly remoteAddress?: string;
  readonly remotePort?: number;
  readonly stage: WireStage;
  readonly tlsVersion?: "TLSv1.2" | "TLSv1.3";
  readonly alpn?: string;
  /** The connection's cumulative total when the call failed. */
  readonly bytesWritten?: number;
  /** The connection's cumulative total when the call failed. */
  readonly bytesRead?: number;
  readonly errorCode: WireErrorCode;
  readonly presented?: PresentedIdentity;
  /** Present only when `errorCode` is `certificate_refused`. */
  readonly certificate?: CertificateFault;
  /** The hop headers of a non-Connect HTTP 5xx; absent for any other failure. */
  readonly hopHeaders?: readonly HopHeader[];
}

/** `at` in RFC 3339 UTC to the second; a time before 1970 reads as the epoch, as in Rust. */
function rfc3339(at: Date): string {
  return new Date(Math.max(0, Math.floor(at.getTime() / 1000)) * 1000).toISOString().replace(".000Z", "Z");
}

/** The log line of `facts`, byte-identical to the Rust `Display` of the same facts. */
export function wireFactsLine(facts: WireFacts): string {
  const { remoteAddress, remotePort, presented } = facts;
  const remote =
    remoteAddress === undefined || remotePort === undefined ? "unknown" : `${remoteAddress.includes(":") ? `[${remoteAddress}]` : remoteAddress}:${remotePort}`;
  return [
    `remote=${remote}`,
    `stage=${facts.stage}`,
    `tls_version=${facts.tlsVersion ?? "unknown"}`,
    `alpn=${facts.alpn ?? "unknown"}`,
    `bytes_written=${facts.bytesWritten ?? "unknown"}`,
    `bytes_read=${facts.bytesRead ?? "unknown"}`,
    `error_code=${facts.errorCode}`,
    `spiffe_id=${presented?.spiffeId ?? "unknown"}`,
    `leaf_sha256=${presented?.leafSha256 ?? "unknown"}`,
    `not_after=${presented === undefined ? "unknown" : rfc3339(presented.notAfter)}`,
    ...(facts.certificate === undefined ? [] : [`certificate=${facts.certificate}`]),
  ].join(" ");
}

/** The fields the Rust core reports for a failed call. */
export interface BonesErrorInit {
  /** The emitted error code, such as `GRANT_MISSING`. */
  readonly code: string;
  /** The emitting deployable. */
  readonly emitter: string;
  /** The platform `ErrorCode` the Rust core maps the refusal to, such as `FORBIDDEN`. */
  readonly platform: string;
  /** The Connect code of the refusal, in its lower-case wire form. */
  readonly connectCode: string;
  /** The message arguments, keyed by placeholder name. */
  readonly args?: Readonly<Record<string, ErrorArg>>;
  /** The diagnostic text, for logs. Clients render {@link formatError} instead. */
  readonly message: string;
  /**
   * The whole milliseconds a `resource_exhausted` refusal named in its
   * `retry-after`; absent when it named none.
   */
  readonly retryAfterMs?: number;
  /** The field violations the refusal carried, in detail order. */
  readonly violations?: readonly Violation[];
  /** The socket facts of the failed attempt; absent when none were recorded. */
  readonly wire?: WireFacts;
  /** The `bones.sdk.v1.CallError` the core failed with; absent for an error built in TypeScript. */
  readonly call?: CallError;
}

/** A failed call. A generated wrapper extends it once per service. */
export class BonesError extends Error {
  override name = "BonesError";
  readonly code: string;
  readonly emitter: string;
  readonly platform: string;
  readonly connectCode: string;
  readonly args: Readonly<Record<string, ErrorArg>>;
  /** The wait the refusal named, in milliseconds; `null` when it named none. */
  readonly retryAfterMs: number | null;
  /** The field violations the refusal carried, in detail order; empty when it carried none. */
  readonly violations: readonly Violation[];
  /** The socket facts of the failed attempt; absent when none were recorded. */
  readonly wire?: WireFacts;
  /**
   * The `bones.sdk.v1.CallError` this error stands for, as the library's error
   * readers take it; an error built in TypeScript holds its identity and
   * message alone. Not enumerable: its 64-bit members are `bigint`, which
   * `JSON.stringify` refuses.
   */
  declare readonly call: CallError;
  /** Whether the refusal carried a `PlanRequirement`, readable or not. */
  readonly #planRefused: boolean;

  constructor(init: BonesErrorInit) {
    super(init.message);
    this.code = init.code;
    this.emitter = init.emitter;
    this.platform = init.platform;
    this.connectCode = init.connectCode;
    this.args = init.args ?? {};
    this.retryAfterMs = init.retryAfterMs ?? null;
    this.violations = init.violations ?? [];
    if (init.wire !== undefined) this.wire = init.wire;
    const { code, emitter, platform, connectCode, message } = init;
    const call = init.call ?? create(CallErrorSchema, { code, emitter, platform, connectCode, message });
    this.#planRefused = call.planRequirement !== undefined;
    const unreadable = call.planRequirement?.kind === PlanRequirementKind.UNSPECIFIED;
    Object.defineProperty(this, "call", { value: unreadable ? { ...call, planRequirement: undefined } : call });
  }

  /**
   * Whether the same call may be made again: the server was unavailable or
   * throttling. A `resource_exhausted` refusal waits {@link retryAfterMs} first.
   * A refusal carrying a `PlanRequirement`, readable or not, is never
   * retryable: waiting does not change the plan.
   */
  get retryable(): boolean {
    if (this.#planRefused) return false;
    return this.connectCode === "unavailable" || this.connectCode === "resource_exhausted";
  }
}

/** Why a page of a list could not be delivered. */
export type PageErrorKind = "cursor_invalid" | "cursor_expired" | "cursor_query_mismatch" | "rpc";

/** The page-level detail the Rust core attaches to a list failure. */
export interface PageDetail {
  readonly kind: PageErrorKind;
  readonly deliveredPages: number;
  readonly deliveredItems: number;
}

/** A list failed part-way: what was delivered before it, and why it stopped. */
export class PageError extends BonesError {
  override name = "PageError";
  readonly kind: PageErrorKind;
  readonly deliveredPages: number;
  readonly deliveredItems: number;

  constructor(init: BonesErrorInit, page: PageDetail) {
    super(init);
    this.kind = page.kind;
    this.deliveredPages = page.deliveredPages;
    this.deliveredItems = page.deliveredItems;
  }
}

/** Whether the server refused the list's position rather than the call itself. */
export function isCursorRejected(error: unknown): boolean {
  return error instanceof PageError && error.kind !== "rpc";
}

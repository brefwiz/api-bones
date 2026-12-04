// SPDX-License-Identifier: MIT
/**
 * The encoding half of `bones.v1.ErrorInfo`: the typed argument shape, its
 * bounds and the wire encoders. Imports only the wire primitives, so a bundle
 * that stamps an error code carries none of the error decoders.
 */

import type { ErrorInfo } from "./error-info.js";
import { putLen, putString, putVarint } from "./wire.js";

/** The most arguments one error message carries. */
export const MAX_ERROR_ARGS = 32;
/** The longest string argument value, in bytes. */
export const MAX_ERROR_ARG_STRING_BYTES = 1024;

const ARG_KEY_PATTERN = /^[a-z][a-z0-9_]{0,63}$/;
const MIN_TIMESTAMP_SECONDS = -62_135_596_800n;
const MAX_TIMESTAMP_SECONDS = 253_402_300_799n;

/**
 * One typed argument of an error message, the TypeScript shape of
 * `bones.v1.ErrorArg`. The viewer's client formats it in the viewer's locale,
 * so a service carries the value and never an interpolated string.
 *
 * An `int64` is a `bigint`, so a value above 2^53 stays exact.
 */
export type ErrorArg =
  | { readonly kind: "string"; readonly value: string }
  | { readonly kind: "int64"; readonly value: bigint }
  | { readonly kind: "double"; readonly value: number }
  | { readonly kind: "timestamp"; readonly seconds: bigint; readonly nanos: number };

/** Why a set of error arguments is refused. */
export type ErrorArgReason =
  | "too-many"
  | "invalid-key"
  | "string-too-long"
  | "non-finite-double"
  | "invalid-timestamp"
  | "string-forbidden-char"
  | "int64-range"
  | "malformed";

/** The shared snake_case rule names of the argument bounds. */
export type ErrorArgRule =
  | "too_many_args"
  | "arg_key_format"
  | "string_too_long"
  | "string_forbidden_char"
  | "non_finite_double"
  | "timestamp_range"
  | "int64_range"
  | "malformed_args";

const ARG_RULES: Readonly<Record<ErrorArgReason, ErrorArgRule>> = {
  "too-many": "too_many_args",
  "invalid-key": "arg_key_format",
  "string-too-long": "string_too_long",
  "string-forbidden-char": "string_forbidden_char",
  "non-finite-double": "non_finite_double",
  "invalid-timestamp": "timestamp_range",
  "int64-range": "int64_range",
  malformed: "malformed_args",
};

const MIN_INT64 = -(2n ** 63n);
const MAX_INT64 = 2n ** 63n - 1n;
const FORBIDDEN_CHAR = /[\p{Cc}\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069]/u;

function byteOrder(a: string, b: string): number {
  const x = new TextEncoder().encode(a);
  const y = new TextEncoder().encode(b);
  for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] - y[i];
  return x.length - y.length;
}

/**
 * Error arguments out of bounds. Arguments are bounded on construction and on
 * decode, and never truncated to fit.
 */
export class ErrorArgError extends Error {
  override name = "ErrorArgError";
  /** The shared snake_case rule name, equal across languages. */
  readonly rule: ErrorArgRule;

  constructor(
    /** The bound that failed. */
    readonly reason: ErrorArgReason,
    /** The argument name, absent for `too-many`. */
    readonly key?: string,
  ) {
    super(key === undefined ? `error arguments: ${reason}` : `error argument ${JSON.stringify(key)}: ${reason}`);
    this.rule = ARG_RULES[reason];
  }
}

/** The reason one argument is out of bounds, if it is. */
function argProblem(key: string, arg: ErrorArg): ErrorArgReason | undefined {
  if (!ARG_KEY_PATTERN.test(key)) return "invalid-key";
  switch (arg.kind) {
    case "string":
      if (new TextEncoder().encode(arg.value).length > MAX_ERROR_ARG_STRING_BYTES) return "string-too-long";
      return FORBIDDEN_CHAR.test(arg.value) ? "string-forbidden-char" : undefined;
    case "int64":
      return arg.value >= MIN_INT64 && arg.value <= MAX_INT64 ? undefined : "int64-range";
    case "double":
      return Number.isFinite(arg.value) ? undefined : "non-finite-double";
    case "timestamp":
      return arg.seconds >= MIN_TIMESTAMP_SECONDS &&
        arg.seconds <= MAX_TIMESTAMP_SECONDS &&
        Number.isInteger(arg.nanos) &&
        arg.nanos >= 0 &&
        arg.nanos < 1_000_000_000
        ? undefined
        : "invalid-timestamp";
    default:
      return undefined;
  }
}

/**
 * Check an argument set: at most {@link MAX_ERROR_ARGS} arguments, names
 * matching `^[a-z][a-z0-9_]{0,63}$`, strings of at most
 * {@link MAX_ERROR_ARG_STRING_BYTES} bytes, finite doubles and in-range
 * timestamps.
 *
 * @throws {@link ErrorArgError} on the first violation.
 */
export function validateErrorArgs(args: ReadonlyMap<string, ErrorArg>): void {
  if (args.size > MAX_ERROR_ARGS) throw new ErrorArgError("too-many");
  for (const key of [...args.keys()].sort(byteOrder)) {
    const reason = argProblem(key, args.get(key) as ErrorArg);
    if (reason) throw new ErrorArgError(reason, key);
  }
}

function encodeArg(arg: ErrorArg): number[] {
  const out: number[] = [];
  switch (arg.kind) {
    case "string":
      putLen(out, 1, new TextEncoder().encode(arg.value));
      break;
    case "int64":
      out.push(2 << 3);
      putVarint(out, arg.value);
      break;
    case "double": {
      out.push((3 << 3) | 1);
      const raw = new DataView(new ArrayBuffer(8));
      raw.setFloat64(0, arg.value, true);
      for (let i = 0; i < 8; i++) out.push(raw.getUint8(i));
      break;
    }
    case "timestamp": {
      const timestamp: number[] = [];
      if (arg.seconds !== 0n) {
        timestamp.push(1 << 3);
        putVarint(timestamp, arg.seconds);
      }
      if (arg.nanos !== 0) {
        timestamp.push(2 << 3);
        putVarint(timestamp, BigInt(arg.nanos));
      }
      putLen(out, 4, timestamp);
      break;
    }
  }
  return out;
}

/** Map entries in name order, as `bones.v1.ErrorInfo.args` and `ValidationFailure.args`. */
export function putArgs(out: number[], field: number, args: ReadonlyMap<string, ErrorArg>): void {
  for (const key of [...args.keys()].sort()) {
    const entry: number[] = [];
    putLen(entry, 1, new TextEncoder().encode(key));
    putLen(entry, 2, encodeArg(args.get(key) as ErrorArg));
    putLen(out, field, entry);
  }
}

/**
 * Wire bytes of an `ErrorInfo` that carries no arguments. Kept apart from
 * {@link encodeErrorInfo} so a bundle that only stamps a code leaves the
 * argument encoder and its bounds out.
 */
export function encodeErrorCode(code: string, emitter: string): Uint8Array {
  const out: number[] = [];
  putString(out, 1, code);
  putString(out, 2, emitter);
  return Uint8Array.from(out);
}

/**
 * Protobuf wire bytes. Empty fields are omitted, as proto3 specifies.
 *
 * @throws {@link ErrorArgError} when the arguments break the bounds.
 */
export function encodeErrorInfo(info: ErrorInfo): Uint8Array {
  const args = info.args ?? new Map<string, ErrorArg>();
  validateErrorArgs(args);
  const out = Array.from(encodeErrorCode(info.code, info.emitter));
  putArgs(out, 4, args);
  return Uint8Array.from(out);
}

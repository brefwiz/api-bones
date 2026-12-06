// SPDX-License-Identifier: MIT
/**
 * The typed argument shape of `bones.v1.ErrorInfo` and its bounds. Decoding
 * and encoding both check the bounds; the wire encoders live in
 * `error-encode.ts`, so a client that only decodes carries none of them.
 */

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

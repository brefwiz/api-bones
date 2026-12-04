// SPDX-License-Identifier: MIT
/**
 * The emitted error code, carried across a Connect call.
 *
 * A refused call reaches the caller as a Connect code (`not_found`,
 * `permission_denied`, ...), which is too coarse to say why the emitter
 * refused. The emitter names the reason with an error code and attaches it to
 * the Connect error as a `bones.v1.ErrorInfo` detail, together with the
 * emitting deployable.
 *
 * This is the TypeScript half of `src/connect/error_info.rs`; both answer
 * `tests/features/connect_error_info.feature`.
 *
 * {@link BonesError.message} ends with the canonical token
 * `[bones-error code=<CODE> emitter=<name>]`, so the code survives
 * any reporter that keeps only text. The values arrive from the remote peer and
 * must not be able to forge or break the surrounding text, so a detail whose
 * code or emitter breaks the token grammar is treated as absent, and at most
 * {@link MAX_ERROR_INFOS} details of an error are examined.
 */

import type { ConnectError } from "@connectrpc/connect";

import {
  ErrorArgError,
  MAX_ERROR_ARGS,
  MAX_ERROR_ARG_STRING_BYTES,
  encodeErrorCode,
  encodeErrorInfo,
  putArgs,
  validateErrorArgs,
  type ErrorArg,
  type ErrorArgReason,
  type ErrorArgRule,
} from "./error-encode.js";
import { putString, wireFields, type WireValue } from "./wire.js";

export {
  ErrorArgError,
  MAX_ERROR_ARGS,
  MAX_ERROR_ARG_STRING_BYTES,
  encodeErrorCode,
  encodeErrorInfo,
  validateErrorArgs,
  type ErrorArg,
  type ErrorArgReason,
  type ErrorArgRule,
};

/** The fully-qualified protobuf name of the detail message. */
export const ERROR_INFO_TYPE = "bones.v1.ErrorInfo";

const TYPE_URL_PREFIX = "type.googleapis.com/";

const CODE_PATTERN = /^[A-Z][A-Z0-9_]{0,127}$/;
const EMITTER_PATTERN = /^[a-z0-9][a-z0-9._-]{0,127}$/;

/** The most `ErrorInfo` details of one error that are examined. */
export const MAX_ERROR_INFOS = 4;

/** The wire shape of `bones.v1.ErrorInfo`. Empty strings mean "not stamped". */
export interface ErrorInfo {
  /** The emitted error code, e.g. `GRANT_MISSING`. */
  code: string;
  /** The emitting deployable. */
  emitter: string;
  /**
   * Typed arguments of the message for `code`, keyed by placeholder name.
   * They never enter the text token. A decoded value always has the map.
   */
  args?: ReadonlyMap<string, ErrorArg>;
}

/** What an SDK error type exposes so a caller never parses text for the code. */
export interface CarriesErrorInfo {
  /** The emitted error code. */
  readonly code: string | undefined;
  /** The emitting deployable. */
  readonly emitter: string | undefined;
  /** The typed arguments of the message for the code, empty when none. */
  readonly args: ReadonlyMap<string, ErrorArg>;
}

function textOf(payload: Uint8Array): string | undefined {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(payload);
  } catch {
    return undefined;
  }
}

/** One `ErrorArg`: `undefined` is malformed, `null` is a message with no oneof member set. */
function decodeArg(bytes: Uint8Array): ErrorArg | null | undefined {
  const fields = wireFields(bytes);
  if (!fields) return undefined;
  let arg: ErrorArg | null = null;
  for (const [field, wire] of fields) {
    if (field === 1 && wire.type === "len") {
      const value = textOf(wire.value);
      if (value === undefined) return undefined;
      arg = { kind: "string", value };
    } else if (field === 2 && wire.type === "varint") {
      arg = { kind: "int64", value: BigInt.asIntN(64, wire.value) };
    } else if (field === 3 && wire.type === "fixed64") {
      const raw = new DataView(wire.value.buffer, wire.value.byteOffset, 8);
      arg = { kind: "double", value: raw.getFloat64(0, true) };
    } else if (field === 4 && wire.type === "len") {
      const timestamp = wireFields(wire.value);
      if (!timestamp) return undefined;
      let seconds = 0n;
      let nanos = 0;
      for (const [tsField, tsWire] of timestamp) {
        if (tsWire.type !== "varint") continue;
        if (tsField === 1) seconds = BigInt.asIntN(64, tsWire.value);
        else if (tsField === 2) nanos = Number(BigInt.asIntN(32, tsWire.value));
      }
      arg = { kind: "timestamp", seconds, nanos };
    }
  }
  return arg;
}

/** The `field`, `message` and `rule` strings of a validation failure; `undefined` when one is malformed text. */
function failureScalars(
  fields: Array<[number, WireValue]>,
): { field: string; message: string; rule: string } | undefined {
  const failure = { field: "", message: "", rule: "" };
  for (const [field, wire] of fields) {
    if (field < 1 || field > 3 || wire.type !== "len") continue;
    const text = textOf(wire.value);
    if (text === undefined) return undefined;
    if (field === 1) failure.field = text;
    else if (field === 2) failure.message = text;
    else failure.rule = text;
  }
  return failure;
}

/**
 * Decode the `args` map entries among `fields`. `undefined` is malformed or
 * out of bounds; an entry with no value is dropped and the last duplicate key
 * wins.
 */
function decodeArgs(
  fields: Array<[number, WireValue]>,
  field: number,
  check = true,
): Map<string, ErrorArg> | undefined {
  const args = new Map<string, ErrorArg>();
  for (const [number, wire] of fields) {
    if (number !== field || wire.type !== "len") continue;
    const entry = wireFields(wire.value);
    if (!entry) return undefined;
    let key = "";
    let arg: ErrorArg | null = null;
    for (const [entryField, entryWire] of entry) {
      if (entryField === 1 && entryWire.type === "len") {
        const text = textOf(entryWire.value);
        if (text === undefined) return undefined;
        key = text;
      } else if (entryField === 2 && entryWire.type === "len") {
        const decoded = decodeArg(entryWire.value);
        if (decoded === undefined) return undefined;
        arg = decoded;
      }
    }
    if (arg) args.set(key, arg);
  }
  if (!check) return args;
  try {
    validateErrorArgs(args);
  } catch {
    return undefined;
  }
  return args;
}

/**
 * Decode protobuf wire bytes. Unknown fields are skipped; malformed input, or
 * arguments that break the bounds, yield `undefined`.
 */
export function decodeErrorInfo(bytes: Uint8Array): ErrorInfo | undefined {
  const fields = wireFields(bytes);
  if (!fields) return undefined;
  const info: { code: string; emitter: string } = { code: "", emitter: "" };
  for (const [field, wire] of fields) {
    if ((field !== 1 && field !== 2) || wire.type !== "len") continue;
    const text = textOf(wire.value);
    if (text === undefined) return undefined;
    if (field === 1) info.code = text;
    else info.emitter = text;
  }
  const args = decodeArgs(fields, 4);
  return args ? { ...info, args } : undefined;
}

/** The wire shape of `bones.v1.ValidationFailure`. */
export interface ValidationFailureDetail {
  /** JSON Pointer to the failing field. */
  field: string;
  /** The English message, the fallback when the catalog has no string. */
  message: string;
  /** The machine-readable rule that failed. Empty when it names no rule. */
  rule: string;
  /** Typed arguments of the message for `rule`, keyed by placeholder name. */
  args?: ReadonlyMap<string, ErrorArg>;
}

/**
 * Protobuf wire bytes of a validation failure.
 *
 * @throws {@link ErrorArgError} when the arguments break the bounds.
 */
export function encodeValidationFailure(failure: ValidationFailureDetail): Uint8Array {
  const args = failure.args ?? new Map<string, ErrorArg>();
  validateErrorArgs(args);
  const out: number[] = [];
  putString(out, 1, failure.field);
  putString(out, 2, failure.message);
  putString(out, 3, failure.rule);
  putArgs(out, 4, args);
  return Uint8Array.from(out);
}

/**
 * A validation failure whose arguments break the bounds, or do not decode, is
 * kept with the refusal in place of its arguments. `undefined` only when the
 * message bytes are malformed.
 */
export function decodeValidationFailureKept(
  bytes: Uint8Array,
): (Omit<ValidationFailureDetail, "args"> & { args: ReadonlyMap<string, ErrorArg> | ErrorArgError }) | undefined {
  const fields = wireFields(bytes);
  if (!fields) return undefined;
  const failure = failureScalars(fields);
  if (!failure) return undefined;
  const args = decodeArgs(fields, 4, false);
  if (!args) return { ...failure, args: new ErrorArgError("malformed") };
  try {
    validateErrorArgs(args);
  } catch (error) {
    if (error instanceof ErrorArgError) return { ...failure, args: error };
    throw error;
  }
  return { ...failure, args };
}

/** Decode a validation failure; `undefined` when malformed or the arguments break the bounds. */
export function decodeValidationFailure(bytes: Uint8Array): ValidationFailureDetail | undefined {
  const fields = wireFields(bytes);
  if (!fields) return undefined;
  const failure = failureScalars(fields);
  if (!failure) return undefined;
  const args = decodeArgs(fields, 4);
  return args ? { ...failure, args } : undefined;
}

/** Whether the code is grammar-valid and the emitter is grammar-valid or not yet stamped. */
function isWellFormed(info: ErrorInfo): boolean {
  return CODE_PATTERN.test(info.code) && (info.emitter === "" || EMITTER_PATTERN.test(info.emitter));
}

/**
 * The well-formed `bones.v1.ErrorInfo` details of a Connect error, in order.
 *
 * Only the first {@link MAX_ERROR_INFOS} such details are examined, and one
 * whose code or emitter breaks the token grammar is dropped.
 */
export function errorInfosOf(err: ConnectError): ErrorInfo[] {
  const found: ErrorInfo[] = [];
  let examined = 0;
  for (const detail of err.details) {
    const { type, value } = detail as { type?: unknown; value?: unknown };
    if (typeof type !== "string" || !(value instanceof Uint8Array)) continue;
    const name = type.startsWith(TYPE_URL_PREFIX) ? type.slice(TYPE_URL_PREFIX.length) : type;
    if (name !== ERROR_INFO_TYPE) continue;
    if (examined++ >= MAX_ERROR_INFOS) break;
    const info = decodeErrorInfo(value);
    if (info && isWellFormed(info)) found.push(info);
  }
  return found;
}

/** The fully-qualified protobuf name of the validation detail message. */
export const VALIDATION_FAILURE_TYPE = "bones.v1.ValidationFailure";

/**
 * The well-formed `bones.v1.ValidationFailure` details of a Connect error, in
 * detail order, each with its typed arguments.
 *
 * A detail that does not decode, or whose arguments break the bounds, is
 * treated as absent. Nothing is truncated: every violation is returned.
 */
export function violationsOf(err: ConnectError): ValidationFailureDetail[] {
  const found: ValidationFailureDetail[] = [];
  for (const detail of err.details) {
    const { type, value } = detail as { type?: unknown; value?: unknown };
    if (typeof type !== "string" || !(value instanceof Uint8Array)) continue;
    const name = type.startsWith(TYPE_URL_PREFIX) ? type.slice(TYPE_URL_PREFIX.length) : type;
    if (name !== VALIDATION_FAILURE_TYPE) continue;
    const failure = decodeValidationFailure(value);
    if (failure) found.push(failure);
  }
  return found;
}

/** The first well-formed `bones.v1.ErrorInfo` detail of a Connect error, if it has one. */
export function errorInfoOf(err: ConnectError): ErrorInfo | undefined {
  return errorInfosOf(err)[0];
}

/**
 * The canonical text token, or `undefined` when the code or emitter
 * is empty or does not match the token grammar.
 */
export function errorToken(info: ErrorInfo): string | undefined {
  if (
    !CODE_PATTERN.test(info.code) ||
    !EMITTER_PATTERN.test(info.emitter)
  ) {
    return undefined;
  }
  return `[bones-error code=${info.code} emitter=${info.emitter}]`;
}

/** `message` followed by the canonical token, when there is a token to render. */
export function messageWithToken(message: string, info: ErrorInfo | undefined): string {
  const token = info ? errorToken(info) : undefined;
  return token ? `${message} ${token}` : message;
}

/**
 * A Connect failure as an SDK Layer 2 error: `code` and `emitter` are
 * readable, and `message` ends with the canonical token.
 */
export class BonesError extends Error implements CarriesErrorInfo {
  override name = "BonesError";
  /** The emitted error code. */
  readonly code: string | undefined;
  /** The emitting deployable. */
  readonly emitter: string | undefined;
  /** The typed arguments of the message for the code, empty when none. */
  readonly args: ReadonlyMap<string, ErrorArg>;
  /** The Connect failure this wraps. */
  readonly cause: ConnectError;

  constructor(cause: ConnectError) {
    const info = errorInfoOf(cause);
    super(messageWithToken(cause.message, info));
    this.cause = cause;
    this.code = info?.code || undefined;
    this.emitter = info?.emitter || undefined;
    this.args = info?.args ?? new Map();
  }

  /** The SDK error for a Connect failure, the way `ConnectError.from` is for any reason. */
  static from(reason: ConnectError): BonesError {
    return new BonesError(reason);
  }
}

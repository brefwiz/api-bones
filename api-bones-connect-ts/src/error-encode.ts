// SPDX-License-Identifier: MIT
/**
 * The encoding half of `bones.v1.ErrorInfo` and `bones.v1.ValidationFailure`:
 * the wire encoders. A server or test-side module; a client that only decodes
 * errors never imports it.
 */

import { validateErrorArgs, type ErrorArg } from "./error-args.js";
import type { ErrorInfo, ValidationFailureDetail } from "./error-info.js";
import { encodeErrorCode } from "./error-code-encode.js";
import { putLen, putString, putVarint } from "./wire-write.js";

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

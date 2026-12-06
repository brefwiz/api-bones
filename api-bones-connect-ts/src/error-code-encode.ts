// SPDX-License-Identifier: MIT
/**
 * The argument-free `bones.v1.ErrorInfo` encoding. A leaf module of its own:
 * a bundle that only stamps a code imports it without the argument encoders
 * of `error-encode.ts` or the bounds they check.
 */

import { putString } from "./wire-write.js";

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

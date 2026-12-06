// SPDX-License-Identifier: MIT
/**
 * Protobuf wire writers: varint and length-delimited encoders. A leaf module
 * kept apart from the reader (`wire.ts`) so a client that only decodes
 * carries none of them.
 */

/** Append `value` as an unsigned 64-bit varint. */
export function putVarint(out: number[], value: bigint): void {
  let rest = BigInt.asUintN(64, value);
  while (rest > 0x7fn) {
    out.push(Number(rest & 0x7fn) | 0x80);
    rest >>= 7n;
  }
  out.push(Number(rest));
}

/** Append a length-delimited `field` carrying `payload`. */
export function putLen(out: number[], field: number, payload: ArrayLike<number>): void {
  out.push((field << 3) | 2);
  putVarint(out, BigInt(payload.length));
  for (let i = 0; i < payload.length; i++) out.push(payload[i]);
}

/** Append a string `field`; an empty string is omitted, as proto3 specifies. */
export function putString(out: number[], field: number, value: string): void {
  if (value !== "") putLen(out, field, new TextEncoder().encode(value));
}

// SPDX-License-Identifier: MIT
/**
 * Protobuf wire primitives: varint and length-delimited writers and a
 * field-by-field reader. A leaf module, so a bundle that only frames or
 * reads wire bytes carries neither the error decoders nor the localizer.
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

function takeVarint(bytes: Uint8Array, at: number): [number, number] | undefined {
  let value = 0;
  for (let i = 0; i < 5 && at + i < bytes.length; i++) {
    const byte = bytes[at + i];
    value += (byte & 0x7f) * 2 ** (7 * i);
    if ((byte & 0x80) === 0) return [value, at + i + 1];
  }
  return undefined;
}

/** A varint of up to 10 bytes, read as the unsigned 64-bit value. */
function takeVarint64(bytes: Uint8Array, at: number): [bigint, number] | undefined {
  let value = 0n;
  for (let i = 0; i < 10 && at + i < bytes.length; i++) {
    const byte = bytes[at + i];
    value |= BigInt(byte & 0x7f) << BigInt(7 * i);
    if ((byte & 0x80) === 0) return [BigInt.asUintN(64, value), at + i + 1];
  }
  return undefined;
}

export type WireValue =
  | { readonly type: "varint"; readonly value: bigint }
  | { readonly type: "fixed64"; readonly value: Uint8Array }
  | { readonly type: "len"; readonly value: Uint8Array }
  | { readonly type: "skipped" };

/** Every field of a message in order, or `undefined` when the bytes are malformed. */
export function wireFields(bytes: Uint8Array): Array<[number, WireValue]> | undefined {
  const fields: Array<[number, WireValue]> = [];
  let at = 0;
  while (at < bytes.length) {
    const tag = takeVarint(bytes, at);
    if (!tag) return undefined;
    at = tag[1];
    const field = Math.floor(tag[0] / 8);
    switch (tag[0] % 8) {
      case 0: {
        const varint = takeVarint64(bytes, at);
        if (!varint) return undefined;
        at = varint[1];
        fields.push([field, { type: "varint", value: varint[0] }]);
        break;
      }
      case 1:
        if (at + 8 > bytes.length) return undefined;
        fields.push([field, { type: "fixed64", value: bytes.subarray(at, at + 8) }]);
        at += 8;
        break;
      case 5:
        at += 4;
        if (at > bytes.length) return undefined;
        fields.push([field, { type: "skipped" }]);
        break;
      case 2: {
        const length = takeVarint(bytes, at);
        if (!length) return undefined;
        const start = length[1];
        const end = start + length[0];
        if (end > bytes.length) return undefined;
        fields.push([field, { type: "len", value: bytes.subarray(start, end) }]);
        at = end;
        break;
      }
      default:
        return undefined;
    }
  }
  return fields;
}

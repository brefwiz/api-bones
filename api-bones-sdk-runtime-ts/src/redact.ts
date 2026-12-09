// SPDX-License-Identifier: MIT

/** What stands in print for the value of a field declared `debug_redact`. */
const REDACTED = "[redacted]";

const INSPECT = Symbol.for("nodejs.util.inspect.custom");

/** One member of a message: its property, the property of the declared oneof that holds it, if one does, whether it is repeated or a map, and whether print leaves it out. */
export interface RedactionMember {
  readonly name: string;
  readonly oneof?: string;
  readonly shape?: "list" | "map";
  /** A redacted member that print leaves out instead of showing a placeholder. */
  readonly omit?: boolean;
}

/** The members of one message type that are redacted, and those that nest a message holding a redacted field. */
export interface RedactedMessage {
  readonly redacted?: readonly RedactionMember[];
  readonly nested?: readonly RedactionMember[];
}

/** By message type name, every type that holds a redacted field however deep. */
export type Redactions = Readonly<Record<string, RedactedMessage>>;

type Members = Record<string, unknown>;

function read(message: Members, member: RedactionMember): unknown {
  if (member.oneof === undefined) return message[member.name];
  const selected = message[member.oneof] as { readonly case?: string; readonly value?: unknown } | undefined;
  return selected?.case === member.name ? selected.value : undefined;
}

function each(value: unknown, shape: RedactionMember["shape"], apply: (element: unknown) => unknown): unknown {
  if (value === undefined) return undefined;
  if (shape === "list") return (value as readonly unknown[]).map(apply);
  if (shape === "map") return Object.fromEntries(Object.entries(value as Members).map(([key, element]) => [key, apply(element)]));
  return apply(value);
}

/** `value` as `JSON.stringify` can take it: every `bigint` as its decimal string. A value with its own `toJSON` is left to it. */
function jsonSafe(value: unknown): unknown {
  if (typeof value === "bigint") return value.toString();
  if (typeof value !== "object" || value === null || ArrayBuffer.isView(value)) return value;
  if (typeof (value as { readonly toJSON?: unknown }).toJSON === "function") return value;
  if (Array.isArray(value)) return value.map(jsonSafe);
  return Object.fromEntries(Object.entries(value as Members).map(([key, element]) => [key, jsonSafe(element)]));
}

/** A copy of `message` for print: unknown fields are left out, as nothing says whether they are redacted. */
function printable(message: Members, redacted: readonly RedactionMember[]): Members {
  const copy: Members = { ...message };
  delete copy["$unknown"];
  for (const member of redacted) {
    const value = read(message, member);
    if (value === undefined) continue;
    if (member.omit) {
      delete copy[member.oneof ?? member.name];
      continue;
    }
    const hidden = each(value, member.shape, () => REDACTED);
    if (member.oneof === undefined) copy[member.name] = hidden;
    else copy[member.oneof] = { case: member.name, value: hidden };
  }
  return copy;
}

/**
 * Answers `message` itself, which `JSON.stringify` and Node's `util.inspect`
 * then print with every redacted field, here and in nested messages, replaced,
 * or left out where its member says `omit`.
 * `JSON.stringify` writes each `bigint` as its decimal string.
 * The hooks are not enumerable, so the binary encoding and equality are those
 * of the message without them, and every field still reads as its value. A
 * copy made by spreading the message does not carry them.
 */
export function sealRedacted<T>(table: Redactions, message: T): T {
  const target = message as Members & { readonly $typeName?: string };
  const entry = table[target.$typeName ?? ""];
  if (entry === undefined) return message;
  for (const member of entry.nested ?? []) {
    each(read(target, member), member.shape, (inner) => sealRedacted(table, inner));
  }
  const print = (): Members => printable(target, entry.redacted ?? []);
  // `print` is a plain object without a `toJSON`, so `jsonSafe` walks it.
  Object.defineProperties(target, {
    toJSON: { value: () => jsonSafe(print()), configurable: true },
    [INSPECT]: { value: print, configurable: true },
  });
  return message;
}

// SPDX-License-Identifier: MIT
import { inspect } from "node:util";
import { create, createFileRegistry, fromBinary, toBinary, type Message } from "@bufbuild/protobuf";
import {
  FieldDescriptorProto_Label as Label,
  FieldDescriptorProto_Type as Type,
  FileDescriptorSetSchema,
  file_google_protobuf_timestamp,
} from "@bufbuild/protobuf/wkt";
import { describe, expect, it } from "vitest";
import { sealRedacted, type Redactions } from "../src/index.js";

const field = (name: string, number: number, type: Type, typeName?: string, label = Label.OPTIONAL) => ({ name, number, type, typeName, label });

const registry = createFileRegistry(
  create(FileDescriptorSetSchema, {
    file: [
      {
        name: "redact.proto",
        package: "t.v1",
        syntax: "proto3",
        messageType: [
          { name: "Leaf", field: [field("digest", 1, Type.BYTES), field("shown", 2, Type.STRING)] },
          {
            name: "Claim",
            oneofDecl: [{ name: "proof" }],
            field: [
              field("token", 1, Type.STRING),
              field("basis", 2, Type.MESSAGE, ".t.v1.Leaf"),
              field("history", 3, Type.MESSAGE, ".t.v1.Leaf", Label.REPEATED),
              field("keys", 4, Type.STRING, undefined, Label.REPEATED),
              { ...field("secret", 5, Type.STRING), oneofIndex: 0 },
            ],
          },
        ],
      },
    ],
  }),
);

const table: Redactions = {
  "t.v1.Leaf": { redacted: [{ name: "digest" }] },
  "t.v1.Claim": {
    redacted: [{ name: "token" }, { name: "keys", shape: "list" }, { name: "secret", oneof: "proof" }],
    nested: [{ name: "basis" }, { name: "history", shape: "list" }],
  },
};

const schema = registry.getMessage("t.v1.Claim")!;
const leaf = { digest: new Uint8Array([171, 171]), shown: "visible" };
const init = { token: "secret-token", basis: leaf, history: [leaf], keys: ["secret-key"], proof: { case: "secret", value: "secret-proof" } };

type Claim = Message & { token: string; basis: { digest: Uint8Array } };

describe("sealRedacted", () => {
  const sealed = sealRedacted(table, fromBinary(schema, toBinary(schema, create(schema, init)))) as Claim;

  it.each([
    ["JSON.stringify", () => JSON.stringify(sealed)],
    ["util.inspect", () => inspect(sealed, { depth: null })],
    ["JSON.stringify of a nested message", () => JSON.stringify(sealed.basis)],
  ])("hides every redacted field from %s", (_name, print) => {
    const out = print();
    expect(out).toContain("[redacted]");
    expect(out).toContain("visible");
    expect(out).not.toMatch(/secret-|171|Uint8Array/);
  });

  it("leaves the binary encoding and the values as they were", () => {
    expect(toBinary(schema, sealed)).toEqual(toBinary(schema, create(schema, init)));
    expect(sealed.token).toBe("secret-token");
    expect(sealed.basis.digest).toEqual(leaf.digest);
    expect(Object.keys(sealed)).not.toContain("toJSON");
  });

  it("leaves an unset member absent and a type without a redacted field alone", () => {
    const empty = sealRedacted(table, create(schema, {}));
    expect(JSON.parse(JSON.stringify(empty))).not.toHaveProperty("basis");
    expect(sealRedacted({}, create(schema, {}))).not.toHaveProperty("toJSON");
  });
});

describe("sealRedacted over a member marked to be omitted", () => {
  const sealed = sealRedacted(
    {
      "t.v1.Leaf": { redacted: [{ name: "digest", omit: true }] },
      "t.v1.Claim": {
        redacted: [{ name: "token", omit: true }, { name: "keys", shape: "list" }, { name: "secret", oneof: "proof", omit: true }],
        nested: [{ name: "basis" }, { name: "history", shape: "list" }],
      },
    },
    create(schema, init),
  ) as Claim;

  it.each([
    ["JSON.stringify", () => JSON.stringify(sealed)],
    ["util.inspect", () => inspect(sealed, { depth: null })],
  ])("leaves the marked keys out of %s", (_name, print) => {
    const out = print();
    expect(out).toContain("[redacted]");
    expect(out).toContain("visible");
    expect(out).not.toMatch(/token|digest|proof|secret|171/);
  });

  it("leaves the values as they were", () => {
    expect(sealed.token).toBe("secret-token");
    expect(sealed.basis.digest).toEqual(leaf.digest);
    expect(toBinary(schema, sealed)).toEqual(toBinary(schema, create(schema, init)));
  });
});

const wide = createFileRegistry(
  create(FileDescriptorSetSchema, {
    file: [
      file_google_protobuf_timestamp.proto,
      {
        name: "wide.proto",
        package: "t.v1",
        syntax: "proto3",
        dependency: ["google/protobuf/timestamp.proto"],
        messageType: [
          {
            name: "Wide",
            field: [
              field("token", 1, Type.STRING),
              field("size", 2, Type.INT64),
              field("sizes", 3, Type.UINT64, undefined, Label.REPEATED),
              field("at", 4, Type.MESSAGE, ".google.protobuf.Timestamp"),
            ],
          },
        ],
      },
    ],
  }),
).getMessage("t.v1.Wide")!;

describe("sealRedacted over 64-bit integers", () => {
  const sealed = sealRedacted(
    { "t.v1.Wide": { redacted: [{ name: "token" }] } },
    create(wide, { token: "secret-token", size: -42n, sizes: [9007199254740993n], at: { seconds: 1700000000n, nanos: 5 } }),
  ) as Message & { size: bigint; at: { seconds: bigint } };

  it("writes each bigint to JSON as its decimal string, inside a Timestamp too", () => {
    expect(JSON.parse(JSON.stringify(sealed))).toMatchObject({
      token: "[redacted]",
      size: "-42",
      sizes: ["9007199254740993"],
      at: { seconds: "1700000000", nanos: 5 },
    });
  });

  it("leaves the values as bigint", () => {
    expect(sealed.size).toBe(-42n);
    expect(sealed.at.seconds).toBe(1700000000n);
  });
});

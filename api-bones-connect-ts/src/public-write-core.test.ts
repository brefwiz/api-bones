// SPDX-License-Identifier: MIT
//
// Runs against the built module: the wasm it loads exists only in `dist/core`.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

import { publicWriteKey, publicWriteProof, publicWriteProofDemand } from "../dist/public-write-core.js";

const vectors = JSON.parse(
  readFileSync(new URL("../../src/connect/testdata/public_write_proof_vectors.json", import.meta.url), "utf8"),
) as Array<{
  rpc: string;
  organization: string;
  idempotencyKey: string;
  nowUnix: number;
  difficultyBits: number;
  header: string;
}>;

describe("the public write core", () => {
  it.each(vectors)("proves $rpc with the header the Rust core gives", async ({ header, ...input }) => {
    await expect(publicWriteProof(input)).resolves.toBe(header);
  });

  it("answers no header for more work than a lane may ask", async () => {
    const input = { rpc: "/x.v1.Public/Book", organization: "org", idempotencyKey: "k", difficultyBits: 64 };
    await expect(publicWriteProof(input)).resolves.toBe("");
  });

  it("mints a new URL-safe key each time", async () => {
    const keys = [await publicWriteKey(), await publicWriteKey()];
    for (const key of keys) expect(key).toMatch(/^[A-Za-z0-9_-]{22}$/);
    expect(keys[0]).not.toBe(keys[1]);
  });

  it("reads no demand from a refusal that is not a proof request", async () => {
    const detail = { connectCode: "permission_denied", type: "envelope.v1.PublicWriteProofRequired", value: new Uint8Array() };
    await expect(publicWriteProofDemand(detail)).resolves.toBeUndefined();
  });
});

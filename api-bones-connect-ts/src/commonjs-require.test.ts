// SPDX-License-Identifier: MIT
import { createRequire } from "node:module";
import { describe, expect, it } from "vitest";

// Node's own loader, not Vite's: it resolves `exports` with the CommonJS
// conditions, against the built `dist`.
const load = createRequire(import.meta.url);
const manifest = load("../package.json") as { name: string; exports: Record<string, unknown> };
const entries = Object.keys(manifest.exports).filter((subpath) => subpath !== "./core/wasm");

describe("a CommonJS caller", () => {
  it.each(entries)("can require the %s entry", (subpath) => {
    expect(() => load(manifest.name + subpath.slice(1))).not.toThrow();
  });
});

// SPDX-License-Identifier: MIT
//
// Runs against the built module: the browser artifact must name no Node host
// exchange, in its wasm or its glue.
import { readFileSync, readdirSync } from "node:fs";
import { describe, expect, it } from "vitest";

const web = new URL("../dist/core/web/", import.meta.url);
const node = new URL("../dist/core/node/", import.meta.url);

describe("the browser core", () => {
  it("holds no Node exchange import or symbol", () => {
    const files = readdirSync(web, { recursive: true, encoding: "utf8" }).filter((file) =>
      /\.(js|wasm)$/.test(file),
    );
    expect(files).toContain("api_bones_connect_l2.js");
    expect(files).toContain("api_bones_connect_l2_bg.wasm");
    for (const file of files) {
      expect(readFileSync(new URL(file, web)).includes("node-exchange"), file).toBe(false);
    }
    const wasm = new WebAssembly.Module(readFileSync(new URL("api_bones_connect_l2_bg.wasm", web)));
    const imports = WebAssembly.Module.imports(wasm).map((entry) => `${entry.module} ${entry.name}`);
    expect(imports.filter((entry) => /exchange/i.test(entry))).toEqual([]);
  });
});

describe("the Node core", () => {
  it("holds the Node exchange symbol the browser core lacks", () => {
    const wasm = readFileSync(new URL("api_bones_connect_l2_bg.wasm", node));
    expect(wasm.includes("brefwiz.api-bones.node-exchange")).toBe(true);
  });
});

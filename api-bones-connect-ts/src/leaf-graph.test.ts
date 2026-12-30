// SPDX-License-Identifier: MIT
//
// What a page that imports one entry of this package carries is the entry's
// static import graph. These tests walk that graph from the sources, so a
// leaf entry that grows an import of the barrel, or a locale catalog that
// moves into the eager graph, fails here before a consumer's bundle shows it.
import { readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const src = dirname(fileURLToPath(import.meta.url));
const pkg = JSON.parse(readFileSync(join(src, "..", "package.json"), "utf8")) as {
  exports: Record<string, { import: string }>;
};

// Relative specifiers a module loads at evaluation time: type-only imports
// and dynamic `import()` calls are not part of the static graph.
function staticImports(file: string): string[] {
  const code = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
  const specifiers: string[] = [];
  for (const match of code.matchAll(/^\s*(?:import|export)\s+(?!type\b)(?:[^;]*?\bfrom\s+)?"(\.[^"]+)"/gm)) {
    specifiers.push(match[1]!);
  }
  return specifiers.map((specifier) => resolve(dirname(file), specifier.replace(/\.js$/, ".ts")));
}

function staticGraph(entry: string, root = src): string[] {
  const seen = new Set<string>();
  const pending = [entry];
  while (pending.length > 0) {
    const file = pending.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    pending.push(...staticImports(file));
  }
  return [...seen].map((file) => relative(root, file)).sort();
}

const i18nSrc = join(src, "..", "..", "api-bones-i18n-ts", "src");

// The packages the built modules of an entry's graph load: the compiler's own
// output, where an import used only as a type is already gone.
function builtPackageImports(entry: string): string[] {
  const found = new Set<string>();
  for (const file of staticGraph(entry)) {
    const { outputText } = ts.transpileModule(readFileSync(join(src, file), "utf8"), {
      compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020, removeComments: true },
    });
    for (const match of outputText.matchAll(/^\s*(?:import|export)\s+(?:[^;'"]*?\bfrom\s+)?["']([^."'][^"']*)["']/gm)) {
      found.add(match[1]!);
    }
  }
  return [...found].sort();
}

describe("static import graph", () => {
  it("keeps the retry entry free of the barrel", () => {
    expect(pkg.exports["./retry"]?.import).toBe("./dist/retry.js");
    expect(staticGraph(join(src, "retry.ts"))).toEqual([
      "backoff.ts",
      "delivery-evidence.ts",
      "page-state.ts",
      "plan-requirement.ts",
      "retry-eligibility.ts",
      "retry.ts",
      "wire.ts",
    ]);
  });

  it("keeps the error decoders and renderer out of the batch and retry-after wire path", () => {
    for (const [entry, wire] of [["batch-primitives.ts", "wire-write.ts"], ["retry-after.ts", "wire.ts"]] as const) {
      const graph = staticGraph(join(src, entry));
      expect(graph).toContain(wire);
      expect(graph).not.toContain("error-info.ts");
      expect(graph).not.toContain("error-localization.ts");
    }
  });

  it("keeps the error encoders and wire writers out of the client decode path", () => {
    for (const entry of ["error-info.ts", "error-localization.ts"]) {
      const graph = staticGraph(join(src, entry));
      expect(graph).toContain("error-args.ts");
      expect(graph).toContain("wire.ts");
      expect(graph).not.toContain("error-encode.ts");
      expect(graph).not.toContain("wire-write.ts");
    }
  });

  it("keeps the code-only encoder a leaf the decode path never shares", () => {
    // `platform-client` reaches `batchError` and so `error-code-encode`; the
    // error decoders and renderer reach the argument bounds and the wire reader.
    // A bundler hoists a module both sides import into the eager chunk whole, so
    // the two paths share only what neither can leave out.
    expect(staticGraph(join(src, "error-code-encode.ts"))).toEqual(["error-code-encode.ts", "wire-write.ts"]);
    expect(staticGraph(join(src, "batch-primitives.ts"))).toContain("error-code-encode.ts");
    for (const entry of ["error-info.ts", "error-localization.ts"]) {
      expect(staticGraph(join(src, entry))).not.toContain("error-code-encode.ts");
    }
  });

  it("keeps the wire reader free of the writers and the argument bounds", () => {
    expect(staticGraph(join(src, "wire.ts"))).toEqual(["wire.ts"]);
  });

  it("loads neither Connect nor protobuf to render an error", () => {
    expect(builtPackageImports(join(src, "error-localization.ts"))).toEqual([
      "@brefwiz/api-bones-i18n",
    ]);
  });

  it("depends on no third-party message formatter", () => {
    const pkg = JSON.parse(readFileSync(join(src, "..", "package.json"), "utf8")) as Record<string, object | undefined>;
    for (const section of ["dependencies", "peerDependencies", "devDependencies"]) {
      const names = Object.keys(pkg[section] ?? {});
      expect(names).not.toContain("intl-messageformat");
      expect(names).not.toContain("@formatjs/icu-messageformat-parser");
    }
  });

  it("keeps every catalog but English out of the barrel's eager graph", () => {
    const eager = staticGraph(join(src, "index.ts")).filter((file) => file.startsWith("error-catalogs/"));
    expect(eager).toEqual(["error-catalogs/en.generated.ts"]);
  });

  it("walks the graph it claims to: the barrel reaches the retry entry", () => {
    expect(staticGraph(join(src, "index.ts"))).toContain("retry.ts");
  });

  it("keeps the platform locale registry free of negotiation", () => {
    const graph = (entry: string) => staticGraph(join(i18nSrc, entry), i18nSrc);
    expect(graph("locale.ts")).toEqual(["locale.ts"]);
    expect(graph("negotiate.ts")).toEqual(["locale.ts", "negotiate.ts"]);
    expect(graph("index.ts")).toEqual(["format.ts", "index.ts", "locale.ts", "negotiate.ts"]);
  });
});

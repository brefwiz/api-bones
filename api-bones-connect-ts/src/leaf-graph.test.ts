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

function staticGraph(entry: string): string[] {
  const seen = new Set<string>();
  const pending = [entry];
  while (pending.length > 0) {
    const file = pending.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    pending.push(...staticImports(file));
  }
  return [...seen].map((file) => relative(src, file)).sort();
}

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
      "retry-eligibility.ts",
      "retry.ts",
    ]);
  });

  it("keeps the error decoders and renderer out of the batch and retry-after wire path", () => {
    for (const entry of ["batch-primitives.ts", "retry-after.ts"]) {
      const graph = staticGraph(join(src, entry));
      expect(graph).toContain("wire.ts");
      expect(graph).not.toContain("error-info.ts");
      expect(graph).not.toContain("error-localization.ts");
    }
  });

  it("loads neither Connect nor protobuf to render an error", () => {
    expect(builtPackageImports(join(src, "error-localization.ts"))).toEqual([
      "@brefwiz/api-bones-i18n",
      "@formatjs/icu-messageformat-parser",
      "intl-messageformat",
    ]);
  });

  it("keeps every catalog but English out of the barrel's eager graph", () => {
    const eager = staticGraph(join(src, "index.ts")).filter((file) => file.startsWith("error-catalogs/"));
    expect(eager).toEqual(["error-catalogs/en.generated.ts"]);
  });

  it("walks the graph it claims to: the barrel reaches the retry entry", () => {
    expect(staticGraph(join(src, "index.ts"))).toContain("retry.ts");
  });
});

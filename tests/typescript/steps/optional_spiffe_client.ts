// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/features/connect_optional_spiffe_client.feature`.
 *
 * Packs the built packages and installs the tarballs into an empty project
 * outside the repository with `scripts/sdk-install-packed.mjs`, which satisfies
 * dependencies and required peers from committed lockfiles and skips optional
 * peers. The project then imports, type-checks and bundles the entries. The
 * workspace's own build, with the SPIFFE client beside it, is the reference the
 * packed package is held against.
 */

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { After, Given, Then, When, World } from "@cucumber/cucumber";
import { rolldown } from "rolldown";

import { configureNodeConnectTransport } from "@brefwiz/api-bones-connect/node";
import { configureConnectTransport } from "@brefwiz/api-bones-connect/web";

import { policy } from "./csrf_fixtures.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const CONNECT = "@brefwiz/api-bones-connect";
const SPIFFE = "@brefwiz/spiffe-client";
const STEP = { timeout: 180_000 };
const CONNECT_DIR = fileURLToPath(new URL("../../../api-bones-connect-ts/", import.meta.url));
const OTEL_DIR = fileURLToPath(new URL("../../../api-bones-otel/", import.meta.url));
const I18N_DIR = fileURLToPath(new URL("../../../api-bones-i18n-ts/", import.meta.url));
const RUNTIME_DIR = fileURLToPath(new URL("../../../api-bones-sdk-runtime-ts/", import.meta.url));
const SUITE_DIR = fileURLToPath(new URL("../", import.meta.url));
const WEB_OPTIONS = { baseUrl: "https://app.example.com/app", profile: "webapp" as const, policy };

/** The compiler the package itself is built with. */
const ts = createRequire(join(CONNECT_DIR, "package.json"))("typescript") as typeof import("typescript");

interface Manifest {
  version: string;
  peerDependencies: Record<string, string>;
  exports: Record<string, string | { import: string; types: string }>;
}

interface OptionalPeerWorld extends World {
  spiffeFreeWork?: string;
  spiffeFreeProject: string;
  spiffeFreeEntries: string[];
  spiffeFreeRefusal: { status: number | null; stderr: string };
}

After(function (this: OptionalPeerWorld) {
  if (this.spiffeFreeWork !== undefined) rmSync(this.spiffeFreeWork, { recursive: true, force: true });
});

const manifestOf = (dir: string): Manifest => JSON.parse(readFileSync(join(dir, "package.json"), "utf8")) as Manifest;

/** Packs the package in `source` and returns the tarball, at `version` when one is given. */
function pack(work: string, source: string, version?: string): string {
  const name = basename(source);
  let dir = source;
  if (version !== undefined) {
    // An in-tree version is stamped at release, so it is restated here.
    const staged = join(work, `${name}-staged`);
    mkdirSync(staged);
    for (const entry of ["dist", "LICENSE"]) cpSync(join(dir, entry), join(staged, entry), { recursive: true });
    writeFileSync(join(staged, "package.json"), JSON.stringify({ ...manifestOf(dir), version }));
    dir = staged;
  }
  const out = join(work, `${name}-tarball`);
  mkdirSync(out);
  execFileSync("npm", ["pack", "--ignore-scripts", "--pack-destination", out], { cwd: dir, stdio: "inherit" });
  const [tarball] = readdirSync(out);
  assert.ok(tarball, `npm pack wrote no tarball for ${source}`);
  return join(out, tarball);
}

/** An empty project holding the packed package and only the `dependencies` it declares. */
function installPacked(world: OptionalPeerWorld, dependencies: Record<string, string>): void {
  world.spiffeFreeWork = realpathSync(mkdtempSync(join(tmpdir(), "optional-spiffe-")));
  world.spiffeFreeProject = join(world.spiffeFreeWork, "project");
  mkdirSync(world.spiffeFreeProject);
  writeFileSync(
    join(world.spiffeFreeProject, "package.json"),
    JSON.stringify({ type: "module", dependencies }),
  );
  const peers = manifestOf(CONNECT_DIR).peerDependencies;
  const floor = (name: string): string => peers[name]!.replace(/^>=/, "");
  const tarballs = [
    pack(world.spiffeFreeWork, CONNECT_DIR),
    pack(world.spiffeFreeWork, OTEL_DIR),
    pack(world.spiffeFreeWork, I18N_DIR, floor("@brefwiz/api-bones-i18n")),
    pack(world.spiffeFreeWork, RUNTIME_DIR, floor("@brefwiz/api-bones-sdk-runtime")),
  ];
  const locked = [CONNECT_DIR, RUNTIME_DIR, SUITE_DIR];
  execFileSync(
    process.execPath,
    [join(REPO, "scripts/sdk-install-packed.mjs"), world.spiffeFreeProject, ...locked, "--", ...tarballs],
    { stdio: "inherit" },
  );
}

Given("a project that installs the packed Connect package without declaring the SPIFFE client", STEP, function (this: OptionalPeerWorld) {
  installPacked(this, { "@connectrpc/connect-web": "^2.0.0" });
});

Given(
  "a Node project that installs the packed Connect package and its Node transport without declaring the SPIFFE client",
  STEP,
  function (this: OptionalPeerWorld) {
    installPacked(this, { "@connectrpc/connect-node": "^2.0.0" });
  },
);

Given(
  "a Node project that installs the packed Connect package with the SPIFFE client and both transports",
  STEP,
  function (this: OptionalPeerWorld) {
    installPacked(this, {
      [SPIFFE]: manifestOf(CONNECT_DIR).peerDependencies[SPIFFE]!,
      "@connectrpc/connect-node": "^2.0.0",
      "@connectrpc/connect-web": "^2.0.0",
    });
  },
);

Then(
  "a CommonJS module there requires the entries {string}, {string}, {string}, {string} and {string}",
  STEP,
  function (this: OptionalPeerWorld, first: string, second: string, third: string, fourth: string, fifth: string) {
    const source = [first, second, third, fourth, fifth]
      .map((entry) => `require(${JSON.stringify(specifierOf(entry))});\n`)
      .join("");
    writeFileSync(join(this.spiffeFreeProject, "require.cjs"), source);
    execFileSync(process.execPath, ["require.cjs"], { cwd: this.spiffeFreeProject, stdio: "inherit" });
  },
);

Then(
  "the web entry required there builds a transport with the same operations as the workspace one",
  STEP,
  function (this: OptionalPeerWorld) {
    const operations = Object.keys(configureConnectTransport(WEB_OPTIONS)).sort();
    assert.ok(operations.includes("unary"), `the workspace transport has no unary: ${operations.join(", ")}`);
    writeFileSync(
      join(this.spiffeFreeProject, "web.cjs"),
      `const { configureConnectTransport } = require(${JSON.stringify(specifierOf("./web"))});\n` +
        `const transport = configureConnectTransport(${JSON.stringify(WEB_OPTIONS)});\n` +
        "process.stdout.write(JSON.stringify(Object.keys(transport).sort()));\n",
    );
    const built = execFileSync(process.execPath, ["web.cjs"], { cwd: this.spiffeFreeProject, encoding: "utf8" });
    assert.deepEqual(JSON.parse(built), operations);
  },
);

Then("the project holds no SPIFFE client", function (this: OptionalPeerWorld) {
  assert.ok(!existsSync(join(this.spiffeFreeProject, "node_modules", SPIFFE)), `${SPIFFE} was installed`);
});

Then(
  "the entries {string}, {string}, {string} and {string} import",
  STEP,
  function (this: OptionalPeerWorld, first: string, second: string, third: string, fourth: string) {
    this.spiffeFreeEntries = [first, second, third, fourth];
    const source = this.spiffeFreeEntries.map((entry) => `await import(${JSON.stringify(specifierOf(entry))});\n`).join("");
    writeFileSync(join(this.spiffeFreeProject, "import.mjs"), source);
    execFileSync(process.execPath, ["import.mjs"], { cwd: this.spiffeFreeProject, stdio: "inherit" });
  },
);

const specifierOf = (entry: string): string => `${CONNECT}${entry.slice(1)}`;

When("the project imports the entry {string}", STEP, function (this: OptionalPeerWorld, entry: string) {
  writeFileSync(join(this.spiffeFreeProject, "refused.mjs"), `await import(${JSON.stringify(specifierOf(entry))});\n`);
  const { status, stderr } = spawnSync(process.execPath, ["refused.mjs"], { cwd: this.spiffeFreeProject, encoding: "utf8" });
  this.spiffeFreeRefusal = { status, stderr };
});

Then("the import is refused, naming the SPIFFE client", function (this: OptionalPeerWorld) {
  const { status, stderr } = this.spiffeFreeRefusal;
  assert.notEqual(status, 0, "the import succeeded");
  assert.match(stderr, /ERR_MODULE_NOT_FOUND/);
  assert.ok(stderr.includes(`Cannot find package '${SPIFFE}'`), stderr);
});

/** A module that imports every entry and keeps each one. */
function consumerSource(entries: readonly string[]): string {
  const imports = entries.map((entry, i) => `import * as entry${i} from ${JSON.stringify(specifierOf(entry))};\n`);
  return `${imports.join("")}export const entries = [${entries.map((_, i) => `entry${i}`).join(", ")}];\n`;
}

Then("those entries type-check", STEP, function (this: OptionalPeerWorld) {
  const file = join(this.spiffeFreeProject, "index.ts");
  writeFileSync(file, consumerSource(this.spiffeFreeEntries));
  const program = ts.createProgram([file], {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    lib: ["lib.esnext.d.ts", "lib.dom.d.ts", "lib.dom.iterable.d.ts"],
    types: [],
    strict: true,
    noEmit: true,
    skipLibCheck: false,
  });
  const connect = join(this.spiffeFreeProject, "node_modules", CONNECT);
  assert.ok(
    program.getSourceFiles().some((source) => source.fileName.startsWith(connect)),
    "the compiler read no declaration of the package",
  );
  // Declarations of third-party packages are theirs to check.
  const found = ts
    .getPreEmitDiagnostics(program)
    .filter((d) => d.file === undefined || d.file.fileName === file || d.file.fileName.startsWith(connect))
    .map((d) => `${d.file?.fileName ?? ""}: ${ts.flattenDiagnosticMessageText(d.messageText, "\n")}`);
  assert.deepEqual(found, []);
});

Then("those entries bundle for the browser", STEP, async function (this: OptionalPeerWorld) {
  const input = join(this.spiffeFreeProject, "page.js");
  writeFileSync(input, consumerSource(this.spiffeFreeEntries));
  const build = await rolldown({
    input,
    platform: "browser",
    logLevel: "warn",
    onLog: (level, log, handler) => {
      if (log.code === "UNRESOLVED_IMPORT") throw new Error(log.message);
      handler(level, log);
    },
  });
  const { output } = await build.generate({ format: "esm" });
  for (const chunk of output) {
    if (chunk.type === "chunk") assert.doesNotMatch(chunk.code, /["']@brefwiz\/spiffe-client/);
  }
});

Then("no module or declaration those entries reach references the SPIFFE client", function (this: OptionalPeerWorld) {
  const root = join(this.spiffeFreeProject, "node_modules", CONNECT);
  const { exports } = manifestOf(root);
  const pending = this.spiffeFreeEntries.flatMap((entry) => {
    const target = exports[entry];
    assert.ok(typeof target === "object", `the package exports no entry ${entry}`);
    return [join(root, target.import), join(root, target.types)];
  });
  const seen = new Set<string>();
  while (pending.length > 0) {
    const file = pending.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    const { importedFiles, referencedFiles, typeReferenceDirectives } = ts.preProcessFile(readFileSync(file, "utf8"), true, true);
    for (const { fileName } of [...importedFiles, ...referencedFiles, ...typeReferenceDirectives]) {
      assert.ok(!fileName.startsWith(SPIFFE), `${file} references ${fileName}`);
      if (!fileName.startsWith(".")) continue;
      // A declaration's `./x.js` names the types in `./x.d.ts`.
      const specifier = file.endsWith(".d.ts") && !fileName.endsWith(".d.ts") ? fileName.replace(/\.js$/, ".d.ts") : fileName;
      pending.push(resolve(dirname(file), specifier));
    }
  }
});

Then(
  "the web entry there builds a transport with the same operations as the workspace one",
  STEP,
  function (this: OptionalPeerWorld) {
    const operations = Object.keys(configureConnectTransport(WEB_OPTIONS)).sort();
    assert.ok(operations.includes("unary"), `the workspace transport has no unary: ${operations.join(", ")}`);
    writeFileSync(
      join(this.spiffeFreeProject, "web.mjs"),
      `import { configureConnectTransport } from ${JSON.stringify(specifierOf("./web"))};\n` +
        `const transport = configureConnectTransport(${JSON.stringify(WEB_OPTIONS)});\n` +
        "process.stdout.write(JSON.stringify(Object.keys(transport).sort()));\n",
    );
    const built = execFileSync(process.execPath, ["web.mjs"], { cwd: this.spiffeFreeProject, encoding: "utf8" });
    assert.deepEqual(JSON.parse(built), operations);
  },
);

Then("the workspace Node entry, beside its SPIFFE client, builds a transport", STEP, async function () {
  const transport = await configureNodeConnectTransport({
    baseUrl: "http://localhost",
    profile: "service",
    policy,
    httpVersion: "1.1",
  });
  assert.equal(typeof transport.unary, "function");
  transport.close();
});

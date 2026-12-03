// SPDX-License-Identifier: MIT
// node --test scripts/npm-lock-canonical.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./npm-lock-canonical.mjs", import.meta.url));
const mirror = "http://mirror.invalid:4873";
const integrity = "sha512-q83vEjRWeJA=";

const text = (packages) => `${JSON.stringify({ name: "lane", lockfileVersion: 3, packages }, null, 2)}\n`;

const run = (t, packages) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "npm-lock-canonical-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const lock = path.join(dir, "package-lock.json");
  fs.writeFileSync(lock, text(packages));
  const result = spawnSync(process.execPath, [script, lock, mirror], { encoding: "utf8" });
  return { ...result, lock: fs.readFileSync(lock, "utf8") };
};

const entries = (host) => ({
  "": { name: "lane" },
  "node_modules/a": { version: "1.0.0", resolved: `${host}a/-/a-1.0.0.tgz`, integrity, dev: true },
  "node_modules/@brefwiz/b": {
    version: "1.0.0",
    resolved: "https://git.brefwiz.com/api/packages/brefwiz/npm/b-1.0.0.tgz",
    integrity,
  },
  "node_modules/linked": { resolved: "../../..", link: true },
  "node_modules/filed": { resolved: "file:../filed" },
  "../../..": { version: "1.0.0" },
});

test("a mirror host moves to the public registry and nothing else changes", (t) => {
  const result = run(t, entries(`${mirror}/`));
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.lock, text(entries("https://registry.npmjs.org/")));
});

for (const [title, entry, stderr] of [
  ["an unknown host fails", { resolved: "https://elsewhere.invalid/c.tgz", integrity }, /node_modules\/c: resolved names a host/],
  ["the scoped registry outside its scope fails", { resolved: "https://git.brefwiz.com/c.tgz", integrity }, /node_modules\/c: resolved names a host/],
  ["a rewritten entry without integrity fails", { resolved: `${mirror}/c/-/c-1.0.0.tgz` }, /node_modules\/c: rewritten from the mirror but has no integrity/],
]) {
  test(title, (t) => {
    const packages = { "node_modules/c": entry };
    const result = run(t, packages);
    assert.equal(result.status, 1);
    assert.match(result.stderr, stderr);
    assert.equal(result.lock, text(packages));
  });
}

// An npm that, like the CI wrapper, gives its registry to an install only: any
// other subcommand sees the public one. A --registry flag wins over both.
const wrappedNpm = (resolved) => `#!/usr/bin/env node
const fs = process.getBuiltinModule("node:fs");
const args = process.argv.slice(2);
const flag = args.find((arg) => arg.startsWith("--registry="))?.slice("--registry=".length);
if (args[0] === "config") console.log(flag ?? process.env.NPM_CONFIG_REGISTRY ?? "https://registry.npmjs.org/");
else {
  const registry = (flag ?? process.env.NPM_CONFIG_REGISTRY ?? "${mirror}").replace(/\\/*$/, "/");
  fs.writeFileSync("package-lock.json", JSON.stringify({ packages: ${JSON.stringify(resolved)} }).replaceAll("REGISTRY/", registry));
}
`;

for (const [title, env] of [
  ["the lane's registry variable reaches both the recording install and the rewrite", { NPM_CONFIG_REGISTRY: mirror }],
  ["without the variable the recording install is held to the registry npm names", {}],
]) {
  test(title, (t) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "npm-lock-record-"));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    fs.writeFileSync(path.join(dir, "npm"), wrappedNpm({ "node_modules/a": { resolved: "REGISTRY/a/-/a-1.0.0.tgz", integrity } }), { mode: 0o755 });
    const inherited = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^(npm_config_|MAKE|MFLAGS)/i.test(key)));
    const result = spawnSync("make", ["-s", "-f", "mk/sdk-call.mk", "sdk-browser-record-lock", `SDK_BROWSER_LOCK_DIR=${dir}`], {
      cwd: fileURLToPath(new URL("..", import.meta.url)),
      encoding: "utf8",
      env: { ...inherited, ...env, PATH: `${dir}${path.delimiter}${process.env.PATH}` },
    });
    assert.equal(result.status, 0, result.stderr);
    const lock = JSON.parse(fs.readFileSync(path.join(dir, "package-lock.json"), "utf8"));
    assert.equal(lock.packages["node_modules/a"].resolved, "https://registry.npmjs.org/a/-/a-1.0.0.tgz");
  });
}

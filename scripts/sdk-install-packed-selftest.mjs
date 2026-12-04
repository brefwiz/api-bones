// SPDX-License-Identifier: MIT
// node scripts/sdk-install-packed-selftest.mjs
//
// Runs sdk-install-packed.mjs over generated tarballs and locked installs: it
// must pass when every declared range is met and exit 1 on a name no lock
// holds, the consumer's own dependencies included, or an installed version
// outside its range. A dependency of the consumer must resolve the packed
// wrapper, not the one its lockfile install holds, and its own dependencies. A
// dependency nested in it needs no lock entry and resolves from the copy. A
// wrapper script named npm first on PATH must not change the outcome.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./sdk-install-packed.mjs", import.meta.url));
const temp = fs.mkdtempSync(path.join(os.tmpdir(), "sdk-install-packed-"));

const manifest = (dir, body) => {
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify(body));
};

const install = (dir, held) => {
  const packages = {};
  fs.mkdirSync(dir, { recursive: true });
  for (const [name, version] of Object.entries(held)) {
    packages[`node_modules/${name}`] = { version };
    manifest(path.join(dir, "node_modules", name), { name, version });
  }
  fs.writeFileSync(path.join(dir, "package-lock.json"), JSON.stringify({ packages }));
};

const pack = (dir, body) => {
  manifest(path.join(dir, "package"), body);
  const tarball = path.join(dir, "packed.tgz");
  execFileSync("tar", ["-czf", tarball, "-C", dir, "package"]);
  return tarball;
};

const wrapper = {
  name: "@fixture/wrapper",
  version: "1.0.0",
  dependencies: { "@fixture/held": "^2.2.0", linked: ">=1.9.0 <1.10.0" },
  peerDependencies: { "@fixture/runtime": ">=0.7.0", peer: "^0.1.1 || ^3", absent: "^1.0.0" },
  peerDependenciesMeta: { absent: { optional: true } },
};
const green = {
  consumer: { "@fixture/held": "2.17.0" },
  locked: { linked: "1.9.1", peer: "0.1.2" },
  runtime: "0.7.0",
  wrapper: {},
};

const importer = {
  name: "importer",
  version: "1.0.0",
  dependencies: { "importer-dependency": "^1.0.0" },
  peerDependencies: { "@fixture/wrapper": "^1.0.0" },
};

// Node loads a module under its real path, so resolution starts there.
const resolvesFromConsumer = (consumerDir) => {
  const modules = path.join(consumerDir, "node_modules");
  const from = createRequire(fs.realpathSync(path.join(modules, importer.name, "package.json")));
  for (const name of ["@fixture/wrapper", "importer-dependency"]) {
    assert.equal(
      fs.realpathSync(from.resolve(`${name}/package.json`)),
      fs.realpathSync(path.join(modules, name, "package.json")),
      `the consumer's dependency resolves ${name} outside the consumer`,
    );
  }
};

const resolvesNestedCopy = (consumerDir) => {
  const copy = path.join(consumerDir, "node_modules", importer.name);
  const from = createRequire(fs.realpathSync(path.join(copy, "package.json")));
  assert.equal(
    fs.realpathSync(from.resolve("nested-only/package.json")),
    fs.realpathSync(path.join(copy, "node_modules", "nested-only", "package.json")),
    "the consumer's dependency resolves nested-only outside its nested copy",
  );
};

const cases = [
  { title: "every declared range met", status: 0, stderr: /^$/ },
  { title: "a wrapper script as the npm on PATH", shim: true, status: 0, stderr: /^$/ },
  {
    title: "a name no lock holds",
    wrapper: { dependencies: { ...wrapper.dependencies, unlocked: "^1.0.0" } },
    stderr: /no installed committed lockfile holds: unlocked \(required by @fixture\/wrapper\)/,
  },
  {
    title: "a consumer dependency no lock holds",
    own: { dependencies: { "consumer-only": "1.0.0" } },
    stderr: /no installed committed lockfile holds: consumer-only \(required by the consumer\)/,
  },
  {
    title: "a consumer dependency that imports the packed wrapper",
    own: { dependencies: { importer: "1.0.0" } },
    locked: { ...green.locked, importer: "1.0.0", "importer-dependency": "1.0.0", "@fixture/wrapper": "1.0.0" },
    lockedManifests: [importer],
    status: 0,
    stderr: /^$/,
    check: resolvesFromConsumer,
  },
  {
    title: "a consumer dependency carrying a nested dependency no lock holds",
    own: { dependencies: { importer: "1.0.0" } },
    locked: { ...green.locked, importer: "1.0.0" },
    lockedManifests: [{ name: "importer", version: "1.0.0", dependencies: { "nested-only": "^1.0.0" } }],
    nested: { name: "nested-only", version: "1.0.0" },
    status: 0,
    stderr: /^$/,
    check: resolvesNestedCopy,
  },
  {
    title: "a consumer-held version outside a dependency range",
    wrapper: { dependencies: { ...wrapper.dependencies, "@fixture/held": "^3" } },
    stderr: /@fixture\/held@2\.17\.0 does not satisfy "\^3"/,
  },
  {
    title: "a linked version outside a dependency range",
    locked: { ...green.locked, linked: "1.10.0" },
    stderr: /linked@1\.10\.0 does not satisfy ">=1\.9\.0 <1\.10\.0"/,
  },
  {
    title: "a linked version outside a required peer range",
    locked: { ...green.locked, peer: "0.2.0" },
    stderr: /peer@0\.2\.0 does not satisfy "\^0\.1\.1 \|\| \^3"/,
  },
  {
    title: "a packed version outside a required peer range",
    runtime: "0.6.0",
    stderr: /@fixture\/runtime@0\.6\.0 does not satisfy ">=0\.7\.0"/,
  },
  {
    title: "a range that is not a semver range",
    wrapper: { dependencies: { ...wrapper.dependencies, linked: "npm:other@^1.0.0" } },
    stderr: /range "npm:other@\^1\.0\.0" is not a semver range/,
  },
];

try {
  for (const [index, entry] of cases.entries()) {
    const { title, status = 1, stderr, consumer, locked, runtime } = { ...green, ...entry };
    const root = path.join(temp, String(index));
    install(path.join(root, "consumer"), consumer);
    install(path.join(root, "locked"), locked);
    for (const body of entry.lockedManifests ?? []) {
      manifest(path.join(root, "locked", "node_modules", body.name), body);
    }
    if (entry.nested) {
      manifest(path.join(root, "locked", "node_modules", importer.name, "node_modules", entry.nested.name), entry.nested);
    }
    if (entry.own) manifest(path.join(root, "consumer"), entry.own);
    const tarballs = [
      pack(path.join(root, "wrapper"), { ...wrapper, ...entry.wrapper }),
      pack(path.join(root, "runtime"), { name: "@fixture/runtime", version: runtime }),
    ];
    const env = { ...process.env };
    if (entry.shim) {
      const shim = path.join(root, "shim");
      fs.mkdirSync(shim);
      fs.writeFileSync(path.join(shim, "npm"), "#!/bin/sh\nexit 99\n", { mode: 0o755 });
      env.PATH = `${shim}${path.delimiter}${env.PATH}`;
    }
    const run = spawnSync(
      process.execPath,
      [script, path.join(root, "consumer"), path.join(root, "locked"), "--", ...tarballs],
      { encoding: "utf8", env },
    );
    assert.equal(run.status, status, `${title}: exit ${run.status}\n${run.stderr}`);
    assert.match(run.stderr, stderr, title);
    entry.check?.(path.join(root, "consumer"));
  }
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
console.log(`sdk-install-packed-selftest: ${cases.length} cases passed`);

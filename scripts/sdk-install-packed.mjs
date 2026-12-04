// SPDX-License-Identifier: MIT
// node scripts/sdk-install-packed.mjs <consumer-dir> <locked-dir>... -- <tarball>...
//
// Unpacks each packed artifact into <consumer-dir>/node_modules and satisfies
// its dependencies and required peers, and the dependencies of the consumer's
// own package.json, from installs of committed lockfiles only: what the
// consumer's own lock holds stays, the rest comes from the first <locked-dir>
// whose lock holds it. The consumer's own dependencies are copied, so that what
// they import resolves from the consumer, and their dependencies and required
// peers are satisfied the same way; every other package is linked. No package
// manager runs, so nothing is ever resolved from a registry; a name no lock holds fails the install, and
// so does an installed version outside a declared range or a range that is not
// a semver range (aliases, URLs, paths, tags). Ranges are evaluated by the
// semver package bundled with the npm of the running node's installation; the
// npm on PATH may be a wrapper script and is never consulted.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";

const args = process.argv.slice(2);
const split = args.indexOf("--");
if (split < 1 || split === args.length - 1) {
  console.error("usage: sdk-install-packed.mjs <consumer-dir> <locked-dir>... -- <tarball>...");
  process.exit(2);
}
const [consumer, ...locked] = args.slice(0, split).map((dir) => path.resolve(dir));
const modules = path.join(consumer, "node_modules");

// <prefix>/bin/node ships npm in <prefix>/lib/node_modules/npm.
const npm = path.resolve(path.dirname(fs.realpathSync(process.execPath)), "../lib/node_modules/npm");
const bundled = createRequire(path.join(npm, "package.json"));
let semver;
try {
  // Node would otherwise go on to any node_modules above npm.
  if (!bundled.resolve("semver").startsWith(path.join(npm, "node_modules") + path.sep)) {
    throw new Error("semver resolves outside npm");
  }
  semver = bundled("semver");
} catch (error) {
  console.error(
    `sdk-install-packed: no semver bundled with npm in ${npm} (of ${process.execPath}) to evaluate the ranges: ${error.message.split("\n")[0]}`,
  );
  process.exit(1);
}

const holds = (root, name) => {
  const lock = path.join(root, "package-lock.json");
  return (
    fs.existsSync(lock) &&
    Object.hasOwn(JSON.parse(fs.readFileSync(lock, "utf8")).packages, `node_modules/${name}`) &&
    fs.existsSync(path.join(root, "node_modules", name))
  );
};

const manifests = args.slice(split + 1).map((tarball) => {
  const manifest = JSON.parse(execFileSync("tar", ["-xzOf", tarball, "package/package.json"], { encoding: "utf8" }));
  const dir = path.join(modules, manifest.name);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  execFileSync("tar", ["-xzf", tarball, "-C", dir, "--strip-components=1"]);
  return manifest;
});

const satisfied = new Set(manifests.map((manifest) => manifest.name));
const unlocked = [];
const unmet = [];
const own = path.join(consumer, "package.json");
const consumed = fs.existsSync(own)
  ? [{ name: "the consumer", dependencies: JSON.parse(fs.readFileSync(own, "utf8")).dependencies }]
  : [];
const direct = new Set(Object.keys(consumed[0]?.dependencies ?? {}));
// Copying a package appends its manifest, which this loop then visits.
const pending = [...manifests, ...consumed];
for (const manifest of pending) {
  const peers = Object.entries(manifest.peerDependencies ?? {}).filter(
    ([name]) => !manifest.peerDependenciesMeta?.[name]?.optional,
  );
  for (const [name, range] of [...Object.entries(manifest.dependencies ?? {}), ...peers]) {
    // A copy carries the packages nested in it.
    if (manifest.nested && fs.existsSync(path.join(manifest.nested, name))) continue;
    if (!satisfied.has(name) && !holds(consumer, name)) {
      const root = locked.find((dir) => holds(dir, name));
      if (root === undefined) {
        unlocked.push(`${name} (required by ${manifest.name})`);
        continue;
      }
      const link = path.join(modules, name);
      fs.rmSync(link, { recursive: true, force: true });
      fs.mkdirSync(path.dirname(link), { recursive: true });
      const installed = path.join(root, "node_modules", name);
      if (direct.has(name)) {
        // Node resolves a linked package's imports from the link's target.
        fs.cpSync(fs.realpathSync(installed), link, { recursive: true });
        const copy = JSON.parse(fs.readFileSync(path.join(link, "package.json"), "utf8"));
        pending.push({ ...copy, nested: path.join(link, "node_modules") });
      } else {
        fs.symlinkSync(installed, link);
      }
      satisfied.add(name);
    }
    const { version } = JSON.parse(fs.readFileSync(path.join(modules, name, "package.json"), "utf8"));
    if (semver.validRange(range) === null) {
      unmet.push(`${name}@${version}: range "${range}" is not a semver range (required by ${manifest.name})`);
    } else if (!semver.satisfies(version, range)) {
      unmet.push(`${name}@${version} does not satisfy "${range}" (required by ${manifest.name})`);
    }
  }
}
if (unlocked.length > 0) {
  console.error(`sdk-install-packed: no installed committed lockfile holds: ${unlocked.join(", ")}`);
}
if (unmet.length > 0) {
  console.error(`sdk-install-packed: unmet ranges: ${unmet.join(", ")}`);
}
if (unlocked.length + unmet.length > 0) {
  process.exit(1);
}

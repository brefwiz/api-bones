// SPDX-License-Identifier: MIT
// Installs this lane's dependencies with the runtime at the generator's floor
// version. A registry that serves the floor supplies it. Otherwise the floor
// must be the version the package-lane planner mints next for the runtime, and
// the in-tree runtime is packed at that version and installed from the tarball.
// A failed registry or planner read fails the lane.

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const RUNTIME = "@brefwiz/api-bones-sdk-runtime";
const RUNTIME_DIR = "api-bones-sdk-runtime-ts";

const laneDir = fileURLToPath(new URL(".", import.meta.url));
const repoRoot = resolve(laneDir, "../..");
const floor = JSON.parse(readFileSync(join(laneDir, "package.json"), "utf8")).devDependencies[RUNTIME];

function run(program, args, { cwd = repoRoot, capture = false } = {}) {
  return execFileSync(program, args, {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", capture ? "pipe" : "inherit", "inherit"],
  });
}

function install(...args) {
  run("npm", ["install", "--no-audit", "--no-fund", ...args], { cwd: laneDir });
}

// The whole version list is read, so an unpublished floor is an answer and
// every failed read, a missing package included, is a non-zero exit.
function registryServesFloor() {
  const answer = run("npm", ["view", RUNTIME, "versions", "--json", "--prefer-online"], {
    cwd: laneDir,
    capture: true,
  });
  const versions = [JSON.parse(answer)].flat();
  if (!versions.every((version) => typeof version === "string")) {
    throw new Error(`the registry's version list of ${RUNTIME} is unreadable: ${answer}`);
  }
  return versions.includes(floor);
}

function requirePlannedFloor(tokenFile) {
  const output = run(
    "brefwiz",
    ["ci", "release-gates", "package-lane", "plan", "--root", repoRoot, "--token-file", tokenFile],
    { capture: true },
  );
  const lane = output
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => JSON.parse(line))
    .find((plan) => plan.name === RUNTIME && plan.directory === RUNTIME_DIR);
  if (!lane) {
    throw new Error(`the package-lane planner does not list ${RUNTIME} (${RUNTIME_DIR})`);
  }
  console.log(`${RUNTIME}: floor ${floor}, planned ${lane.version ?? "none"} (${lane.reason})`);
  if (lane.version !== floor) {
    throw new Error(
      `the registry does not serve ${RUNTIME}@${floor} and the next version of its lane is ` +
        `${lane.version ?? "none"}, not the floor: ${lane.reason}`,
    );
  }
}

function installPlannedRuntime() {
  const token = process.env.PACKAGE_READER_TOKEN;
  if (!token) {
    throw new Error("PACKAGE_READER_TOKEN is unset: the package-lane planner reads with it");
  }
  const work = mkdtempSync(join(tmpdir(), "runtime-floor-"));
  try {
    // The CLI takes the token only as a file its owner alone can read.
    const tokenFile = join(work, "reader-token");
    writeFileSync(tokenFile, token, { mode: 0o600, flag: "wx" });
    // The planner reads each lane's history since its last tag.
    run("git", ["fetch", "--quiet", "--tags", "origin"]);
    requirePlannedFloor(tokenFile);
    const sealed = join(work, "sealed");
    run("brefwiz", [
      "ci",
      "release-gates",
      "package-lane",
      "pack",
      "--root",
      repoRoot,
      "--lane",
      RUNTIME_DIR,
      "--version",
      floor,
      "--output-dir",
      sealed,
      "--token-file",
      tokenFile,
    ]);
    // --no-save: the tarball replaces the manifest's registry spec for this
    // install only.
    install("--no-save", join(sealed, "package.tgz"));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
  const installed = JSON.parse(
    readFileSync(join(laneDir, "node_modules", RUNTIME, "package.json"), "utf8"),
  ).version;
  if (installed !== floor) {
    throw new Error(`the packed ${RUNTIME} installed as ${installed}, not ${floor}`);
  }
}

if (registryServesFloor()) {
  console.log(`${RUNTIME}@${floor}: installing from the registry`);
  install();
} else {
  console.log(`${RUNTIME}@${floor} is not on the registry: packing the in-tree runtime`);
  installPlannedRuntime();
}

// A wrapper import the floor runtime does not export is read off this line.
const served = JSON.parse(readFileSync(join(laneDir, "node_modules", RUNTIME, "package.json"), "utf8"));
console.log(`${RUNTIME}: installed ${served.version}, exports ${Object.keys(served.exports).join(" ")}`);

// SPDX-License-Identifier: MIT
// Builds the Rust core's Layer 2 into `dist/core`, the package's `./core` entry,
// twice: `web/` for browsers, which names no Node host exchange, and `node/` with
// the `node-exchange` feature. Both are wasm32 under the size profile `api-bones-sdk-gen` ships
// packages with, bound by wasm-bindgen and shrunk by wasm-opt. A missing tool
// fails the build.
import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const pkg = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const root = resolve(pkg, "..");
const out = join(pkg, "dist", "core");
const profile = "api-bones-wasm";
const settings = [
  'inherits="release"',
  'opt-level="z"',
  'lto="fat"',
  "codegen-units=1",
  'panic="abort"',
  "strip=true",
].flatMap((value) => ["--config", `profile.${profile}.${value}`]);
const run = (program, args) => execFileSync(program, args, { cwd: root, stdio: "inherit" });
const target = resolve(root, process.env.CARGO_TARGET_DIR || "target");
const name = "api_bones_connect_l2";

rmSync(out, { recursive: true, force: true });
for (const [host, features] of [
  ["web", "wasm,sdk-all"],
  ["node", "wasm,sdk-all,node-exchange"],
]) {
  run("cargo", [
    "build", "--locked", "--target", "wasm32-unknown-unknown", "--profile", profile, ...settings,
    "-p", "api-bones-connect-l2", "--features", features,
  ]);
  // Bound at once: the next build writes the same file.
  run("wasm-bindgen", [
    "--target", "web", "--weak-refs", "--out-name", name, "--out-dir", join(out, host),
    join(target, "wasm32-unknown-unknown", profile, `${name}.wasm`),
  ]);
  const wasm = join(out, host, `${name}_bg.wasm`);
  run("wasm-opt", [
    "-Oz",
    "--enable-bulk-memory", "--enable-bulk-memory-opt", "--enable-sign-ext",
    "--enable-nontrapping-float-to-int", "--enable-mutable-globals",
    "--enable-reference-types", "--enable-multivalue",
    wasm, "-o", wasm,
  ]);
}

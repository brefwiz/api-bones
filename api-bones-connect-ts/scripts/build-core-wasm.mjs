// SPDX-License-Identifier: MIT
// Builds the Rust core's Layer 2 for the browser into `dist/core`, the package's
// `./core` entry, and the operator rule into `dist/operator-core`, for Node
// alone: wasm32 under the size profile `api-bones-sdk-gen` ships
// packages with, bound by wasm-bindgen and shrunk by wasm-opt. A missing tool
// fails the build.
import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const pkg = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const root = resolve(pkg, "..");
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
// Builds one module into `dist/<dir>`; `cargo` names the crate.
function build(dir, name, cargo) {
  const out = join(pkg, "dist", dir);
  run("cargo", [
    ...cargo, "--locked", "--target", "wasm32-unknown-unknown", "--profile", profile, ...settings,
  ]);
  rmSync(out, { recursive: true, force: true });
  run("wasm-bindgen", [
    "--target", "web", "--weak-refs", "--out-name", name, "--out-dir", out,
    join(target, "wasm32-unknown-unknown", profile, `${name}.wasm`),
  ]);
  const wasm = join(out, `${name}_bg.wasm`);
  run("wasm-opt", [
    "-Oz",
    "--enable-bulk-memory", "--enable-bulk-memory-opt", "--enable-sign-ext",
    "--enable-nontrapping-float-to-int", "--enable-mutable-globals",
    "--enable-reference-types", "--enable-multivalue",
    wasm, "-o", wasm,
  ]);
}

build("core", "api_bones_connect_l2", [
  "build", "-p", "api-bones-connect-l2", "--features", "wasm,sdk-all",
]);
// The operator rule, which only Node loads: the transport crate built alone as
// a module.
build("operator-core", "api_bones_transport", [
  "rustc", "-p", "api-bones-transport", "--lib", "--crate-type", "cdylib", "--features", "operator-wasm",
]);

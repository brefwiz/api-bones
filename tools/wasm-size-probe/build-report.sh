#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
#
# Builds every wasm size probe variant, runs wasm-bindgen and wasm-opt over it,
# and writes target/wasm-size/report.json (api-bones.wasm-size/v1) plus its
# markdown summary. Outputs always land in <repo>/target/wasm-size, regardless
# of CARGO_TARGET_DIR (which only locates cargo's build output). Fails on a
# wasm-bindgen that is not the one Cargo.lock pins, a missing tool, a failed
# build, or an empty variant set. Installs nothing: the tools are the ci-rust
# image's.
#
# Every variant builds under the profile and runs the wasm-opt flags that
# `api-bones-sdk-gen wrapper build-ts` uses for a shipped package (WASM_PROFILE
# and WASM_OPT_FEATURES in api-bones-sdk-gen/src/build_ts.rs); a test there
# pins the two together, so the module probed is the module that ships.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

target="${CARGO_TARGET_DIR:-$root/target}"
work="$root/target/wasm-size"
variants="$work/variants"
package=api-bones-wasm-size-probe
module=api_bones_wasm_size_probe

for tool in cargo rustc wasm-bindgen wasm-opt; do
  command -v "$tool" >/dev/null || {
    echo "wasm-size: required tool '$tool' is not on PATH" >&2
    exit 1
  }
done

locked="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/[^0-9.]/, "", $0); print; exit }' Cargo.lock)"
installed="$(wasm-bindgen --version | awk '{ print $2 }')"
if [ -z "$locked" ] || [ "$locked" != "$installed" ]; then
  echo "wasm-size: wasm-bindgen $installed does not match Cargo.lock's $locked" >&2
  exit 1
fi
binaryen="$(wasm-opt --version)"

rm -rf "$work"
mkdir -p "$variants"

# The profile of a shipped package, as `--config` values; the workspace
# declares no wasm profile of its own.
profile_config=(
  --config 'profile.api-bones-wasm.inherits="release"'
  --config 'profile.api-bones-wasm.opt-level="z"'
  --config 'profile.api-bones-wasm.lto="fat"'
  --config 'profile.api-bones-wasm.codegen-units=1'
  --config 'profile.api-bones-wasm.panic="abort"'
  --config 'profile.api-bones-wasm.strip=true'
  --config 'profile.api-bones-wasm-s.inherits="api-bones-wasm"'
  --config 'profile.api-bones-wasm-s.opt-level="s"'
)

# The feature set rustc's wasm32-unknown-unknown output uses; wasm-opt rejects
# the module at validation without it. The validator stays on.
opt_features=(
  --enable-bulk-memory
  --enable-bulk-memory-opt
  --enable-sign-ext
  --enable-nontrapping-float-to-int
  --enable-mutable-globals
  --enable-reference-types
  --enable-multivalue
)

# name|profile|features|wasm-opt
spec=(
  "floor|api-bones-wasm|floor|true"
  "floor-no-opt|api-bones-wasm|floor|false"
  "floor-s|api-bones-wasm-s|floor|true"
  "page|api-bones-wasm|page|true"
  "batch|api-bones-wasm|batch|true"
  "stream|api-bones-wasm|stream|true"
  "retry|api-bones-wasm|retry|true"
  "read-share|api-bones-wasm|read-share|true"
  "gzip|api-bones-wasm|gzip|true"
  "node-identity|api-bones-wasm|node-identity|true"
  "anchored|api-bones-wasm|anchored|true"
  "methods-10|api-bones-wasm|methods-10|true"
  "methods-50|api-bones-wasm|methods-50|true"
  "second-service|api-bones-wasm|second-service|true"
  "all|api-bones-wasm|all|true"
  "all-s|api-bones-wasm-s|all|true"
  "call-unary|api-bones-wasm|call-unary|true"
  "call-stream|api-bones-wasm|call-stream|true"
  "call-list|api-bones-wasm|call-list|true"
  "call-batch|api-bones-wasm|call-batch|true"
  "call-merged|api-bones-wasm|call-merged|true"
  "call-grouped|api-bones-wasm|call-grouped|true"
  "call-all|api-bones-wasm|call-all|true"
  "call-all-node|api-bones-wasm|call-all-node|true"
)

# Plain compiler output: the error filter below matches at the start of a line.
export CARGO_TERM_COLOR=never

# Runs a command, streaming its output; on failure prints the command, its exit
# status, its error blocks and its last lines, and keeps them in
# $work/failure.log and the step summary.
run() {
  local status=0
  "$@" 2>&1 | tee "$work/command.log" || status=$?
  [ "$status" -eq 0 ] && return 0
  {
    echo "wasm-size: exit $status: $*"
    grep -E -A12 '^(error|Error)' "$work/command.log" | head -n 80 || true
    echo "wasm-size: last lines of the failing command:"
    tail -n 40 "$work/command.log"
  } | tee "$work/failure.log" >&2
  cat "$work/failure.log" >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
  exit "$status"
}

for entry in "${spec[@]}"; do
  IFS='|' read -r name profile features opt <<<"$entry"
  out="$variants/$name"
  mkdir -p "$out/bindgen"
  echo "wasm-size: building variant $name (profile $profile, features $features)"
  run cargo build --locked --keep-going "${profile_config[@]}" -p "$package" --lib \
    --target wasm32-unknown-unknown \
    --profile "$profile" --no-default-features --features "$features"
  run wasm-bindgen --target web --out-dir "$out/bindgen" \
    "$target/wasm32-unknown-unknown/$profile/$module.wasm"
  if [ "$opt" = true ]; then
    run wasm-opt -Oz "${opt_features[@]}" "$out/bindgen/${module}_bg.wasm" -o "$out/module.wasm"
  else
    cp "$out/bindgen/${module}_bg.wasm" "$out/module.wasm"
  fi
  cp "$out/bindgen/$module.js" "$out/glue.js"
  rm -rf "$out/bindgen"
  features_json="$(printf '"%s"' "${features//,/\",\"}")"
  printf '{"features":[%s],"profile":"%s","wasm_opt":%s}\n' \
    "$features_json" "$profile" "$opt" >"$out/meta.json"
done

run cargo run --locked -q -p "$package" --bin wasm-size-report -- \
  --dir "$variants" \
  --commit "$(git rev-parse HEAD)" \
  --rustc "$(rustc --version)" \
  --wasm-bindgen "$installed" \
  --binaryen "$binaryen" \
  --out "$work/report.json" \
  --summary "$work/summary.md"

# The artifact is named by its file's basename.
cp "$work/report.json" "$work/wasm-size-report"

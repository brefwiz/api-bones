#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Compiles the generated Swift package of the test service with its uniffi
# library, then runs the smoke cases against the real test service from a
# package that depends on the generated one. Needs api-bones-test-service-ts
# built (`make ci-ts` builds it), and the CI image's Swift toolchain,
# protoc-gen-swift, protoc and node. SwiftPM resolves swift-protobuf from the
# image's source, which git answers its URL with.
set -euo pipefail
cd "$(dirname "$0")/../.."

SERVICE_BIN="$PWD/api-bones-test-service-ts/dist/bin.js"
CONTRACT="$PWD/api-bones-test-service-ts/dist/contract.binpb"
TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
OUT="$PWD/target/swift-sdk-smoke"
MODULE=ApiBonesTestService
# The cases below; `swift test` also succeeds when it discovers none.
CASES=7
# The generator reads the package name and the listed surface from a SPEC. This
# one lists the Swift package for generation only; SPEC.md claims no Swift
# parity for `sdk-call`.
GEN_SPEC=api-bones-sdk-gen/tests/fixtures/wrapper-swift/spec.fixture.md

for tool in swift protoc protoc-gen-swift node cargo; do
  command -v "$tool" >/dev/null || { echo "swift-sdk-smoke: $tool is not on PATH" >&2; exit 1; }
done
for file in "$SERVICE_BIN" "$CONTRACT"; do
  test -f "$file" || { echo "swift-sdk-smoke: $file is missing; build api-bones-test-service-ts first" >&2; exit 1; }
done
swift --version
protoc-gen-swift --version
# Without the image's rewrite SwiftPM would fetch an unpinned release from
# upstream. `--get-url` prints the rewritten URL without contacting it.
PROTOBUF_MIRROR=/opt/swift-protobuf/swift-protobuf.git
resolved=$(git ls-remote --get-url https://github.com/apple/swift-protobuf.git)
if [ "$resolved" != "$PROTOBUF_MIRROR" ] || [ ! -d "$PROTOBUF_MIRROR" ]; then
  echo "swift-sdk-smoke: swift-protobuf resolves to $resolved, not the image's $PROTOBUF_MIRROR" >&2
  exit 1
fi

# SwiftPM's build tree stays out of target/, which the job's Rust cache saves.
SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT

PKG="$OUT/$MODULE"
CONSUMER="$OUT/consumer"
rm -rf "$OUT"
mkdir -p "$OUT/bindings" "$PKG" "$CONSUMER/Tests/SmokeTests"

cargo build --locked --keep-going -p api-bones-test-service-l2 --features uniffi,sdk-all
LIB="$TARGET_DIR/debug/libapi_bones_test_service_l2.so"
test -f "$LIB" || { echo "swift-sdk-smoke: $LIB was not built" >&2; exit 1; }
cargo run --locked -q -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen -- \
  generate --library "$LIB" --language swift --out-dir "$OUT/bindings"
cargo run --locked -q -p api-bones-sdk-gen -- wrapper swift --crate tests/l2 --spec "$GEN_SPEC" \
  --descriptor "$CONTRACT" --bindings "$OUT/bindings" --out "$PKG"

# The Swift messages of every file of the contract, with the options of the
# package's buf.gen.yaml; the well-known types come with SwiftProtobuf.
protoc -I /usr/include --decode=google.protobuf.FileDescriptorSet google/protobuf/descriptor.proto \
  <"$CONTRACT" >"$OUT/contract.txt"
sed -n 's/^  name: "\(.*\.proto\)"$/\1/p' "$OUT/contract.txt" | { grep -v '^google/protobuf/' || true; } >"$OUT/protos"
mapfile -t protos <"$OUT/protos"
test "${#protos[@]}" -gt 0 || { echo "swift-sdk-smoke: the descriptor set names no proto" >&2; exit 1; }
mkdir -p "$PKG/Sources/$MODULE/Generated"
protoc --descriptor_set_in="$CONTRACT" --swift_out="$PKG/Sources/$MODULE/Generated" \
  --swift_opt=Visibility=Public --swift_opt=FileNaming=PathToUnderscores "${protos[@]}"

# The generated package is built as it was written: this one depends on it.
cat >"$CONSUMER/Package.swift" <<SWIFT
// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "Smoke",
    dependencies: [
        .package(path: "../$MODULE"),
        .package(url: "https://github.com/apple/swift-protobuf.git", from: "1.26.0"),
    ],
    targets: [
        .testTarget(
            name: "SmokeTests",
            dependencies: [
                .product(name: "$MODULE", package: "$MODULE"),
                .product(name: "SwiftProtobuf", package: "swift-protobuf"),
            ]
        ),
    ]
)
SWIFT
cp tests/swift/GeneratedListSmokeTest.swift "$CONSUMER/Tests/SmokeTests/"

# The package ships no native library: the build is told the C modules the
# bindgen wrote beside the bindings, and the library that implements them.
flags=()
for modulemap in "$PKG/Sources/${MODULE}FFI"/*.modulemap; do
  test -f "$modulemap" || { echo "swift-sdk-smoke: the package holds no modulemap" >&2; exit 1; }
  flags+=(-Xswiftc -Xcc -Xswiftc "-fmodule-map-file=$modulemap")
done
flags+=(-Xlinker "-L$TARGET_DIR/debug" -Xlinker -lapi_bones_test_service_l2)

LD_LIBRARY_PATH="$TARGET_DIR/debug${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
  TESTSERVICE_BIN="$SERVICE_BIN" \
  swift test --package-path "$CONSUMER" --scratch-path "$SCRATCH" "${flags[@]}" 2>&1 |
  tee "$OUT/swift-test.log"
grep -qF "Executed $CASES tests, with 0 failures" "$OUT/swift-test.log" || {
  echo "swift-sdk-smoke: swift test did not run all $CASES cases" >&2
  exit 1
}

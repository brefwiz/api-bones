#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Compiles the generated Kotlin package of the test service with its uniffi
# library, then runs the smoke cases against the real test service and the unit
# tests of the generated list adapter over a scripted walk. Needs
# api-bones-test-service-ts built (`make ci-ts` builds it), and the CI image's
# kotlinc, JDK 21, protoc, node and /opt/jvm-sdk-lane jars. Fetches no jar.
set -euo pipefail
cd "$(dirname "$0")/../.."

JARS_DIR=/opt/jvm-sdk-lane
SERVICE_BIN="$PWD/api-bones-test-service-ts/dist/bin.js"
CONTRACT="$PWD/api-bones-test-service-ts/dist/contract.binpb"
TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
OUT="$PWD/target/jvm-sdk-smoke"
# The generator reads the package name and the listed surface from a SPEC. This
# one lists the Kotlin package for generation only; SPEC.md claims no Kotlin
# parity for `sdk-call`.
GEN_SPEC=api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/spec.fixture.md

for tool in kotlinc javac java protoc node cargo; do
  command -v "$tool" >/dev/null || { echo "jvm-sdk-smoke: $tool is not on PATH" >&2; exit 1; }
done
for file in "$SERVICE_BIN" "$CONTRACT"; do
  test -f "$file" || { echo "jvm-sdk-smoke: $file is missing; build api-bones-test-service-ts first" >&2; exit 1; }
done
jars=("$JARS_DIR"/*.jar)
test -f "${jars[0]}" || { echo "jvm-sdk-smoke: no jar in $JARS_DIR" >&2; exit 1; }
CP=$(IFS=:; echo "${jars[*]}")
protoc_version=$(protoc --version)
echo "$protoc_version"
ls "$JARS_DIR"
# protoc N.M generates Java that needs the protobuf-java 4.N.M runtime.
protobuf_jar="$JARS_DIR/protobuf-java-4.${protoc_version##* }.jar"
test -f "$protobuf_jar" || {
  echo "jvm-sdk-smoke: $protobuf_jar is missing; $protoc_version needs that protobuf-java runtime" >&2
  exit 1
}

rm -rf "$OUT"
mkdir -p "$OUT/bindings" "$OUT/pkg" "$OUT/proto/java" "$OUT/proto/kotlin" "$OUT/classes"

cargo build --locked --keep-going -p api-bones-test-service-l2 --features uniffi,sdk-all
LIB="$TARGET_DIR/debug/libapi_bones_test_service_l2.so"
test -f "$LIB" || { echo "jvm-sdk-smoke: $LIB was not built" >&2; exit 1; }
cargo run --locked -q -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen -- \
  generate --library "$LIB" --language kotlin --out-dir "$OUT/bindings"
cargo run --locked -q -p api-bones-sdk-gen -- wrapper kotlin --crate tests/l2 --spec "$GEN_SPEC" \
  --descriptor "$CONTRACT" --bindings "$OUT/bindings" --out "$OUT/pkg"

# The Java and Kotlin messages of every file of the contract; the well-known
# types come with the protobuf runtime jar.
protoc -I /usr/include --decode=google.protobuf.FileDescriptorSet google/protobuf/descriptor.proto \
  <"$CONTRACT" >"$OUT/contract.txt"
sed -n 's/^  name: "\(.*\.proto\)"$/\1/p' "$OUT/contract.txt" | { grep -v '^google/protobuf/' || true; } >"$OUT/protos"
mapfile -t protos <"$OUT/protos"
test "${#protos[@]}" -gt 0 || { echo "jvm-sdk-smoke: the descriptor set names no proto" >&2; exit 1; }
protoc --descriptor_set_in="$CONTRACT" --java_out="$OUT/proto/java" --kotlin_out="$OUT/proto/kotlin" "${protos[@]}"

# kotlinc reads the Java sources to resolve them; javac then compiles them.
find "$OUT/pkg" "$OUT/proto/kotlin" -name '*.kt' >"$OUT/kotlin.sources"
find "$OUT/proto/java" -name '*.java' >"$OUT/java.sources"
mapfile -t kotlin_sources <"$OUT/kotlin.sources"
kotlinc -J-Xmx4g -jvm-target 21 -classpath "$CP" -d "$OUT/classes" \
  "${kotlin_sources[@]}" tests/jvm/GeneratedListSmokeTest.kt \
  tests/jvm/GeneratedPagesTest.kt "$OUT/proto/java"
javac -J-Xmx2g --release 21 -nowarn -classpath "$OUT/classes:$CP" -d "$OUT/classes" @"$OUT/java.sources"

java -classpath "$OUT/classes:$CP" \
  -Dtestservice.bin="$SERVICE_BIN" \
  -Duniffi.component.api_bones_sdk_ffi.libraryOverride="$LIB" \
  -Duniffi.component.api_bones_test_service_l2.libraryOverride="$LIB" \
  org.junit.runner.JUnitCore GeneratedListSmokeTest GeneratedPagesTest

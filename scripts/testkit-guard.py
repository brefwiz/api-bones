# SPDX-License-Identifier: MIT
"""Keeps the lane harness out of every release and published artifact.

The harness lives behind the `testkit` feature of the SDK and in two crates
that never publish. A release build of the test service's Layer 2 must hold
neither the feature nor an export of the harness, no published crate may turn
the feature on by default or depend on a harness crate, and no release
workflow or release recipe may name it.
"""

import glob
import json
import os
import re
import subprocess
import sys
from typing import Any

HARNESS_CRATES = {"api-bones-sdk-testkit", "api-bones-sdk-lane"}
PROPRIETARY = "LicenseRef-Brefwiz-Proprietary"
FEATURE = "testkit"
EXPORT_PATTERN = re.compile(r"testkit|laneharness", re.IGNORECASE)
RELEASE_FILES = [
    ".cds/workflows/release.yml",
    ".cds/workflows/package-release.yml",
    ".cds/workflows/package-lanes-mint.yml",
    ".cds/workflows/release-plz.yml",
    "release-plz.toml",
]
# Native suites and the templates that generate them read goldens and never
# write one: only the direct Rust runner records them. The generator's own
# checks under api-bones-sdk-call-gen/src/tests read the goldens it plans from and
# are not suites.
GOLDEN_WRITER = re.compile(r"golden::write|SDK_CALL_GOLDEN")
NATIVE_SUITE_GLOBS = [
    "api-bones-sdk-call-gen/templates/tests/**/*",
    "tests/sdk-call/*/generated/**/*",
]
RELEASE_TARGETS = ["build", "ci-sdk-publish-rust-dry-run", "ci-sdk-publish-typescript-dry-run", "ci-release-readiness"]
RELEASE_LIBRARY = ["-p", "api-bones-test-service-l2", "--features", "uniffi,sdk-all"]


def run(*command: str) -> str:
    done = subprocess.run(command, capture_output=True, text=True, check=False)
    if done.returncode != 0:
        sys.exit(f"testkit-guard: `{' '.join(command)}` failed:\n{done.stderr}")
    return done.stdout


def default_features(package: dict[str, Any]) -> set[str]:
    """Every feature, by name, that the default feature of `package` turns on."""
    features = package["features"]
    reached, pending = set(), ["default"]
    while pending:
        name = pending.pop()
        if name in reached:
            continue
        reached.add(name)
        pending.extend(features.get(name, []))
    return reached


def metadata_failures(packages: list[dict[str, Any]]) -> list[str]:
    failures = []
    for package in packages:
        name, published = package["name"], package.get("publish") != []
        if name in HARNESS_CRATES:
            if published:
                failures.append(f"{name} publishes; the harness crates are publish = false")
            if package["license"] != PROPRIETARY:
                failures.append(f"{name} is licensed {package['license']}; the harness is {PROPRIETARY}")
        if not published:
            continue
        for entry in default_features(package):
            if entry == FEATURE or entry.endswith("/" + FEATURE):
                failures.append(f"published crate {name} enables `{FEATURE}` by default ({entry})")
        for dependency in package["dependencies"]:
            if dependency["name"] in HARNESS_CRATES and dependency["kind"] != "dev":
                failures.append(f"published crate {name} depends on the harness crate {dependency['name']}")
            if FEATURE in dependency["features"] and dependency["kind"] != "dev":
                failures.append(f"published crate {name} enables `{FEATURE}` of {dependency['name']}")
    return failures


def text_failures(files: dict[str, str], makefile: str) -> list[str]:
    """The release files, by path, and the Makefile text that name the harness."""
    failures = []
    for path, text in files.items():
        if FEATURE in text:
            failures.append(f"{path} names `{FEATURE}`")
    recipe = None
    for line in makefile.splitlines():
        header = re.match(r"([A-Za-z0-9_.-]+):", line)
        if header:
            recipe = header.group(1)
        if recipe in RELEASE_TARGETS and FEATURE in line:
            failures.append(f"Makefile target {recipe} names `{FEATURE}`: {line.strip()}")
    return failures


def read(path: str, errors: str = "strict") -> str:
    with open(path, encoding="utf-8", errors=errors) as handle:
        return handle.read()


def release_text_failures() -> list[str]:
    files = {path: read(path) for path in RELEASE_FILES if os.path.exists(path)}
    return text_failures(files, read("Makefile"))


def writer_failures(files: dict[str, str]) -> list[str]:
    """The native suite files, by path and text, that can write a golden."""
    return [
        f"{path} can write a golden; only the direct runner records them"
        for path, text in sorted(files.items())
        if GOLDEN_WRITER.search(text)
    ]


def native_suite_files() -> dict[str, str]:
    files = {}
    for pattern in NATIVE_SUITE_GLOBS:
        for path in glob.glob(pattern, recursive=True):
            if os.path.isfile(path):
                files[path] = read(path, errors="replace")
    return files


def tree_failures(tree: str) -> list[str]:
    """The lines of a dependency tree that hold the harness."""
    return [
        f"the release library tree holds the harness: {line.strip()}"
        for line in tree.splitlines()
        if re.search(r'feature "testkit"|api-bones-sdk-(testkit|lane)', line)
    ]


def symbol_failures(library: str, symbols: str) -> list[str]:
    """The exported symbols of `library` that name the harness."""
    return [
        f"{library} exports the harness: {symbol.strip()}"
        for symbol in symbols.splitlines()
        if EXPORT_PATTERN.search(symbol)
    ]


def release_build_failures() -> list[str]:
    tree = run("cargo", "tree", "--locked", "-e", "normal,build,features", *RELEASE_LIBRARY)
    failures = tree_failures(tree)
    run("cargo", "build", "--locked", "--release", *RELEASE_LIBRARY)
    extension = "dylib" if sys.platform == "darwin" else "so"
    library = os.path.join(os.environ.get("CARGO_TARGET_DIR", "target"), "release", f"libapi_bones_test_service_l2.{extension}")
    if not os.path.exists(library):
        failures.append(f"{library} was not built")
        return failures
    flags = ["-gU"] if sys.platform == "darwin" else ["-D", "--defined-only"]
    return failures + symbol_failures(library, run("nm", *flags, library))


def main() -> None:
    document = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1", "--no-deps"))
    failures = metadata_failures(document["packages"]) + release_text_failures() + writer_failures(native_suite_files()) + release_build_failures()
    for failure in failures:
        print(f"testkit-guard: {failure}", file=sys.stderr)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()

# SPDX-License-Identifier: MIT
"""Keeps the lane harness out of every release and published artifact.

The harness lives behind the `testkit` feature of the SDK and in four crates.
The two library crates (testkit, call-gen) publish to the private brefwiz
registry only, under the proprietary license; the lane and interp crates never
publish. A release build of the test service's Layer 2 must hold neither the
feature nor an export of the harness, no published SDK crate may turn the
feature on by default or depend on a harness crate outside dev-dependencies,
no release workflow or release recipe may name the harness except as a
release-plz package entry. With `--artifacts`, after the TypeScript packages
are built, the published wasm, declaration and runtime files are scanned and
none may carry a lane symbol; a scan that finds no runtime package, wasm or
declaration file fails.
"""

import glob
import json
import os
import re
import subprocess
import sys
from typing import Any

PUBLISHABLE_HARNESS = {"api-bones-sdk-testkit", "api-bones-sdk-call-gen"}
UNPUBLISHED_HARNESS = {"api-bones-sdk-lane", "api-bones-sdk-interp"}
HARNESS_CRATES = PUBLISHABLE_HARNESS | UNPUBLISHED_HARNESS
PRIVATE_REGISTRY = ["brefwiz"]
PACKAGE_ENTRY = re.compile(r'^\s*name\s*=\s*"[A-Za-z0-9_-]+"\s*$')
LANE_SYMBOL = re.compile(rb"__testkit_|BREFWIZ_LANE_SOCKET|LaneDispatch|sdk\.testkit")
PROPRIETARY = "LicenseRef-Brefwiz-Proprietary"
FEATURE = "testkit"
FEATURE_WORD = re.compile(r"(?<![A-Za-z0-9_-])testkit(?![A-Za-z0-9_-])")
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
# The files the npm packages ship; the lane's names (`__testkit_clear_revisions`,
# which exists only behind the `testkit` feature of api-bones-sdk, the lane
# socket, the dispatch and the lane protocol) must never reach them.
RUNTIME_PACKAGE = "api-bones-sdk-runtime-ts/dist/"
PUBLISHED_ARTIFACT_GLOBS = ["*/pkg/**/*", "*/dist/**/*", "tests/*/pkg/**/*", "tests/*/dist/**/*"]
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
        if name in UNPUBLISHED_HARNESS and published:
            failures.append(f"{name} publishes; it is publish = false")
        if name in PUBLISHABLE_HARNESS and package.get("publish") != PRIVATE_REGISTRY:
            failures.append(f"{name} publishes to {package.get('publish')}; it may only publish to {PRIVATE_REGISTRY}")
        if name in HARNESS_CRATES and package["license"] != PROPRIETARY:
            failures.append(f"{name} is licensed {package['license']}; the harness is {PROPRIETARY}")
        if not published or name in HARNESS_CRATES:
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


def harness_name_failures(path: str, text: str) -> list[str]:
    """Release text may name a publishable harness crate only as a release-plz package entry."""
    failures = []
    lines = text.splitlines()
    for number, line in enumerate(lines):
        for crate in sorted(HARNESS_CRATES):
            if not re.search(re.escape(crate) + r"(?![A-Za-z0-9_-])", line):
                continue
            entry = (
                path.endswith("release-plz.toml")
                and crate in PUBLISHABLE_HARNESS
                and PACKAGE_ENTRY.match(line)
                and number > 0
                and lines[number - 1].strip() == "[[package]]"
            )
            if not entry:
                failures.append(f"{path}:{number + 1} names the harness crate {crate} outside a release-plz package entry")
    return failures


def text_failures(files: dict[str, str], makefile: str) -> list[str]:
    """The release files, by path, and the Makefile text that name the harness."""
    failures = []
    for path, text in files.items():
        if FEATURE_WORD.search(text) and not path.endswith("release-plz.toml"):
            failures.append(f"{path} names `{FEATURE}`")
        failures.extend(harness_name_failures(path, text))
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


def artifact_failures(files: dict[str, bytes]) -> list[str]:
    """The published files, by path and bytes, that carry a lane symbol, and what a scan of them lacks."""
    required = [(RUNTIME_PACKAGE, str.startswith), (".wasm", str.endswith), (".d.ts", str.endswith)]
    failures = [
        f"no `{needle}` file was scanned; build the TypeScript packages before the artifact scan"
        for needle, matches in required
        if not any(matches(path, needle) for path in files)
    ]
    return failures + [
        f"{path} carries a lane symbol; the published artifact must not hold the harness"
        for path, data in sorted(files.items())
        if LANE_SYMBOL.search(data)
    ]


def published_artifacts() -> dict[str, bytes]:
    files = {}
    for pattern in PUBLISHED_ARTIFACT_GLOBS:
        for path in glob.glob(pattern, recursive=True):
            if os.path.isfile(path):
                with open(path, "rb") as handle:
                    files[path] = handle.read()
    return files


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
    if "--artifacts" in sys.argv[1:]:
        failures = artifact_failures(published_artifacts())
    else:
        document = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1", "--no-deps"))
        failures = metadata_failures(document["packages"]) + release_text_failures() + writer_failures(native_suite_files()) + release_build_failures()
    for failure in failures:
        print(f"testkit-guard: {failure}", file=sys.stderr)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()

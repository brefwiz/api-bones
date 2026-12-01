# SPDX-License-Identifier: MIT
"""Proves the release guard goes red: each way the harness could leak into a
release is fed to it as synthetic metadata, text, a dependency tree or a symbol
table, and the guard must name it. A clean input must stay green, so a guard
that fails everything does not pass either."""

import importlib.util
import io
import json
import os
import pathlib
import re
import sys
import unittest
from contextlib import redirect_stderr
from unittest import mock
from collections.abc import Sequence
from typing import Any

SPEC = importlib.util.spec_from_file_location("testkit_guard", pathlib.Path(__file__).with_name("testkit-guard.py"))
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def glob_matches(pattern: str, path: str) -> bool:
    regex = re.escape(pattern).replace(r"\*\*/", "(.*/)?").replace(r"\*", "[^/]*")
    return re.fullmatch(regex, path) is not None


def package(name: str, **fields: object) -> dict[str, Any]:
    return {
        "name": name,
        "publish": None,
        "license": "MIT",
        "features": {"default": []},
        "dependencies": [],
    } | fields


def dependency(name: str, kind: str | None = None, features: Sequence[str] = ()) -> dict[str, Any]:
    return {"name": name, "kind": kind, "features": list(features)}


class MetadataTest(unittest.TestCase):
    def test_a_clean_workspace_is_green(self) -> None:
        harness = package("api-bones-sdk-testkit", publish=["brefwiz"], license=guard.PROPRIETARY)
        sdk = package(
            "api-bones-sdk",
            features={"default": [], "testkit": []},
            dependencies=[dependency("api-bones-sdk-testkit", kind="dev", features=["testkit"])],
        )
        self.assertEqual(guard.metadata_failures([harness, sdk]), [])

    def test_an_unpublished_harness_crate_that_publishes_is_refused(self) -> None:
        for name in ("api-bones-sdk-lane", "api-bones-sdk-interp"):
            failures = guard.metadata_failures([package(name, license=guard.PROPRIETARY)])
            self.assertEqual(len(failures), 1)
            self.assertIn("publish = false", failures[0])

    def test_a_publishable_harness_crate_publishes_only_to_the_private_registry(self) -> None:
        for name in ("api-bones-sdk-testkit", "api-bones-sdk-call-gen"):
            self.assertEqual(guard.metadata_failures([package(name, publish=["brefwiz"], license=guard.PROPRIETARY)]), [])
            for publish in (None, [], ["crates-io"], ["brefwiz", "crates-io"]):
                failures = guard.metadata_failures([package(name, publish=publish, license=guard.PROPRIETARY)])
                self.assertEqual(len(failures), 1, (name, publish))
                self.assertIn("may only publish", failures[0])

    def test_a_harness_crate_with_another_license_is_refused(self) -> None:
        failures = guard.metadata_failures([package("api-bones-sdk-testkit", publish=["brefwiz"])])
        self.assertEqual(len(failures), 1)
        self.assertIn("licensed MIT", failures[0])

    def test_a_published_crate_that_turns_the_feature_on_by_default_is_refused(self) -> None:
        sdk = package("api-bones-sdk", features={"default": ["tls", "testkit"], "tls": [], "testkit": []})
        failures = guard.metadata_failures([sdk])
        self.assertEqual(len(failures), 1)
        self.assertIn("enables `testkit` by default", failures[0])

    def test_the_feature_reached_through_a_dependency_feature_is_refused(self) -> None:
        sdk = package("api-bones-sdk", features={"default": ["lane"], "lane": ["dep/testkit"]})
        self.assertEqual(len(guard.metadata_failures([sdk])), 1)

    def test_a_published_crate_that_depends_on_a_harness_crate_is_refused(self) -> None:
        sdk = package("api-bones-sdk", dependencies=[dependency("api-bones-sdk-testkit")])
        failures = guard.metadata_failures([sdk])
        self.assertEqual(len(failures), 1)
        self.assertIn("depends on the harness crate", failures[0])

    def test_a_published_crate_that_enables_the_feature_of_a_dependency_is_refused(self) -> None:
        sdk = package("api-bones-sdk", dependencies=[dependency("api-bones-sdk", features=["testkit"])])
        failures = guard.metadata_failures([sdk])
        self.assertEqual(len(failures), 1)
        self.assertIn("enables `testkit` of", failures[0])

    def test_a_published_harness_crate_may_depend_on_another(self) -> None:
        kit = package("api-bones-sdk-call-gen", publish=["brefwiz"], license=guard.PROPRIETARY, dependencies=[dependency("api-bones-sdk-testkit")])
        self.assertEqual(guard.metadata_failures([kit]), [])

    def test_an_unpublished_crate_may_use_the_harness(self) -> None:
        tool = package("api-bones-tool", publish=[], dependencies=[dependency("api-bones-sdk-testkit")])
        self.assertEqual(guard.metadata_failures([tool]), [])


class TextTest(unittest.TestCase):
    MAKEFILE = "build: ## release build\n\tcargo build --release\n\nci-e2e-ffi-lane:\n\tcargo run --features testkit\n"

    def test_clean_release_text_is_green(self) -> None:
        self.assertEqual(guard.text_failures({".cds/workflows/release.yml": "run: make build\n"}, self.MAKEFILE), [])

    def test_a_release_workflow_that_names_the_feature_is_refused(self) -> None:
        failures = guard.text_failures({".cds/workflows/release.yml": "run: cargo build --features testkit\n"}, self.MAKEFILE)
        self.assertEqual(failures, [".cds/workflows/release.yml names `testkit`"])

    def test_a_release_recipe_that_names_the_feature_is_refused(self) -> None:
        makefile = "ci-release-readiness:\n\tcargo check --features testkit\n"
        failures = guard.text_failures({}, makefile)
        self.assertEqual(len(failures), 1)
        self.assertIn("Makefile target ci-release-readiness", failures[0])


class PackageEntryTest(unittest.TestCase):
    PLZ = "release-plz.toml"

    def test_a_package_entry_may_name_the_publishable_harness_crates(self) -> None:
        text = '[[package]]\nname = "api-bones-sdk-testkit"\n\n[[package]]\nname = "api-bones-sdk-call-gen"\n'
        self.assertEqual(guard.text_failures({self.PLZ: text}, ""), [])

    def test_a_package_entry_may_not_name_an_unpublished_harness_crate(self) -> None:
        failures = guard.text_failures({self.PLZ: '[[package]]\nname = "api-bones-sdk-lane"\n'}, "")
        self.assertEqual(len(failures), 1)

    def test_any_other_mention_in_release_text_is_refused(self) -> None:
        for path, text in [
            (self.PLZ, "# api-bones-sdk-testkit ships\n"),
            (self.PLZ, 'name = "api-bones-sdk-testkit"\n'),
            (".cds/workflows/release.yml", "run: cargo publish -p api-bones-sdk-call-gen\n"),
        ]:
            self.assertEqual(len(guard.text_failures({path: text}, "")), 1, text)

    def test_a_longer_crate_name_is_not_a_mention(self) -> None:
        self.assertEqual(guard.text_failures({".cds/workflows/release.yml": "api-bones-sdk-testkit-extra\n"}, ""), [])


class ArtifactTest(unittest.TestCase):
    CLEAN = {"api-bones-sdk-runtime-ts/dist/index.js": b"export {}", "p/dist/a.wasm": b"\x00clear\x00", "p/dist/a.d.ts": b"export {}"}

    def test_a_published_artifact_with_a_lane_symbol_is_refused(self) -> None:
        for leak in [b"__testkit_clear_revisions", b"BREFWIZ_LANE_SOCKET", b"LaneDispatch", b"bones.sdk.testkit.v1"]:
            failures = guard.artifact_failures(self.CLEAN | {"api-bones-sdk-runtime-ts/dist/lane.js": leak})
            self.assertEqual(len(failures), 1, leak)

    def test_a_clean_scan_is_green(self) -> None:
        self.assertEqual(guard.artifact_failures(self.CLEAN), [])

    def test_a_scan_that_finds_nothing_or_misses_a_kind_is_refused(self) -> None:
        self.assertEqual(len(guard.artifact_failures({})), 3)
        for missing in self.CLEAN:
            self.assertEqual(len(guard.artifact_failures({k: v for k, v in self.CLEAN.items() if k != missing})), 1, missing)


class BuildTest(unittest.TestCase):
    def test_a_release_tree_that_holds_the_harness_is_refused(self) -> None:
        tree = 'api-bones-test-service-l2 v0.0.0\n|-- api-bones-sdk feature "default"\n`-- api-bones-sdk-testkit v0.0.0\n'
        failures = guard.tree_failures(tree)
        self.assertEqual(len(failures), 1)
        self.assertIn("api-bones-sdk-testkit", failures[0])

    def test_a_release_tree_with_the_feature_is_refused(self) -> None:
        self.assertEqual(len(guard.tree_failures('api-bones-sdk feature "testkit"\n')), 1)

    def test_a_clean_release_tree_is_green(self) -> None:
        self.assertEqual(guard.tree_failures('api-bones-test-service-l2 v0.0.0\n`-- api-bones-sdk feature "default"\n'), [])

    def test_a_library_that_exports_the_harness_is_refused(self) -> None:
        symbols = "0000 T _uniffi_api_bones_sdk_testkit_fn_constructor_laneharness_new\n0001 T _uniffi_other\n"
        failures = guard.symbol_failures("lib.so", symbols)
        self.assertEqual(len(failures), 1)
        self.assertIn("exports the harness", failures[0])

    def test_a_library_that_exports_no_harness_is_green(self) -> None:
        self.assertEqual(guard.symbol_failures("lib.so", "0000 T _uniffi_other\n"), [])


class VerdictTest(unittest.TestCase):
    def run_main(self, packages: list[dict[str, Any]], text: Sequence[str] = (), build: Sequence[str] = ()) -> tuple[object, str]:
        document = json.dumps({"packages": packages})
        err = io.StringIO()
        with (
            mock.patch.object(guard, "run", return_value=document),
            mock.patch.object(guard, "release_text_failures", return_value=list(text)),
            mock.patch.object(guard, "release_build_failures", return_value=list(build)),
            redirect_stderr(err),
            self.assertRaises(SystemExit) as exit,
        ):
            guard.main()
        return exit.exception.code, err.getvalue()

    def test_the_artifact_mode_exits_one_on_an_empty_scan_and_zero_on_a_clean_one(self) -> None:
        for files, code in [({}, 1), (ArtifactTest.CLEAN, 0)]:
            with (
                mock.patch.object(guard, "published_artifacts", return_value=files),
                mock.patch.object(sys, "argv", ["testkit-guard.py", "--artifacts"]),
                redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as exit,
            ):
                guard.main()
            self.assertEqual(exit.exception.code, code)

    def test_a_clean_run_exits_zero(self) -> None:
        self.assertEqual(self.run_main([package("api-bones-sdk")]), (0, ""))

    def test_each_kind_of_failure_exits_one_and_is_printed(self) -> None:
        bad = package("api-bones-sdk", dependencies=[dependency("api-bones-sdk-lane")])
        for packages, text, build in [([bad], [], []), ([], ["a names `testkit`"], []), ([], [], ["lib exports the harness"])]:
            code, printed = self.run_main(packages, text, build)
            self.assertEqual(code, 1)
            self.assertIn("testkit-guard:", printed)


class WriterTest(unittest.TestCase):
    def test_a_native_suite_that_can_write_a_golden_is_named(self) -> None:
        files = {
            "tests/sdk-call/kotlin/generated/WidgetsTest.kt": "System.getenv(\"SDK_CALL_GOLDEN\")",
            "api-bones-sdk-call-gen/templates/tests/typescript/suite.tmpl": "golden::write(path)",
            "tests/sdk-call/kotlin/generated/Clean.kt": "assertEquals(1, 1)",
        }
        failures = guard.writer_failures(files)
        self.assertEqual(len(failures), 2)
        self.assertTrue(all("only the direct runner" in failure for failure in failures))

    def test_suites_that_only_read_goldens_are_green(self) -> None:
        self.assertEqual(guard.writer_failures({"a.kt": "readGolden(slug)"}), [])

    def test_the_generators_own_checks_are_not_suites(self) -> None:
        files = {"api-bones-sdk-gen/src/tests/core.rs": "golden::write(path)"}
        self.assertFalse(any(glob_matches(pattern, next(iter(files))) for pattern in guard.NATIVE_SUITE_GLOBS))

    def test_the_real_tree_has_no_golden_writer_in_a_suite(self) -> None:
        root = pathlib.Path(__file__).resolve().parent.parent
        before = os.getcwd()
        os.chdir(root)
        try:
            files = guard.native_suite_files()
        finally:
            os.chdir(before)
        self.assertTrue(any(path.startswith("api-bones-sdk-call-gen/templates/tests/") for path in files))
        self.assertEqual(guard.writer_failures(files), [])


if __name__ == "__main__":
    unittest.main()

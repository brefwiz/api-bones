# SPDX-License-Identifier: MIT
"""Proves every mutation of the table still finds its text in the generated
wrapper, and that only a scenario red by assertion kills one."""

import importlib.util
import json
import pathlib
import unittest

HERE = pathlib.Path(__file__).parent
SPEC = importlib.util.spec_from_file_location("sdk_mutation_canary", HERE / "sdk-mutation-canary.py")
canary = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(canary)

FIXTURES = HERE.parent / "api-bones-sdk-gen" / "tests" / "fixtures"
WRAPPERS = {"kotlin": FIXTURES / "wrapper-kotlin", "typescript": FIXTURES / "wrapper-ts"}


class MutationTest(unittest.TestCase):
    def test_the_table_holds_the_ten_mutations(self) -> None:
        self.assertEqual(list(canary.MUTATIONS["kotlin"]), [f"M{n}" for n in range(1, 11)])

    def test_the_table_holds_the_ten_typescript_mutations(self) -> None:
        self.assertEqual(list(canary.MUTATIONS["typescript"]), [f"T{n}" for n in range(1, 11)])

    def test_every_language_of_the_table_has_a_golden_wrapper(self) -> None:
        self.assertEqual(sorted(canary.MUTATIONS), sorted(WRAPPERS))

    def test_every_pattern_occurs_in_the_golden_wrapper_and_changes_it(self) -> None:
        for lang, table in canary.MUTATIONS.items():
            for ident, mutation in table.items():
                suffix = ".golden" if lang == "typescript" else ""
                text = (WRAPPERS[lang] / (mutation[1] + suffix)).read_text(encoding="utf-8")
                changed = canary.apply(text, mutation)
                self.assertIsNotNone(changed, ident)
                self.assertNotEqual(changed, text, ident)

    def test_a_stale_pattern_applies_to_nothing(self) -> None:
        self.assertIsNone(canary.apply("class A", ("x", "A.kt", "class B", "class C")))

    def test_the_evidence_of_a_run_lies_under_its_language(self) -> None:
        for lang in canary.MUTATIONS:
            self.assertEqual(
                canary.evidence_file(pathlib.Path("evidence"), lang),
                pathlib.Path("evidence") / lang / "sdk-provenance.jsonl",
            )

    def test_only_a_scenario_red_by_assertion_kills(self) -> None:
        red = [
            {"line": "op", "slug": "a", "result": "fail", "failure_kind": "assertion"},
            {"line": "scenario", "slug": "a", "result": "fail"},
            {"line": "scenario", "slug": "b", "result": "pass"},
        ]
        self.assertEqual(canary.killed_by("\n".join(map(json.dumps, red))), ["a"])
        unkinded = [
            {"line": "op", "slug": "a", "result": "fail"},
            {"line": "scenario", "slug": "a", "result": "fail"},
        ]
        self.assertEqual(canary.killed_by("\n".join(map(json.dumps, unkinded))), [])
        crash = [{"line": "scenario", "slug": "a", "result": "fail"}]
        self.assertEqual(canary.killed_by("\n".join(map(json.dumps, crash))), [])
        self.assertEqual(canary.killed_by(""), [])
        for kind in ("crash", "timeout"):
            thrown = [
                {"line": "op", "slug": "a", "result": "fail", "failure_kind": kind},
                {"line": "scenario", "slug": "a", "result": "fail"},
            ]
            self.assertEqual(canary.killed_by("\n".join(map(json.dumps, thrown))), [], kind)
        asserted = [
            {"line": "op", "slug": "a", "result": "fail", "failure_kind": "assertion"},
            {"line": "scenario", "slug": "a", "result": "fail"},
        ]
        self.assertEqual(canary.killed_by("\n".join(map(json.dumps, asserted))), ["a"])
        self.assertEqual(canary.killed_by("not json"), [])


if __name__ == "__main__":
    unittest.main()

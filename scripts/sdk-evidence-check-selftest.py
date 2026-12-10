# SPDX-License-Identifier: MIT
"""Proves the evidence check goes red for each of the eight rules, and stays
green on evidence that holds them all."""

import copy
import hashlib
import importlib.util
import json
import pathlib
import unittest
from typing import Any

SPEC = importlib.util.spec_from_file_location("sdk_evidence_check", pathlib.Path(__file__).with_name("sdk-evidence-check.py"))
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)

MANIFEST = {
    "schema": check.MANIFEST_SCHEMA,
    "idioms": ["await", "pages"],
    "scenarios": [
        {"feature": "sdk_call", "slug": "a", "title": "A", "ops_expected": 2, "sdk_ops": 1, "canary": None,
         "ops": [{"op": "call", "kind": "sdk", "idiom": "await"}, {"op": "expect.pages", "kind": "expect", "idiom": "pages"}]},
        {"feature": "canary", "slug": "c", "title": "C", "ops_expected": 2, "sdk_ops": 1, "canary": 1,
         "ops": [{"op": "call", "kind": "sdk", "idiom": None}, {"op": "expect.value", "kind": "expect", "idiom": None}]},
    ],
}
TEXT = json.dumps(MANIFEST, indent=2) + "\n"
SHA = hashlib.sha256(TEXT.encode()).hexdigest()


def evidence() -> list[dict[str, Any]]:
    def op(slug: str, step: int, name: str, kind: str, idiom: str | None = None, result: str = "pass") -> dict[str, Any]:
        return {"line": "op", "scenario": slug.upper(), "slug": slug, "step": step, "step_text": "s", "op_index": step, "op": name,
                "op_kind": kind, "member": None, "idiom": idiom, "result": result, "error": None}

    def scenario(slug: str, result: str = "pass", seen: int = 2, sdk: int = 1) -> dict[str, Any]:
        return {"line": "scenario", "scenario": slug.upper(), "slug": slug, "result": result, "ops_expected": 2, "ops_seen": seen, "sdk_ops": sdk, "ms": 1}

    return [
        {"line": "run", "schema": check.EVIDENCE_SCHEMA, "surface": "sdk-call", "target": "kotlin", "lane_kind": check.LANE_KIND,
         "package": "pkg", "version": "1", "artifact": {"kind": "jar", "sha256": "aa"}, "manifest_sha256": SHA},
        op("a", 0, "call", "sdk", "await"), op("a", 1, "expect.pages", "expect", "pages"), scenario("a"),
        op("c", 0, "call", "sdk"), op("c", 1, "expect.value", "expect"), scenario("c"),
        {"line": "canary", "slug": "c", "designated_op": 1, "failed_op": 1, "failure_kind": "assertion"},
        {"line": "summary", "declared": 2, "passed": 2, "canary_expected": 1, "canary_red_by_assertion": 1},
    ]


def run(lines: list[dict[str, Any]], manifest: dict[str, Any] = MANIFEST, text: str = TEXT, target: str = "kotlin", package: str = "pkg") -> list[str]:
    return check.failures_of("\n".join(json.dumps(line) for line in lines) + "\n", manifest, text, target, package)


def mutate(lines: list[dict[str, Any]], kind: str, **fields: object) -> list[dict[str, Any]]:
    lines = copy.deepcopy(lines)
    for line in lines:
        if line["line"] == kind:
            line.update(fields)
            break
    return lines


class RulesTest(unittest.TestCase):
    def assert_red(self, found: list[str], rule: str) -> None:
        self.assertTrue(any(rule in failure for failure in found), found)

    def test_evidence_that_holds_every_rule_is_green(self) -> None:
        self.assertEqual(run(evidence()), [])

    def test_rule_1_the_target_the_package_and_the_artifact(self) -> None:
        self.assert_red(run(evidence(), target="swift"), "rule 1")
        self.assert_red(run(evidence(), package="other"), "rule 1")
        self.assert_red(run(mutate(evidence(), "run", artifact={"kind": "jar", "sha256": ""})), "rule 1")
        self.assert_red(run(mutate(evidence(), "run", lane_kind="wire")), "rule 1")

    def test_rule_2_the_scenario_set_is_the_manifest_exactly(self) -> None:
        lines = [line for line in evidence() if line.get("slug") != "c"]
        self.assert_red(run(lines), "rule 2: the scenario c did not run")
        extra = evidence() + [dict(evidence()[3], slug="z")]
        self.assert_red(run(extra), "rule 2: the scenario z is not in the manifest")
        self.assert_red(run(evidence() + [evidence()[3]]), "ran twice")
        self.assert_red(run([evidence()[0]]), "rule 2")

    def test_rule_3_every_scenario_passes_with_every_operation_and_an_sdk_call(self) -> None:
        self.assert_red(run(mutate(evidence(), "scenario", result="fail")), "rule 3")
        self.assert_red(run(mutate(evidence(), "scenario", ops_seen=1)), "rule 3")
        self.assert_red(run(mutate(evidence(), "scenario", sdk_ops=0)), "rule 3")

    def test_rule_3_the_operation_lines_are_the_ones_the_scenario_counted(self) -> None:
        missing = [line for line in evidence() if not (line["line"] == "op" and line["slug"] == "a" and line["step"] == 1)]
        self.assert_red(run(missing), "wrote 1 operation lines, ops_seen is 2")
        self.assert_red(run(missing), "wrote 1 operation lines, ops_expected is 2")
        extra = evidence()
        extra.insert(3, dict(extra[1], step=2, op_index=2))
        self.assert_red(run(extra), "wrote 3 operation lines")
        stray = evidence()
        stray.insert(1, dict(stray[1], slug="z"))
        self.assert_red(run(stray), "belong to z")

    def test_rule_4_no_operation_fails_or_is_unsupported(self) -> None:
        for result in ("fail", "unsupported"):
            self.assert_red(run(mutate(evidence(), "op", result=result)), "rule 4")

    def test_rule_5_every_idiom_of_the_manifest_has_a_passing_operation(self) -> None:
        self.assert_red(run(evidence(), manifest=dict(MANIFEST, idioms=["await", "pages", "gc"])), "rule 5: no operation passed the idiom gc")
        self.assert_red(run(mutate(evidence(), "op", result="fail")), "rule 5")

    def test_rule_6_a_canary_is_red_at_its_designated_operation_by_assertion(self) -> None:
        self.assert_red(run([line for line in evidence() if line["line"] != "canary"]), "rule 6")
        for field, value in (("failure_kind", "crash"), ("failure_kind", "timeout"), ("failed_op", 0), ("designated_op", 0)):
            lines = copy.deepcopy(evidence())
            next(line for line in lines if line["line"] == "canary")[field] = value
            self.assert_red(run(lines), "rule 6")
        self.assert_red(run(evidence() + [{"line": "canary", "slug": "a", "designated_op": 0, "failed_op": 0, "failure_kind": "assertion"}]), "rule 6")

    def test_rule_7_the_manifest_is_the_committed_one(self) -> None:
        self.assert_red(run(mutate(evidence(), "run", manifest_sha256="00")), "rule 7")
        self.assert_red(run(evidence(), text=TEXT + " "), "rule 7")

    def test_rule_8_each_when_block_passes_its_one_export_call(self) -> None:
        def blocked(*calls: bool) -> tuple[dict[str, Any], str]:
            manifest = copy.deepcopy(MANIFEST)
            for op, call in zip(manifest["scenarios"][0]["ops"], calls):
                op.update(when_block=0, call=call)
            return manifest, json.dumps(manifest, indent=2) + "\n"

        def judge(lines: list[dict[str, Any]], *calls: bool) -> list[str]:
            manifest, text = blocked(*calls)
            lines = mutate(lines, "run", manifest_sha256=hashlib.sha256(text.encode()).hexdigest())
            return run(lines, manifest=manifest, text=text)

        self.assertEqual(judge(evidence(), True, False), [])
        self.assert_red(judge(evidence(), False, False), "rule 8: a When block 0 lists 0 export calls")
        self.assert_red(judge(evidence(), True, True), "rule 8: a When block 0 lists 2 export calls")
        for fields in ({"op": "walk"}, {"result": "fail"}, {"op_index": 7}):
            self.assert_red(judge(mutate(evidence(), "op", **fields), True, False), "rule 8: a When block 0 did not pass its call")

    def test_the_summary_and_malformed_lines_are_held_too(self) -> None:
        self.assert_red(run(mutate(evidence(), "summary", passed=1)), "the summary")
        self.assert_red(run(mutate(evidence(), "summary", canary_red_by_assertion=0)), "the summary")
        self.assert_red(run([line for line in evidence() if line["line"] != "summary"]), "summary lines")
        self.assert_red(check.failures_of("not json\n", MANIFEST, TEXT, "kotlin", "pkg"), "is not an evidence line")
        self.assert_red(run(evidence(), manifest=dict(MANIFEST, schema="other")), "manifest schema")


if __name__ == "__main__":
    unittest.main()

# SPDX-License-Identifier: MIT
"""Holds one generated native suite to the eight rules of green.

Reads the `bones.sdk.evidence.v2` file a suite wrote and the committed
`census-manifest.json` of its target, and prints every rule that does not hold.
The closure runner applies the same rules; this is what `make sdk-call-<lang>`
runs before it lets a suite count.
"""

import argparse
import collections
import hashlib
import json
import pathlib
import sys
from typing import Any

EVIDENCE_SCHEMA = "bones.sdk.evidence.v2"
MANIFEST_SCHEMA = "bones.sdk.manifest.v2"
LANE_KIND = "generated-native"


def parse(text: str) -> tuple[dict[str, list[dict[str, Any]]], list[str]]:
    """The evidence lines by kind. Anything that is not a JSON object per line is red."""
    lines = {"run": [], "op": [], "scenario": [], "canary": [], "summary": []}
    failures = []
    for number, raw in enumerate(text.splitlines(), 1):
        try:
            line = json.loads(raw)
            kind = line["line"]
            lines[kind].append(line)
        except (ValueError, KeyError, TypeError):
            failures.append(f"line {number} is not an evidence line")
    return lines, failures


def failures_of(text: str, manifest: dict[str, Any], manifest_text: str, target: str, package: str) -> list[str]:
    lines, failures = parse(text)
    if manifest.get("schema") != MANIFEST_SCHEMA:
        failures.append(f"the manifest schema is {manifest.get('schema')}, not {MANIFEST_SCHEMA}")
    runs = lines["run"]
    if len(runs) != 1:
        return failures + [f"the evidence holds {len(runs)} run lines, not one"]
    run = runs[0]
    # 1
    if run.get("schema") != EVIDENCE_SCHEMA:
        failures.append(f"rule 1: the run schema is {run.get('schema')}, not {EVIDENCE_SCHEMA}")
    if run.get("lane_kind") != LANE_KIND:
        failures.append(f"rule 1: the lane kind is {run.get('lane_kind')}, not {LANE_KIND}")
    if run.get("target") != target:
        failures.append(f"rule 1: the run proves {run.get('target')}, not {target}")
    if run.get("package") != package:
        failures.append(f"rule 1: the run consumed {run.get('package')}, not {package}")
    if not (run.get("artifact") or {}).get("sha256"):
        failures.append("rule 1: the run names no artifact sha256")
    # 2
    canonical = {(s["feature"], s["slug"]): s for s in manifest["scenarios"]}
    seen = {}
    for scenario in lines["scenario"]:
        key = scenario["slug"]
        if key in seen:
            failures.append(f"rule 2: the scenario {key} ran twice")
        seen[key] = scenario
    expected = {slug for _, slug in canonical}
    for slug in sorted(expected - set(seen)):
        failures.append(f"rule 2: the scenario {slug} did not run")
    for slug in sorted(set(seen) - expected):
        failures.append(f"rule 2: the scenario {slug} is not in the manifest")
    if not canonical:
        failures.append("rule 2: the manifest lists no scenario")
    # 3
    by_slug = {slug: s for (_, slug), s in canonical.items()}
    for slug, scenario in seen.items():
        listed = by_slug.get(slug)
        if scenario["result"] != "pass":
            failures.append(f"rule 3: the scenario {slug} did not pass")
        if scenario["ops_seen"] != scenario["ops_expected"] or (listed and scenario["ops_expected"] != listed["ops_expected"]):
            failures.append(f"rule 3: the scenario {slug} saw {scenario['ops_seen']} operations, the manifest lists {listed and listed['ops_expected']}")
        if scenario["sdk_ops"] < 1:
            failures.append(f"rule 3: the scenario {slug} called nothing of the SDK")
    written = collections.Counter(op.get("slug") for op in lines["op"])
    for slug, scenario in seen.items():
        for field in ("ops_seen", "ops_expected"):
            if written[slug] != scenario[field]:
                failures.append(f"rule 3: the scenario {slug} wrote {written[slug]} operation lines, {field} is {scenario[field]}")
    for slug in sorted(set(written) - set(seen)):
        failures.append(f"rule 3: {written[slug]} operation lines belong to {slug}, which wrote no scenario line")
    # 4
    for op in lines["op"]:
        if op["result"] != "pass":
            failures.append(f"rule 4: {op['slug']} step {op['step']} {op['op']} is {op['result']}: {op.get('error')}")
    # 5
    passed = {op["idiom"] for op in lines["op"] if op["result"] == "pass" and op.get("idiom")}
    for idiom in manifest["idioms"]:
        if idiom not in passed:
            failures.append(f"rule 5: no operation passed the idiom {idiom}")
    # 6
    canaries = {line["slug"]: line for line in lines["canary"]}
    for (_, slug), listed in canonical.items():
        designated = listed.get("canary")
        if designated is None:
            if slug in canaries:
                failures.append(f"rule 6: {slug} is no canary and reported one")
            continue
        line = canaries.get(slug)
        if line is None:
            failures.append(f"rule 6: the canary {slug} was not red")
        elif line["designated_op"] != designated or line["failed_op"] != designated or line["failure_kind"] != "assertion":
            failures.append(f"rule 6: the canary {slug} went red at op {line['failed_op']} by {line['failure_kind']}, not at op {designated} by assertion")
    # 7
    digest = hashlib.sha256(manifest_text.encode()).hexdigest()
    if run.get("manifest_sha256") != digest:
        failures.append(f"rule 7: the run used the manifest {run.get('manifest_sha256')}, the committed one is {digest}")
    # 8
    lined = {(op.get("slug"), op.get("op_index")): op for op in lines["op"]}
    for (_, slug), listed in canonical.items():
        blocks = collections.defaultdict(list)
        for index, op in enumerate(listed["ops"]):
            if op.get("when_block") is not None:
                blocks[op["when_block"]].append((index, op))
        for block, ops in sorted(blocks.items()):
            calls = [(index, op) for index, op in ops if op["call"]]
            if len(calls) != 1:
                failures.append(f"rule 8: {slug} When block {block} lists {len(calls)} export calls, not one")
            for index, op in calls:
                line = lined.get((slug, index))
                if line is None or line["op"] != op["op"] or line["result"] != "pass":
                    failures.append(f"rule 8: {slug} When block {block} did not pass its call {op['op']} at op {index}")
    # summary
    if len(lines["summary"]) != 1:
        failures.append(f"the evidence holds {len(lines['summary'])} summary lines, not one")
    else:
        summary = lines["summary"][0]
        declared = len(canonical)
        canary_expected = sum(1 for s in canonical.values() if s.get("canary") is not None)
        if summary["declared"] != declared or summary["passed"] != declared:
            failures.append(f"the summary declares {summary['declared']} and passes {summary['passed']} of {declared}")
        if summary["canary_expected"] != canary_expected or summary["canary_red_by_assertion"] != canary_expected:
            failures.append(f"the summary holds {summary['canary_red_by_assertion']} of {canary_expected} canaries red by assertion")
    return failures


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--evidence", required=True)
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--package", required=True)
    args = parser.parse_args()
    evidence = pathlib.Path(args.evidence)
    if not evidence.is_file():
        sys.exit(f"sdk-evidence-check: {evidence} is missing; a suite that wrote no evidence is red")
    manifest_text = pathlib.Path(args.manifest).read_text(encoding="utf-8")
    found = failures_of(evidence.read_text(encoding="utf-8"), json.loads(manifest_text), manifest_text, args.target, args.package)
    for failure in found:
        print(f"sdk-evidence-check: {failure}", file=sys.stderr)
    sys.exit(1 if found else 0)


if __name__ == "__main__":
    main()

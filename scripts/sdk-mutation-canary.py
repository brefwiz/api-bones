# SPDX-License-Identifier: MIT
"""Nightly mutation canary of the generated native suites.

A suite that passes against a wrapper that is broken proves nothing. For each
mutation of the table, the generated wrapper sources are copied, one defect is
written into the copy, the package is rebuilt from the copy and the suite is
run against it. The mutation is killed only when the suite wrote evidence in
which at least one scenario is red by assertion: a copy that does not compile,
or a suite that wrote nothing, kills nothing. A mutation that finds no text to
change is red too, because a stale pattern would let every wrapper pass.
"""

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys

# id -> (what breaks, file relative to the wrapper source root, text, replacement).
# Every pattern is read from the generated wrapper and must occur in it.
MUTATIONS = {
    "kotlin": {
        "M1": ("leaving a walk does not leave the list", "Pages.kt", "if (owned) ffi.leave()", "if (owned) Unit"),
        "M2": ("a refusal loses its code", "Errors.kt", "CallError.parseFrom(callBytes())", "CallError.parseFrom(callBytes()).toBuilder().clearCode().build()"),
        "M3": ("withPrefetch is ignored", "Pages.kt", "ffi.withPrefetch(ahead(pages))", "ffi.withPrefetch(ahead(0u))"),
        "M4": ("the items of a page come reordered", "Pages.kt", "page.items.forEach { emit(it) }", "page.items.asReversed().forEach { emit(it) }"),
        "M5": ("closing a list does not cancel it", "Pages.kt", "override fun close() = cancel()", "override fun close() = Unit"),
        "M6": ("a failed list is thrown as a failed call", "Errors.kt", "if (call.hasPage()) ApiBonesError.ListFailed(call) else", "if (call.hasPage()) ApiBonesError.Call(call) else"),
        "M7": ("the trace argument is ignored", "Pages.kt", "traceparent = trace?.traceparent,", "traceparent = null,"),
        "M8": ("the base URL is defaulted", "ApiBonesClient.kt", "ClientFfi(baseUrl, hostGuard,", "ClientFfi(null, hostGuard,"),
        "M9": ("a page never comes from the cache", "Pages.kt", "fromCache = page.fromCache,", "fromCache = false,"),
        "M10": ("the first page is built as the next page", "Pages.kt", "mapped { ffi.firstPage() }", "mapped { ffi.next()!! }"),
    },
    "typescript": {
        "T1": ("the prefetch option is ignored", "client.ts", "prefetch: opts?.prefetch,", "prefetch: undefined,"),
        "T2": ("the trace arguments are ignored", "client.ts", "ctx.traceparent, ctx.tracestate,", "undefined, undefined,"),
        "T3": ("the base URL is defaulted", "client.ts", "opts?.baseUrl ?? pageOrigin()", "pageOrigin()"),
        "T4": ("the abort signal of a call is dropped", "client.ts", "callCtx(opts?.signal)", "callCtx(undefined)"),
        "T5": ("a refused call loses its typed error", "client.ts", "throw mapError(rejection);", "throw rejection;"),
        "T6": ("a failed list loses its typed error", "client.ts", "return mapCallError(rejection);", "return rejection;"),
        "T7": ("the page size of a list is ignored", "client.ts", "pageSize: opts?.pageSize", "pageSize: undefined"),
        "T8": ("the default page size is ignored", "client.ts", "defaultPageSize: opts?.defaultPageSize", "defaultPageSize: undefined"),
        "T9": ("a batch asks for its first id only", "client.ts", "ids: [...ids]", "ids: [...ids].slice(0, 1)"),
        "T10": ("a static answer is off by one", "client.ts", "fromBinary(UInt32ValueSchema, bytes).value", "fromBinary(UInt32ValueSchema, bytes).value + 1"),
    },
}


def apply(text: str, mutation: tuple[str, str, str, str]) -> str | None:
    """`text` with the defect written in; none when the pattern is not there."""
    _, _, pattern, replacement = mutation
    return text.replace(pattern, replacement) if pattern in text else None


def killed_by(evidence_text: str) -> list[str]:
    """The scenarios red by assertion in the evidence of a run, empty when it proves no kill.

    A failed operation counts only when it says assertion; a line that names
    another kind, or none, proves no kill.
    """
    red = []
    failing = set()
    for raw in evidence_text.splitlines():
        try:
            line = json.loads(raw)
        except ValueError:
            return []
        if line.get("line") == "op" and line.get("result") == "fail" and line.get("failure_kind") == "assertion":
            failing.add(line["slug"])
        if line.get("line") == "scenario" and line.get("result") != "pass":
            red.append(line["slug"])
    return sorted(set(red) & failing)


def evidence_file(evidence: pathlib.Path, lang: str) -> pathlib.Path:
    """Where the suite of `lang` writes its evidence under the evidence root of a run."""
    return evidence / lang / "sdk-provenance.jsonl"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--lang", required=True, choices=sorted(MUTATIONS))
    parser.add_argument("--wrapper", required=True, help="the generated wrapper source root")
    parser.add_argument("--work", required=True, help="where each mutated copy and its evidence go")
    parser.add_argument("--report", required=True)
    parser.add_argument("command", nargs="+", help="rebuilds the package from $SDK_CALL_WRAPPER and runs the suite")
    args = parser.parse_args()
    work = pathlib.Path(args.work)
    report = []
    for ident, mutation in MUTATIONS[args.lang].items():
        copy = work / ident / "wrapper"
        evidence = work / ident / "evidence"
        shutil.rmtree(work / ident, ignore_errors=True)
        shutil.copytree(args.wrapper, copy)
        target = next(iter(copy.rglob(mutation[1])), None)
        changed = apply(target.read_text(encoding="utf-8"), mutation) if target else None
        entry = {"id": ident, "breaks": mutation[0], "applied": changed is not None, "killed": False, "red_scenarios": []}
        if changed is not None:
            target.write_text(changed, encoding="utf-8")
            evidence.mkdir(parents=True)
            env = {**os.environ, "SDK_CALL_WRAPPER": str(copy), "BREFWIZ_SDK_EVIDENCE": str(evidence)}
            subprocess.run(args.command, env=env, check=False)
            file = evidence_file(evidence, args.lang)
            entry["red_scenarios"] = killed_by(file.read_text(encoding="utf-8")) if file.is_file() else []
            entry["killed"] = bool(entry["red_scenarios"])
        report.append(entry)
    pathlib.Path(args.report).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    survivors = [e["id"] for e in report if not e["killed"]]
    for ident in survivors:
        print(f"sdk-mutation-canary: {ident} was not killed by any scenario", file=sys.stderr)
    sys.exit(1 if survivors else 0)


if __name__ == "__main__":
    main()

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The goldens of a program whose every op yields unit, shared by the unit and
//! the golden tests of `tests <language>`. Included by path.

use std::collections::BTreeMap;

use api_bones_sdk_testkit::golden::{GOLDEN_SCHEMA, Golden, GoldenStep, RECORDER};
use api_bones_sdk_testkit::program::Program;
use serde_json::json;

/// What the direct lane would record for `program`, by scenario slug.
pub fn unit_goldens(program: &Program) -> BTreeMap<String, Golden> {
    let sha256 = program.sha256();
    program
        .scenarios
        .iter()
        .map(|scenario| {
            let steps = scenario
                .steps
                .iter()
                .map(|step| GoldenStep {
                    text: step.text.clone(),
                    kind: step.kind,
                    ops: step.ops.clone(),
                    outcome: step
                        .ops
                        .iter()
                        .filter_map(|op| op.id())
                        .map(|id| (id.to_owned(), json!({"kind": "unit"})))
                        .collect(),
                })
                .collect();
            (
                scenario.slug.clone(),
                Golden {
                    schema: GOLDEN_SCHEMA.into(),
                    recorded_by: RECORDER.into(),
                    program_sha256: sha256.clone(),
                    fixture_sha256: "f".into(),
                    feature: "f".into(),
                    line: scenario.line,
                    title: scenario.title.clone(),
                    steps,
                },
            )
        })
        .collect()
}

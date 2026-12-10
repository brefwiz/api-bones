// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What the lane tells the closure runner: the ops each scenario executed, as
//! `bones.sdk.evidence.v2`, and the manifest of the ops each must execute.
//!
//! The interpreter runs a scenario as a whole and reports the step it stopped
//! at, so an op is recorded as executed when its step was reached and passed,
//! and the last op of the step that stopped it is the one recorded as failed.

use api_bones_sdk_testkit::census::v2::{
    FailureKind, ManifestError, ManifestOp, ManifestScenario, OpKind, OpLine, OpResult, Recorder,
    idiom_of, render_manifest,
};
use api_bones_sdk_testkit::program::{Op, OpKind as ProgramKind, call_flags};
use serde_json::Value;

use crate::corpus::{Corpus, Entry};

/// An op as the evidence and the manifest name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// The op: `open`, `list.next`, `expect.pages`, ...
    pub name: String,
    /// The kind of the op.
    pub kind: OpKind,
    /// The member of the surface the op calls.
    pub member: Option<String>,
    /// The idiom the op exercises.
    pub idiom: Option<String>,
}

/// How the evidence and the manifest describe `op`.
///
/// # Panics
/// Never: every op of a program serialises.
#[must_use]
pub fn describe(op: &Op) -> Described {
    let json = serde_json::to_value(op).expect("an op serialises");
    let text = |key: &str| json.get(key).and_then(Value::as_str).map(str::to_owned);
    Described {
        name: text("op").unwrap_or_default(),
        kind: match op.kind() {
            ProgramKind::Sdk => OpKind::Sdk,
            ProgramKind::Host => OpKind::Host,
            ProgramKind::Expect => OpKind::Expect,
            ProgramKind::Fixture | ProgramKind::Gate => OpKind::Fixture,
        },
        member: text("method").or_else(|| text("func")),
        idiom: idiom_of(op).map(str::to_owned),
    }
}

/// Every op of `entry` with the step it belongs to and its index in the
/// scenario.
fn ops_of(entry: &Entry) -> Vec<(usize, &str, &Op)> {
    entry
        .program
        .steps
        .iter()
        .enumerate()
        .flat_map(|(at, step)| step.ops.iter().map(move |op| (at, step.text.as_str(), op)))
        .collect()
}

/// The manifest of the corpus: what every scenario must execute.
///
/// # Errors
/// When two scenarios collide, one calls nothing of the SDK, a canary
/// designates something that is not an expectation, or an op names an idiom
/// the manifest does not require.
pub fn manifest(corpus: &Corpus) -> Result<String, ManifestError> {
    let scenarios: Vec<ManifestScenario> = corpus
        .entries()
        .map(|entry| {
            let ops = ops_of(entry);
            let blocked: Vec<(Option<usize>, &Op)> = ops
                .iter()
                .map(|&(at, _, op)| (entry.program.steps[at].when_block, op))
                .collect();
            let calls = call_flags(&blocked);
            ManifestScenario {
                feature: entry.feature.clone(),
                slug: entry.program.slug.clone(),
                title: entry.program.title.clone(),
                canary: entry.canary.then(|| ops.len().saturating_sub(1)),
                ops: ops
                    .iter()
                    .zip(blocked.iter().zip(calls))
                    .map(|(&(step, _, op), (&(when_block, _), call))| {
                        let described = describe(op);
                        ManifestOp {
                            op: described.name,
                            kind: described.kind,
                            idiom: described.idiom,
                            step,
                            when_block,
                            call,
                        }
                    })
                    .collect(),
            }
        })
        .collect();
    render_manifest(&scenarios)
}

/// How far a scenario got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reached {
    /// Every step ran and held.
    All,
    /// The step at `step` did not hold.
    Stopped {
        /// The index of the step.
        step: usize,
        /// How it did not hold.
        kind: FailureKind,
        /// Why.
        error: String,
    },
}

/// Records the ops `entry` executed, given how far it `reached`.
pub fn record(recorder: &Recorder, entry: &Entry, ms: u64, reached: &Reached) {
    let ops = ops_of(entry);
    let designated = entry.canary.then(|| ops.len().saturating_sub(1));
    recorder.begin_scenario(
        &entry.program.title,
        &entry.program.slug,
        ops.len(),
        designated,
    );
    let stopped = match reached {
        Reached::All => usize::MAX,
        Reached::Stopped { step, .. } => *step,
    };
    for (index, (step, text, op)) in ops.iter().enumerate() {
        if *step > stopped {
            break;
        }
        let described = describe(op);
        let last_of_step = ops.get(index + 1).is_none_or(|next| next.0 != *step);
        let mut line = OpLine {
            step: *step,
            step_text: (*text).to_owned(),
            op_index: index,
            op: described.name,
            op_kind: described.kind,
            member: described.member,
            idiom: described.idiom,
            result: OpResult::Pass,
            error: None,
            failure_kind: None,
        };
        let red = match reached {
            Reached::Stopped {
                step: at,
                kind,
                error,
            } if *at == *step && last_of_step => Some((*kind, error)),
            _ => None,
        };
        if designated == Some(index) {
            recorder.canary_op(line, red.map(|(kind, _)| kind));
        } else if let Some((kind, error)) = red {
            line.result = OpResult::Fail;
            line.error = Some(error.clone());
            line.failure_kind = Some(kind);
            recorder.op(line);
        } else {
            recorder.op(line);
        }
    }
    recorder.end_scenario(ms);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use api_bones_sdk_testkit::census::v2::{Run, required_idioms};
    use api_bones_sdk_testkit::compile::{LITERAL_STEP_FEATURES, compile_feature};

    use super::*;

    fn corpus() -> Corpus {
        Corpus::load(
            Path::new(&format!("{}/../features", env!("CARGO_MANIFEST_DIR"))),
            "rust",
        )
        .unwrap()
    }

    #[test]
    fn an_op_is_named_by_its_wire_name_and_its_member() {
        let described = describe(&Op::ListWithPrefetch {
            of: "o1".into(),
            pages: 2,
        });
        assert_eq!(described.name, "list.with_prefetch");
        assert_eq!(described.kind, OpKind::Sdk);
        assert_eq!(described.idiom.as_deref(), Some("prefetch"));
        let gate = describe(&Op::GateRelease);
        assert_eq!((gate.kind, gate.idiom), (OpKind::Fixture, None));
    }

    /// Every target a feature of the contract is scoped to.
    const TARGETS: [&str; 7] = [
        "rust",
        "typescript",
        "kotlin",
        "swift",
        "dart",
        "python",
        "go",
    ];

    /// The idioms of every op the contract carries: the corpus of each target,
    /// and the object features no corpus compiles, which each lane drives
    /// through its own steps but whose rows lower to the same ops. The steps of
    /// the other literal-step features have no row.
    fn idioms_of_the_contract() -> Vec<String> {
        let features = format!("{}/../features", env!("CARGO_MANIFEST_DIR"));
        let mut seen: Vec<String> = Vec::new();
        for target in TARGETS {
            let corpus = Corpus::load(Path::new(&features), target).unwrap();
            seen.extend(
                corpus
                    .entries()
                    .flat_map(ops_of_entry)
                    .filter_map(|op| describe(op).idiom),
            );
        }
        for stem in ["sdk_object", "sdk_object_hold", "sdk_object_release"] {
            assert!(LITERAL_STEP_FEATURES.contains(&stem), "{stem} is compiled");
            let text = std::fs::read_to_string(format!("{features}/{stem}.feature")).unwrap();
            let compiled = compile_feature(stem, &text).unwrap();
            let idioms: Vec<String> = compiled
                .program
                .scenarios
                .iter()
                .flat_map(|scenario| &scenario.steps)
                .flat_map(|step| &step.ops)
                .filter_map(|op| describe(op).idiom)
                .collect();
            assert!(
                !idioms.is_empty(),
                "{stem} lowers to no op that exercises an idiom"
            );
            seen.extend(idioms);
        }
        seen
    }

    #[test]
    fn the_contract_exercises_every_idiom_a_target_must_pass() {
        let seen = idioms_of_the_contract();
        let missing: Vec<&str> = required_idioms()
            .into_iter()
            .filter(|idiom| !seen.iter().any(|seen| seen == idiom))
            .collect();
        assert!(
            missing.is_empty(),
            "no op of the contract exercises {missing:?}"
        );
    }

    #[test]
    fn the_committed_manifest_is_what_the_corpus_renders() {
        let rendered = manifest(&corpus()).unwrap();
        let committed = format!("{}/../census-manifest.json", env!("CARGO_MANIFEST_DIR"));
        if std::env::var("SDK_CALL_MANIFEST").as_deref() == Ok("record") {
            std::fs::write(&committed, &rendered).unwrap();
        }
        let on_disk = std::fs::read_to_string(&committed).unwrap_or_else(|error| {
            panic!("{committed}: {error}; record it with SDK_CALL_MANIFEST=record")
        });
        assert_eq!(
            on_disk, rendered,
            "{committed} is stale; record it with SDK_CALL_MANIFEST=record"
        );
    }

    fn ops_of_entry(entry: &Entry) -> Vec<&Op> {
        ops_of(entry).into_iter().map(|(_, _, op)| op).collect()
    }

    #[test]
    fn the_manifest_lists_every_scenario_and_designates_each_canary() {
        let corpus = corpus();
        let text = manifest(&corpus).unwrap();
        let document: Value = serde_json::from_str(&text).unwrap();
        let scenarios = document["scenarios"].as_array().unwrap();
        assert_eq!(scenarios.len(), corpus.entries().count());
        let canaries = scenarios.iter().filter(|s| !s["canary"].is_null()).count();
        assert_eq!(canaries, api_bones_sdk_testkit::canary::ALL.len());
    }

    #[test]
    fn a_scenario_that_held_is_recorded_op_by_op_and_a_red_canary_passes() {
        let corpus = corpus();
        let entry = corpus.entries().find(|entry| entry.canary).unwrap();
        let total = ops_of(entry).len();
        let last_step = entry.program.steps.len() - 1;
        let recorder = Recorder::default();
        let red = Reached::Stopped {
            step: last_step,
            kind: FailureKind::Assertion,
            error: "red".into(),
        };
        record(&recorder, entry, 5, &red);
        let summary = recorder.finish(&Run::default(), None).unwrap();
        assert_eq!((summary.declared, summary.passed), (1, 1));
        assert_eq!(summary.canary_red_by_assertion, 1);
        assert!(total >= 2);

        let held = Recorder::default();
        record(&held, entry, 5, &Reached::All);
        assert!(held.finish(&Run::default(), None).is_err());
    }
}

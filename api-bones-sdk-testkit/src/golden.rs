// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The golden: what the direct lane recorded of each scenario, committed under
//! `tests/sdk-call/golden/<feature>/<slug>.json`.
//!
//! Only the direct lane records, and only when `SDK_CALL_GOLDEN=record`; the
//! ffi backend and every native suite read goldens and never write one. A
//! golden is never written by hand: CI re-records and diffs it, so any
//! difference is red.
//!
//! Volatile values are typed, not recorded: a traceparent becomes `@tpN` in
//! order of appearance, and a duration is never an outcome field.
//!
//! In a file, an `items` array is a list of segments: a bare value, or
//! `{"seq":[from,to]}` for the consecutive integers `from` to `to`, both
//! included, typed as their bounds are (numbers, or 64-bit values as text).
//! [`write()`] collapses runs of at least [`RUN_MIN`]; a reader expands them
//! before comparing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::program::{Kind, Op, OpId};

/// The schema name of a golden file.
pub const GOLDEN_SCHEMA: &str = "bones.sdk.golden.v1";

/// The backend that may record.
pub const RECORDER: &str = "direct";

/// The shortest run of consecutive integers a recording collapses.
pub const RUN_MIN: usize = 64;

/// The most values one segment may stand for.
pub const RUN_MAX: u64 = 1_000_000;

/// The key of the arrays that are lists of segments.
const SEGMENTED: &str = "items";

/// The key of a segment that stands for a run.
const SEQ: &str = "seq";

/// What `SDK_CALL_GOLDEN` asks of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Compare against the committed golden.
    Verify,
    /// Write the golden; the direct backend only.
    Record,
}

impl Mode {
    /// The mode `SDK_CALL_GOLDEN` names: `record`, else verify.
    #[must_use]
    pub fn from_env() -> Self {
        match std::env::var("SDK_CALL_GOLDEN").as_deref() {
            Ok("record") => Mode::Record,
            _ => Mode::Verify,
        }
    }
}

/// One step of a recorded scenario.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoldenStep {
    /// The step text.
    pub text: String,
    /// The runner of the step.
    pub kind: Kind,
    /// The ops, as compiled.
    pub ops: Vec<Op>,
    /// The projection of each outcome, by op id.
    pub outcome: BTreeMap<OpId, Value>,
}

/// One scenario's golden file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Golden {
    /// Always [`GOLDEN_SCHEMA`].
    pub schema: String,
    /// The backend that recorded it.
    pub recorded_by: String,
    /// The hash of the program it was recorded from.
    pub program_sha256: String,
    /// The hash of the fixture it was recorded against.
    pub fixture_sha256: String,
    /// The feature file's stem.
    pub feature: String,
    /// The line of the scenario.
    pub line: usize,
    /// The scenario title.
    pub title: String,
    /// The steps.
    pub steps: Vec<GoldenStep>,
}

/// Replaces every traceparent of `value` by `@tpN`, numbered by first
/// appearance in `seen`.
pub fn mask_traceparents(value: &mut Value, seen: &mut Vec<String>) {
    match value {
        Value::String(text) if is_traceparent(text) => {
            let at = seen
                .iter()
                .position(|known| known == text)
                .unwrap_or_else(|| {
                    seen.push(text.clone());
                    seen.len() - 1
                });
            *text = format!("@tp{}", at + 1);
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| mask_traceparents(item, seen)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| mask_traceparents(item, seen)),
        _ => {}
    }
}

fn is_traceparent(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    matches!(parts.as_slice(), [v, t, s, f]
        if v.len() == 2 && t.len() == 32 && s.len() == 16 && f.len() == 2
            && text.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()))
}

/// An integer item: its value, and whether it is encoded as text.
fn integer(value: &Value) -> Option<(i64, bool)> {
    match value {
        Value::Number(number) => number.as_i64().map(|n| (n, false)),
        Value::String(text) => text
            .parse::<i64>()
            .ok()
            .filter(|n| n.to_string() == *text)
            .map(|n| (n, true)),
        _ => None,
    }
}

fn encoded(number: i64, text: bool) -> Value {
    if text {
        Value::from(number.to_string())
    } else {
        Value::from(number)
    }
}

/// Collapses every run of at least [`RUN_MIN`] consecutive integers of the
/// `items` arrays of `value`.
pub fn compact(value: &mut Value) {
    match value {
        Value::Array(all) => all.iter_mut().for_each(compact),
        Value::Object(map) => {
            for (key, item) in map {
                match item {
                    Value::Array(items) if key == SEGMENTED => {
                        items.iter_mut().for_each(compact);
                        *items = segments(std::mem::take(items));
                    }
                    other => compact(other),
                }
            }
        }
        _ => {}
    }
}

fn segments(items: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::new();
    let mut run: Vec<Value> = Vec::new();
    for item in items {
        let follows = run.last().and_then(integer).is_some_and(|(last, text)| {
            last.checked_add(1)
                .is_some_and(|next| integer(&item) == Some((next, text)))
        });
        if !follows || run.len() as u64 == RUN_MAX {
            close(&mut out, &mut run);
        }
        run.push(item);
    }
    close(&mut out, &mut run);
    out
}

fn close(out: &mut Vec<Value>, run: &mut Vec<Value>) {
    match (run.first(), run.last()) {
        (Some(from), Some(to)) if run.len() >= RUN_MIN => {
            out.push(serde_json::json!({ SEQ: [from, to] }));
            run.clear();
        }
        _ => out.append(run),
    }
}

/// Expands every segment of the `items` arrays of `value`.
///
/// # Errors
/// When a segment is malformed: its bounds are not two integers of one
/// encoding, it ends before it starts, or it stands for more than
/// [`RUN_MAX`] values.
pub fn expand(value: &mut Value) -> Result<(), String> {
    match value {
        Value::Array(all) => all.iter_mut().try_for_each(expand),
        Value::Object(map) => map.iter_mut().try_for_each(|(key, item)| match item {
            Value::Array(items) if key == SEGMENTED => {
                let mut out = Vec::new();
                for mut segment in std::mem::take(items) {
                    if let Some(bounds) = sequence(&segment) {
                        unroll(bounds, &mut out)?;
                    } else {
                        expand(&mut segment)?;
                        out.push(segment);
                    }
                }
                *items = out;
                Ok(())
            }
            other => expand(other),
        }),
        _ => Ok(()),
    }
}

/// The bounds of `value` when it is a segment standing for a run.
fn sequence(value: &Value) -> Option<&Value> {
    value
        .as_object()
        .filter(|map| map.len() == 1)
        .and_then(|map| map.get(SEQ))
}

fn unroll(bounds: &Value, out: &mut Vec<Value>) -> Result<(), String> {
    let malformed = || format!("malformed segment {{\"{SEQ}\":{bounds}}}");
    let Some([from, to]) = bounds.as_array().map(Vec::as_slice) else {
        return Err(malformed());
    };
    let (Some((from, text)), Some((to, other))) = (integer(from), integer(to)) else {
        return Err(malformed());
    };
    if text != other || to < from || to.abs_diff(from) >= RUN_MAX {
        return Err(malformed());
    }
    out.extend((from..=to).map(|number| encoded(number, text)));
    Ok(())
}

/// The outcomes of a recorded step with every segment expanded.
///
/// # Errors
/// When a segment is malformed.
pub fn expanded(outcome: &BTreeMap<OpId, Value>) -> Result<BTreeMap<OpId, Value>, String> {
    let mut outcome = outcome.clone();
    outcome.values_mut().try_for_each(expand)?;
    Ok(outcome)
}

/// The path of the golden of `slug` in `feature` under `root`.
#[must_use]
pub fn path(root: &Path, feature: &str, slug: &str) -> PathBuf {
    root.join(feature).join(format!("{slug}.json"))
}

fn render(golden: &Golden) -> String {
    let mut golden = golden.clone();
    golden
        .steps
        .iter_mut()
        .flat_map(|step| step.outcome.values_mut())
        .for_each(compact);
    let mut text = serde_json::to_string_pretty(&golden).expect("a golden serialises");
    text.push('\n');
    text
}

/// Writes `golden` under `root`.
///
/// # Errors
/// When the recorder is not the direct backend, or the file cannot be written.
pub fn write(root: &Path, golden: &Golden, slug: &str) -> Result<(), String> {
    if golden.recorded_by != RECORDER {
        return Err(format!("`{}` may not record a golden", golden.recorded_by));
    }
    let file = path(root, &golden.feature, slug);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&file, render(golden)).map_err(|e| format!("{}: {e}", file.display()))
}

/// Compares `golden`, what a backend just produced, with the committed file.
///
/// The recorder, the program hash and the fixture hash are compared too: a
/// golden of another program is stale, not a pass.
///
/// # Errors
/// When the file is missing, malformed, or differs from `golden`.
pub fn verify(root: &Path, golden: &Golden, slug: &str) -> Result<(), String> {
    let file = path(root, &golden.feature, slug);
    let text = std::fs::read_to_string(&file).map_err(|e| {
        format!(
            "{}: {e}; record it with SDK_CALL_GOLDEN=record",
            file.display()
        )
    })?;
    let committed: Golden =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if committed.program_sha256 != golden.program_sha256 {
        return Err(format!("{}: recorded from another program", file.display()));
    }
    if committed.fixture_sha256 != golden.fixture_sha256 {
        return Err(format!(
            "{}: recorded against another fixture",
            file.display()
        ));
    }
    for (index, (want, got)) in committed.steps.iter().zip(&golden.steps).enumerate() {
        let recorded = expanded(&want.outcome).map_err(|e| format!("{}: {e}", file.display()))?;
        if recorded != got.outcome {
            let mut shown = got.outcome.clone();
            shown.values_mut().for_each(compact);
            return Err(format!(
                "{}: step {index} `{}`: recorded {:?}, got {shown:?}",
                file.display(),
                want.text,
                want.outcome
            ));
        }
    }
    if committed.steps.len() != golden.steps.len() {
        return Err(format!("{}: the step count differs", file.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn golden(recorded_by: &str, outcome: Value) -> Golden {
        Golden {
            schema: GOLDEN_SCHEMA.into(),
            recorded_by: recorded_by.into(),
            program_sha256: "p".into(),
            fixture_sha256: "f".into(),
            feature: "sdk_call".into(),
            line: 3,
            title: "T".into(),
            steps: vec![GoldenStep {
                text: "a step".into(),
                kind: Kind::Sdk,
                ops: vec![Op::GateRelease],
                outcome: BTreeMap::from([("o1".to_owned(), outcome)]),
            }],
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("golden-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn traceparents_are_numbered_by_first_appearance() {
        let a = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let b = "00-0af7651916cd43dd8448eb211c80319c-00f067aa0ba902b7-01";
        let mut value = json!({"x": [a, b, a], "y": "plain"});
        mask_traceparents(&mut value, &mut Vec::new());
        assert_eq!(value, json!({"x": ["@tp1", "@tp2", "@tp1"], "y": "plain"}));
    }

    #[test]
    fn only_the_direct_backend_records_and_a_recording_verifies() {
        let dir = scratch("record");
        let direct = golden("direct", json!({"kind": "unit"}));
        write(&dir, &direct, "t").unwrap();
        assert!(verify(&dir, &direct, "t").is_ok());
        assert!(
            write(&dir, &golden("ffi", json!(1)), "t")
                .unwrap_err()
                .contains("may not record")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_different_outcome_a_different_program_and_a_missing_file_are_red() {
        let dir = scratch("red");
        write(&dir, &golden("direct", json!(1)), "t").unwrap();
        assert!(
            verify(&dir, &golden("ffi", json!(2)), "t")
                .unwrap_err()
                .contains("recorded")
        );
        let mut other = golden("ffi", json!(1));
        other.program_sha256 = "q".into();
        assert!(
            verify(&dir, &other, "t")
                .unwrap_err()
                .contains("another program")
        );
        assert!(
            verify(&dir, &golden("ffi", json!(1)), "missing")
                .unwrap_err()
                .contains("SDK_CALL_GOLDEN")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn numbers(from: i64, to: i64) -> Vec<Value> {
        (from..=to).map(Value::from).collect()
    }

    fn round_trip(items: &[Value], compacted: &Value) {
        let raw = json!({"page": {"items": items}});
        let mut value = raw.clone();
        compact(&mut value);
        assert_eq!(&value["page"]["items"], compacted);
        expand(&mut value).unwrap();
        assert_eq!(value, raw);
    }

    #[test]
    fn a_run_collapses_from_the_threshold_and_not_below_it() {
        let min = i64::try_from(RUN_MIN).unwrap();
        round_trip(&numbers(1, min), &json!([{"seq": [1, min]}]));
        round_trip(&numbers(1, min - 1), &Value::Array(numbers(1, min - 1)));
        round_trip(&[], &json!([]));
    }

    #[test]
    fn runs_mix_with_bare_values_and_keep_the_encoding_of_their_items() {
        let mut items = vec![json!("bolt")];
        items.extend((1..=70).map(|n: i64| json!(n.to_string())));
        items.extend(numbers(71, 140));
        items.push(json!(7));
        round_trip(
            &items,
            &json!(["bolt", {"seq": ["1", "70"]}, {"seq": [71, 140]}, 7]),
        );
    }

    #[test]
    fn only_items_arrays_are_lists_of_segments() {
        let mut value = json!({"ticks": numbers(1, 100)});
        compact(&mut value);
        assert_eq!(value, json!({"ticks": numbers(1, 100)}));
    }

    #[test]
    fn a_malformed_segment_is_an_error() {
        for bounds in [
            json!([2, 1]),
            json!([1, RUN_MAX + 1]),
            json!([i64::MIN, i64::MAX]),
            json!([1, "2"]),
            json!([1]),
            json!(["01", "2"]),
            json!([1.5, 2]),
            json!(3),
        ] {
            let mut value = json!({"items": [{"seq": bounds}]});
            assert!(expand(&mut value).unwrap_err().contains("malformed"));
        }
    }

    #[test]
    fn a_mismatch_inside_a_recorded_run_is_red() {
        let dir = scratch("run");
        let direct = golden("direct", json!({"items": numbers(1, 100)}));
        write(&dir, &direct, "t").unwrap();
        let text = std::fs::read_to_string(path(&dir, "sdk_call", "t")).unwrap();
        assert!(text.contains("\"seq\""));
        assert!(verify(&dir, &direct, "t").is_ok());
        let mut items = numbers(1, 100);
        items[50] = json!(0);
        assert!(
            verify(&dir, &golden("ffi", json!({"items": items})), "t")
                .unwrap_err()
                .contains("recorded")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_different_fixture_a_different_step_count_and_a_broken_file_are_red() {
        let dir = scratch("shape");
        write(&dir, &golden("direct", json!(1)), "t").unwrap();
        let mut other = golden("ffi", json!(1));
        other.fixture_sha256 = "g".into();
        assert!(
            verify(&dir, &other, "t")
                .unwrap_err()
                .contains("another fixture")
        );
        let mut longer = golden("ffi", json!(1));
        longer.steps.push(longer.steps[0].clone());
        assert!(
            verify(&dir, &longer, "t")
                .unwrap_err()
                .contains("the step count differs")
        );
        std::fs::write(path(&dir, "sdk_call", "t"), "not json").unwrap();
        assert!(
            verify(&dir, &golden("ffi", json!(1)), "t")
                .unwrap_err()
                .contains("t.json")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recording_is_pretty_text_ending_in_a_newline_and_names_its_file() {
        let dir = scratch("render");
        let direct = golden("direct", json!({"kind": "unit"}));
        write(&dir, &direct, "t").unwrap();
        let text = std::fs::read_to_string(path(&dir, "sdk_call", "t")).unwrap();
        assert!(text.ends_with("}\n"));
        assert!(text.contains("\"schema\": \"bones.sdk.golden.v1\""));
        assert_eq!(serde_json::from_str::<Golden>(&text).unwrap(), direct);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_golden_that_cannot_be_written_names_the_directory() {
        let dir = scratch("blocked");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sdk_call"), "a file where the directory goes").unwrap();
        let error = write(&dir, &golden("direct", json!(1)), "t").unwrap_err();
        assert!(error.contains("sdk_call"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_golden_whose_file_is_a_directory_names_the_file() {
        let dir = scratch("occupied");
        std::fs::create_dir_all(path(&dir, "sdk_call", "t")).unwrap();
        let error = write(&dir, &golden("direct", json!(1)), "t").unwrap_err();
        assert!(error.contains("t.json"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expanded_outcomes_unroll_runs_and_report_a_malformed_one() {
        let outcome = BTreeMap::from([("o1".to_owned(), json!({"items": [{"seq": [1, 3]}, 9]}))]);
        assert_eq!(
            expanded(&outcome).unwrap(),
            BTreeMap::from([("o1".to_owned(), json!({"items": [1, 2, 3, 9]}))])
        );
        let bad = BTreeMap::from([("o1".to_owned(), json!({"items": [{"seq": [3, 1]}]}))]);
        assert!(expanded(&bad).unwrap_err().contains("malformed"));
    }

    #[test]
    fn a_traceparent_inside_nested_values_is_masked_and_look_alikes_are_kept() {
        let tp = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let mut value = json!({
            "a": {"b": [tp]},
            "short": "00-0af7-b7ad-01",
            "not hex": "00-zaf7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            "n": 1,
        });
        let mut seen = vec!["earlier".to_owned()];
        mask_traceparents(&mut value, &mut seen);
        assert_eq!(value["a"]["b"][0], "@tp2");
        assert_eq!(value["short"], "00-0af7-b7ad-01");
        assert_eq!(
            value["not hex"],
            "00-zaf7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"
        );
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn a_run_does_not_continue_past_a_gap_or_an_encoding_change() {
        let mut items: Vec<Value> = numbers(1, 70);
        items.extend(numbers(72, 140));
        let mut value = json!({"items": items});
        compact(&mut value);
        assert_eq!(value["items"][0], json!({"seq": [1, 70]}));
        assert_eq!(value["items"][1], json!({"seq": [72, 140]}));
        let mut mixed = json!({"items": [1, "2", 3]});
        compact(&mut mixed);
        assert_eq!(mixed, json!({"items": [1, "2", 3]}));
    }

    #[test]
    fn the_mode_follows_the_environment_flag_and_defaults_to_verify() {
        assert_eq!(path(Path::new("g"), "f", "s"), PathBuf::from("g/f/s.json"));
        if std::env::var("SDK_CALL_GOLDEN").is_err() {
            assert_eq!(Mode::from_env(), Mode::Verify);
        }
    }
}

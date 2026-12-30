// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The judgement of the union of the passes of one lane run, read from their
//! evidence.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{DIRECT, EVIDENCE_PREFIX, EVIDENCE_SUFFIX, coverage_lines, uncovered};
use crate::pump::Contract;

/// What a green union counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed {
    /// The passes of the evidence.
    pub passes: usize,
    /// The commands the foreign side answered, over every pass.
    pub reported: usize,
}

/// Why the union of the passes is red. Every field that is not empty is a
/// reason.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UnionRed {
    /// Evidence that is absent, unreadable or not evidence.
    pub evidence: Vec<String>,
    /// The files of the passes that started and never finished.
    pub unfinished: Vec<String>,
    /// What the passes, or the passes and the contract, disagree about.
    pub mixed: Vec<String>,
    /// The required exports that no pass called.
    pub exports: Vec<String>,
    /// The idioms that no pass exercised.
    pub idioms: Vec<String>,
    /// The owed guard factories that no pass ran a request through.
    pub guards: Vec<String>,
}

impl fmt::Display for UnionRed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut lines = Vec::new();
        for (what, reasons) in [
            ("the evidence is not usable", &self.evidence),
            ("passes started and never finished", &self.unfinished),
            ("the evidence mixes runs", &self.mixed),
        ] {
            if !reasons.is_empty() {
                lines.push(format!("{what}: {}", reasons.join("; ")));
            }
        }
        coverage_lines(&mut lines, &self.exports, &self.idioms, &self.guards);
        write!(f, "{}", lines.join("\n"))
    }
}

impl std::error::Error for UnionRed {}

/// What the passes read so far say together.
#[derive(Default)]
struct Union {
    lanes: BTreeSet<String>,
    packages: BTreeSet<String>,
    versions: BTreeSet<String>,
    dispatches: BTreeSet<String>,
    contracts: BTreeSet<String>,
    /// The subjects a native report answered, by evidence key.
    carried: BTreeSet<String>,
    reported: usize,
    guards: BTreeSet<String>,
}

/// One line of a pass's evidence.
#[derive(Deserialize)]
#[serde(untagged)]
enum Line {
    Marker(Marker),
    Command { export: String, reported: bool },
}

/// A line that opens or concludes the evidence of a pass.
#[derive(Deserialize)]
#[serde(tag = "record", rename_all = "lowercase")]
enum Marker {
    Started {
        contract_sha256: String,
    },
    Finished {
        lane: String,
        package: String,
        version: String,
        dispatch_sha256: String,
        contract_sha256: String,
        owed_guards: Vec<String>,
    },
}

enum Record {
    Started,
    Command,
    Finished,
}

impl Union {
    fn read(&mut self, file: &Path, red: &mut UnionRed) {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) => {
                red.evidence.push(format!("{name}: {error}"));
                return;
            }
        };
        let (mut started, mut finished) = (false, false);
        for (index, line) in text.lines().enumerate() {
            match self.record(line) {
                Some(Record::Started) => started = true,
                Some(Record::Finished) => finished = true,
                Some(Record::Command) => {}
                None => red
                    .evidence
                    .push(format!("{name}: line {} is no record", index + 1)),
            }
        }
        if !finished {
            red.unfinished.push(name.into_owned());
        } else if !started {
            red.evidence.push(format!("{name}: no started record"));
        }
    }

    /// Takes in what `line` says; none when it is no record of a pass.
    fn record(&mut self, line: &str) -> Option<Record> {
        match serde_json::from_str(line).ok()? {
            Line::Marker(Marker::Started { contract_sha256 }) => {
                self.contracts.insert(contract_sha256);
                Some(Record::Started)
            }
            Line::Marker(Marker::Finished {
                lane,
                package,
                version,
                dispatch_sha256,
                contract_sha256,
                owed_guards,
            }) => {
                self.lanes.insert(lane);
                self.packages.insert(package);
                self.versions.insert(version);
                self.dispatches.insert(dispatch_sha256);
                self.contracts.insert(contract_sha256);
                self.guards.extend(owed_guards);
                Some(Record::Finished)
            }
            Line::Command { export, reported } => {
                if reported {
                    self.carried.insert(export);
                    self.reported += 1;
                }
                Some(Record::Command)
            }
        }
    }

    /// The reasons the passes, taken together, are red against `contract`.
    fn judge(&mut self, contract: &Contract, red: &mut UnionRed) {
        self.contracts.insert(contract.digest());
        for (what, values) in [
            ("lane", &self.lanes),
            ("package", &self.packages),
            ("package version", &self.versions),
            ("dispatch digest", &self.dispatches),
            ("contract digest", &self.contracts),
        ] {
            if values.len() > 1 {
                let values: Vec<&str> = values.iter().map(String::as_str).collect();
                red.mixed.push(format!("{what}: {}", values.join(", ")));
            }
        }
        // The direct lane sends no command and is asked for no coverage.
        if self.lanes.len() == 1 && self.lanes.contains(DIRECT) {
            return;
        }
        let missing = uncovered(
            &self.carried,
            &contract.required(),
            &contract.owed_idioms(),
            &self.guards,
        );
        red.exports = missing.exports;
        red.idioms = missing.idioms;
        red.guards = missing.guards;
    }
}

/// The evidence files of `directory`, in name order.
fn pass_files(directory: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with(EVIDENCE_PREFIX) && name.ends_with(EVIDENCE_SUFFIX) {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Judges the union of the passes whose evidence `directory` holds against
/// `contract`, the contract of the whole run: every required export, owed idiom
/// and owed guard factory answered by some pass. Each pass's own commands and
/// scenarios, and its scenarios' verdict, are judged by the pass itself.
///
/// # Errors
/// [`UnionRed`]: no evidence, a pass that started and never finished, passes of
/// different lanes, packages, versions, dispatches or contracts, or something
/// owed that no pass covered.
pub fn close(directory: &Path, contract: &Contract) -> Result<Closed, Box<UnionRed>> {
    let mut red = UnionRed::default();
    let mut union = Union::default();
    let mut passes = 0;
    match pass_files(directory) {
        Err(error) => red
            .evidence
            .push(format!("{} cannot be read: {error}", directory.display())),
        Ok(files) if files.is_empty() => red
            .evidence
            .push(format!("{} holds no pass", directory.display())),
        Ok(files) => {
            passes = files.len();
            for file in files {
                union.read(&file, &mut red);
            }
            union.judge(contract, &mut red);
        }
    }
    if red == UnionRed::default() {
        Ok(Closed {
            passes,
            reported: union.reported,
        })
    } else {
        Err(Box::new(red))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::census::{Census, Pass, Provenance, Subject, owed_idioms};
    use crate::pump::Shape;

    fn contract() -> Contract {
        Contract::new([("a__get", Shape::Await), ("a__list", Shape::List)])
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("union-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn kotlin() -> Provenance {
        Provenance {
            lane: "kotlin".into(),
            package: "pkg".into(),
            version: "1.0.0".into(),
            runtime: "jvm 21".into(),
            dispatch_sha256: "ab12".into(),
        }
    }

    /// A concluded pass of `directory` that carried `exports` and `idioms`.
    fn pass(
        directory: &Path,
        provenance: Provenance,
        digest: &str,
        exports: &[&str],
        idioms: &[&'static str],
    ) {
        let census = Census::default();
        census.set_provenance(provenance);
        for export in exports {
            let subject = Subject::Export((*export).to_owned());
            census.record("a step", "kotlin", subject).report();
        }
        for &idiom in idioms {
            let subject = Subject::Idiom(idiom);
            census.record("a step", "kotlin", subject).report();
        }
        census
            .finish_partial(&Pass::start(directory, digest))
            .expect("the pass is green");
    }

    fn whole(directory: &Path, provenance: Provenance, digest: &str) {
        let idioms = owed_idioms(false);
        pass(
            directory,
            provenance,
            digest,
            &["a__get", "a__list"],
            &idioms,
        );
    }

    fn red(directory: &Path) -> Box<UnionRed> {
        close(directory, &contract()).expect_err("red")
    }

    #[test]
    fn passes_that_together_cover_the_contract_close_green() {
        let dir = scratch("green");
        let digest = contract().digest();
        let idioms = owed_idioms(false);
        let (first, second) = idioms.split_at(3);
        pass(&dir, kotlin(), &digest, &["a__get"], first);
        pass(&dir, kotlin(), &digest, &["a__list"], second);
        std::fs::write(dir.join("unrelated.txt"), "x").expect("file");
        assert_eq!(
            close(&dir, &contract()).expect("green"),
            Closed {
                passes: 2,
                reported: idioms.len() + 2
            }
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_batch_export_no_pass_read_is_red_for_the_batch_idiom() {
        let dir = scratch("batch");
        let contract = Contract::new([("a__get", Shape::Await), ("a__batch", Shape::Batch)]);
        let mut carried = contract.owed_idioms();
        carried.retain(|&idiom| idiom != "batch");
        pass(&dir, kotlin(), &contract.digest(), &["a__get"], &carried);
        let found = close(&dir, &contract).expect_err("red");
        assert_eq!(found.exports, ["a__batch"]);
        assert_eq!(found.idioms, ["batch"]);
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn no_evidence_is_red() {
        let dir = scratch("empty");
        assert!(red(&dir).evidence[0].contains("holds no pass"));
        std::fs::remove_dir_all(&dir).expect("cleaned");
        let shown = red(&dir).to_string();
        assert!(shown.contains("the evidence is not usable"), "{shown}");
        assert!(shown.contains("cannot be read"), "{shown}");
    }

    #[test]
    fn a_pass_that_started_and_never_finished_is_red() {
        let dir = scratch("unfinished");
        let digest = contract().digest();
        whole(&dir, kotlin(), &digest);
        let started = Pass::start(&dir, &digest);
        let found = red(&dir);
        let name = started.path().file_name().expect("name").to_string_lossy();
        assert_eq!(found.unfinished, [name.into_owned()]);
        assert!(found.evidence.is_empty() && found.mixed.is_empty());
        assert!(found.to_string().contains("never finished"));
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn passes_of_different_builds_are_red() {
        let digest = contract().digest();
        let cases = [
            (
                "lane",
                Provenance {
                    lane: "swift".into(),
                    ..kotlin()
                },
            ),
            (
                "package",
                Provenance {
                    package: "other".into(),
                    ..kotlin()
                },
            ),
            (
                "package version",
                Provenance {
                    version: "2.0.0".into(),
                    ..kotlin()
                },
            ),
            (
                "dispatch digest",
                Provenance {
                    dispatch_sha256: "ff00".into(),
                    ..kotlin()
                },
            ),
        ];
        for (what, other) in cases {
            let dir = scratch("mixed");
            whole(&dir, kotlin(), &digest);
            whole(&dir, other, &digest);
            let found = red(&dir);
            assert_eq!(found.mixed.len(), 1, "{found}");
            assert!(found.mixed[0].starts_with(&format!("{what}: ")), "{found}");
            std::fs::remove_dir_all(&dir).expect("cleaned");
        }
    }

    #[test]
    fn a_pass_held_to_another_contract_is_red() {
        let dir = scratch("contract");
        whole(&dir, kotlin(), "stale");
        let found = red(&dir);
        assert!(found.mixed[0].starts_with("contract digest: "), "{found}");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn what_no_pass_covered_is_red_and_an_unanswered_command_covers_nothing() {
        let dir = scratch("uncovered");
        let census = Census::default();
        census.set_provenance(kotlin());
        census.owe_guards(["requireAuth".to_owned()]);
        let _lost = census.record("a step", "kotlin", Subject::Export("a__list".into()));
        census
            .record("a step", "kotlin", Subject::Export("a__get".into()))
            .report();
        let _ = census.finish_partial(&Pass::start(&dir, &contract().digest()));
        let found = red(&dir);
        assert_eq!(found.exports, ["a__list"]);
        assert_eq!(found.idioms.len(), contract().owed_idioms().len());
        assert_eq!(found.guards, ["requireAuth"]);
        assert!(found.to_string().contains("guard factories"));
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_direct_lane_is_asked_for_no_coverage() {
        let dir = scratch("direct");
        let direct = Provenance {
            lane: DIRECT.into(),
            ..Provenance::default()
        };
        pass(&dir, direct, &contract().digest(), &[], &[]);
        close(&dir, &contract()).expect("green");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_file_that_is_not_evidence_is_red() {
        let lines = [
            "not json",
            "{\"record\":\"other\"}",
            "{\"record\":1}",
            "{\"reported\":true}",
            "{\"export\":\"a__get\"}",
            "{\"record\":\"finished\"}",
        ];
        for line in lines {
            let dir = scratch("garbled");
            whole(&dir, kotlin(), &contract().digest());
            let file = dir.join(format!("{EVIDENCE_PREFIX}x{EVIDENCE_SUFFIX}"));
            std::fs::write(file, line).expect("file");
            let found = red(&dir);
            assert!(found.evidence[0].contains("line 1 is no record"), "{found}");
            std::fs::remove_dir_all(&dir).expect("cleaned");
        }
    }

    #[test]
    fn a_finished_pass_with_no_started_record_and_an_unreadable_one_are_red() {
        let dir = scratch("headless");
        whole(&dir, kotlin(), &contract().digest());
        let file = pass_files(&dir).expect("files").remove(0);
        let text = std::fs::read_to_string(&file).expect("text");
        let headless = text.split_once('\n').expect("lines").1;
        std::fs::write(&file, headless).expect("file");
        assert!(red(&dir).evidence[0].ends_with("no started record"));
        let unreadable = dir.join(format!("{EVIDENCE_PREFIX}y{EVIDENCE_SUFFIX}"));
        std::fs::create_dir_all(unreadable).expect("dir");
        assert_eq!(red(&dir).evidence.len(), 2);
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_digest_of_a_contract_ignores_declaration_order_and_sees_what_executes() {
        let reordered = Contract::new([("a__list", Shape::List), ("a__get", Shape::Await)]);
        assert_eq!(contract().digest(), reordered.digest());
        let executing = contract().executing(["run"]).expect("surfaces");
        assert_ne!(contract().digest(), executing.digest());
    }
}

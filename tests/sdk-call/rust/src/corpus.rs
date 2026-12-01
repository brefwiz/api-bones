// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The corpus the lane runs: every feature of the contract's directory that a
//! Rust lane carries, compiled by the testkit's table into one program per
//! feature.
//!
//! The canaries are in no feature file: the testkit cuts one from a scenario
//! of the contract per form of expectation, and ends it with an expectation
//! that is wrong. The corpus holds them beside the contract's scenarios.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use api_bones_sdk_testkit::canary::{self, SOURCE};
use api_bones_sdk_testkit::compile::{compile_feature, parse_feature, ts_only, validate};
use api_bones_sdk_testkit::program::ScenarioProgram;
use gherkin::{Feature, GherkinEnv};

/// One scenario of the corpus.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The feature file's stem.
    pub feature: String,
    /// The hash of the program of the whole feature.
    pub program_sha256: Arc<str>,
    /// The compiled scenario; a canary ends with a wrong expectation.
    pub program: ScenarioProgram,
    /// The step texts as written, in order.
    pub authored: Vec<String>,
    /// The tags of the feature, the rule and the scenario, without their `@`.
    pub tags: Vec<String>,
    /// Whether this is a canary, whose last operation must go red by assertion.
    pub canary: bool,
}

/// The paths in `directory`, in name order; an unreadable entry is an error.
fn children(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = std::fs::read_dir(directory)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<std::io::Result<Vec<_>>>()
        })
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    paths.sort();
    Ok(paths)
}

/// Whether `path` is named as a feature, in whatever case.
fn named_as_feature(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("feature"))
}

/// A feature at any depth below `directory`.
fn feature_below(directory: &Path) -> Result<Option<PathBuf>, String> {
    for path in children(directory)? {
        if path.is_dir() {
            if let Some(found) = feature_below(&path)? {
                return Ok(Some(found));
            }
        } else if named_as_feature(&path) {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The features of `directory`. One the corpus would pass over, in a
/// subdirectory or with an extension in another case, is an error.
fn feature_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for path in children(directory)? {
        if path.is_dir() {
            if let Some(nested) = feature_below(&path)? {
                return Err(format!(
                    "{}: a feature in a subdirectory is not carried",
                    nested.display()
                ));
            }
        } else if named_as_feature(&path) {
            if path.extension().is_none_or(|ext| ext != "feature") {
                return Err(format!(
                    "{}: a feature's extension is spelled `.feature`",
                    path.display()
                ));
            }
            files.push(path);
        }
    }
    Ok(files)
}

/// The compiled scenarios of a directory of features.
#[derive(Debug, Default)]
pub struct Corpus {
    entries: BTreeMap<(String, usize), Entry>,
    programs: BTreeMap<String, Arc<str>>,
}

impl Corpus {
    /// Compiles every feature of `directory` the Rust lane carries, and the
    /// canaries of the contract when the directory holds it.
    ///
    /// # Errors
    /// When the directory cannot be read, a feature sits in a subdirectory or
    /// spells its extension in another case, a feature is not Gherkin or holds
    /// what the compiler does not carry, a step matches no row of the table or
    /// several, the validator finds the program unsound, or the contract
    /// lacks what a canary is cut from.
    pub fn load(directory: &Path) -> Result<Self, String> {
        let mut corpus = Self::default();
        for path in feature_files(directory)? {
            let text = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let parsed = Feature::parse(&text, GherkinEnv::default())
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if ts_only(&text).map_err(|error| format!("{}: {error}", path.display()))? {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| format!("{}: has no name", path.display()))?;
            corpus.add(stem, &text)?;
            corpus.reconcile(stem, &parsed)?;
        }
        Ok(corpus)
    }

    fn add(&mut self, stem: &str, text: &str) -> Result<(), String> {
        let compiled = compile_feature(stem, text).map_err(|error| format!("{stem}: {error}"))?;
        let problems = validate(&compiled);
        if !problems.is_empty() {
            return Err(format!("{stem}: {}", problems.join("; ")));
        }
        let written = parse_feature(text)
            .into_iter()
            .map(|written| written.steps.into_iter().map(|(_, step)| step).collect());
        let sha = compiled.program.sha256();
        self.insert(stem, &sha, written.zip(compiled.program.scenarios), false);
        if stem == SOURCE {
            self.add_canaries(text)?;
        }
        Ok(())
    }

    /// Holds the programs of `stem` to what a Gherkin parser reads in it, the
    /// same scenarios with the same steps, and gives each its tags.
    fn reconcile(&mut self, stem: &str, parsed: &Feature) -> Result<(), String> {
        let plain = parsed.scenarios.iter().map(|scenario| (None, scenario));
        let ruled = parsed.rules.iter().flat_map(|rule| {
            rule.scenarios
                .iter()
                .map(move |scenario| (Some(rule), scenario))
        });
        let mut count = 0;
        for (rule, scenario) in plain.chain(ruled) {
            count += 1;
            let line = scenario.position.line;
            let at = || format!("{stem}: `{}` (line {line})", scenario.name);
            let entry = self
                .entries
                .get_mut(&(stem.to_owned(), line))
                .ok_or_else(|| format!("{} is in no program of the corpus", at()))?;
            let written = parsed
                .background
                .iter()
                .chain(rule.and_then(|rule| rule.background.as_ref()))
                .flat_map(|background| &background.steps)
                .chain(&scenario.steps)
                .map(|step| &step.value);
            if !written.eq(&entry.authored) {
                return Err(format!("{} has steps the corpus did not compile", at()));
            }
            entry.tags = parsed
                .tags
                .iter()
                .chain(rule.into_iter().flat_map(|rule| &rule.tags))
                .chain(&scenario.tags)
                .cloned()
                .collect();
        }
        let compiled = self
            .entries
            .keys()
            .filter(|(feature, _)| feature == stem)
            .count();
        if compiled != count {
            return Err(format!(
                "{stem}: {compiled} scenarios compiled, the feature holds {count}"
            ));
        }
        Ok(())
    }

    /// Adds the canaries cut from `source`. The validator judges a whole
    /// feature of the contract, so it does not judge them.
    fn add_canaries(&mut self, source: &str) -> Result<(), String> {
        let compiled =
            canary::compile(source).map_err(|error| format!("{}: {error}", canary::FEATURE))?;
        let sha = compiled.program.sha256();
        let scenarios = compiled.program.scenarios.into_iter().map(|program| {
            let steps = program.steps.iter().map(|step| step.text.clone()).collect();
            (steps, program)
        });
        self.insert(canary::FEATURE, &sha, scenarios, true);
        Ok(())
    }

    /// Adds the scenarios of one program, each with its step texts.
    fn insert(
        &mut self,
        feature: &str,
        sha256: &str,
        scenarios: impl Iterator<Item = (Vec<String>, ScenarioProgram)>,
        canary: bool,
    ) {
        let sha: Arc<str> = sha256.into();
        for (authored, program) in scenarios {
            self.entries.insert(
                (feature.to_owned(), program.line),
                Entry {
                    feature: feature.to_owned(),
                    program_sha256: Arc::clone(&sha),
                    program,
                    authored,
                    tags: Vec::new(),
                    canary,
                },
            );
        }
        self.programs.insert(feature.to_owned(), sha);
    }

    /// The scenario of `feature` whose `Scenario:` keyword is on `line`.
    #[must_use]
    pub fn find(&self, feature: &str, line: usize) -> Option<&Entry> {
        self.entries.get(&(feature.to_owned(), line))
    }

    /// Every scenario, by feature and line.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }

    /// The hash of every program of the corpus, as one: the features' hashes in
    /// name order.
    #[must_use]
    pub fn program_sha256(&self) -> String {
        let joined: String = self
            .programs
            .iter()
            .map(|(stem, sha)| format!("{stem}:{sha}\n"))
            .collect();
        api_bones_sdk_testkit::program::sha256_hex(joined.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_contract_compiles_with_a_canary_for_every_form() {
        let corpus = Corpus::load(Path::new(&format!(
            "{}/../features",
            env!("CARGO_MANIFEST_DIR")
        )))
        .unwrap();
        let canaries: Vec<_> = corpus.entries().filter(|entry| entry.canary).collect();
        assert_eq!(canaries.len(), canary::ALL.len());
        assert!(
            canaries
                .iter()
                .all(|entry| entry.feature == canary::FEATURE)
        );
        assert!(corpus.entries().all(|entry| {
            entry
                .program
                .steps
                .iter()
                .map(|step| &step.text)
                .eq(&entry.authored)
        }));
        assert!(corpus.find(SOURCE, 1).is_none());
        assert_eq!(corpus.program_sha256().len(), 64);
    }

    #[test]
    fn what_the_compiler_and_the_parser_read_differently_fails() {
        let compiled = |authored: &[&str], line: usize| {
            let mut corpus = Corpus::default();
            let program = ScenarioProgram {
                slug: "s".into(),
                title: "S".into(),
                line,
                steps: Vec::new(),
            };
            let authored = authored.iter().map(|step| (*step).to_owned()).collect();
            corpus.insert("f", "sha", std::iter::once((authored, program)), false);
            corpus
        };
        let parsed = Feature::parse(
            "@a\nFeature: F\n  @b\n  Scenario: S\n    Given x\n",
            GherkinEnv::default(),
        )
        .unwrap();
        let mut held = compiled(&["x"], 4);
        assert_eq!(held.reconcile("f", &parsed), Ok(()));
        assert_eq!(held.find("f", 4).unwrap().tags, ["a", "b"]);
        assert!(compiled(&["y"], 4).reconcile("f", &parsed).is_err());
        assert!(compiled(&["x"], 9).reconcile("f", &parsed).is_err());
        assert!(Corpus::default().reconcile("f", &parsed).is_err());
    }

    /// What loading a directory that holds only `file`, of `text`, says.
    fn refusal_of(name: &str, file: &str, text: &str) -> String {
        let directory = crate::scratch(name);
        let path = directory.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let refused = Corpus::load(&directory).unwrap_err();
        std::fs::remove_dir_all(directory).unwrap();
        refused
    }

    #[test]
    fn a_file_that_is_not_gherkin_is_refused() {
        let refused = refusal_of("not-gherkin", "bad.feature", "not gherkin\n");
        assert!(refused.contains("bad.feature"), "{refused}");
    }

    #[test]
    fn a_feature_in_a_subdirectory_is_refused() {
        for (name, file) in [
            ("nested", "a/nested.feature"),
            ("nested-deep", "a/b/Nested.FEATURE"),
        ] {
            let refused = refusal_of(name, file, "Feature: F\n");
            assert!(refused.contains("subdirectory"), "{refused}");
        }
    }

    #[test]
    fn a_feature_with_an_extension_in_another_case_is_refused() {
        for (name, file) in [("title-case", "a.Feature"), ("upper-case", "b.FEATURE")] {
            let refused = refusal_of(name, file, "Feature: F\n");
            assert!(refused.contains("spelled `.feature`"), "{refused}");
        }
    }
}

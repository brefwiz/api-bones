// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The corpus the lane runs: every feature of the contract's directory that a
//! Rust lane carries, compiled by the testkit's table into one program per
//! feature.
//!
//! The canaries are in no feature file: the testkit cuts one from a scenario
//! of the contract per form of expectation, and ends it with an expectation
//! that is wrong. The corpus holds them beside the contract's scenarios.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use api_bones_sdk_testkit::canary::{self, SOURCE};
pub use api_bones_sdk_testkit::compile::LITERAL_STEP_FEATURES;
use api_bones_sdk_testkit::compile::{
    compile_feature, parse_feature, refuse_tags, scope, validate_feature,
};
use api_bones_sdk_testkit::program::ScenarioProgram;
use api_bones_sdk_testkit::pump::surfaces_of_contracts;
use gherkin::{Feature, GherkinEnv};

/// The target whose lane, the direct one, records the goldens.
const RECORDING_TARGET: &str = "rust";

/// The text of `SPEC.md` and of every `docs/sdkspec-*.members.toml`: what a
/// feature's language scope is read from.
fn scope_sources() -> Result<(String, Vec<String>), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let read = |path: PathBuf| {
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let spec_md = read(root.join("SPEC.md"))?;
    let mut members = Vec::new();
    for path in children(&root.join("docs"))? {
        let named = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if named.starts_with("sdkspec-") && named.ends_with(".members.toml") {
            members.push(read(path)?);
        }
    }
    Ok((spec_md, members))
}

/// The feature files of `directory` whose scope holds `target`, in name
/// order.
///
/// # Errors
/// When a feature cannot be read, carries a language or skip tag, or has no
/// owner in `SPEC.md`.
pub fn features_in_scope(directory: &Path, target: &str) -> Result<Vec<PathBuf>, String> {
    let (spec_md, members) = scope_sources()?;
    let members: Vec<&str> = members.iter().map(String::as_str).collect();
    let mut held = Vec::new();
    for path in feature_files(directory)? {
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        refuse_tags(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let targets = scope(
            &format!("tests/sdk-call/features/{name}"),
            &spec_md,
            &members,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        if targets.contains(target) {
            held.push(path);
        }
    }
    Ok(held)
}

/// The surfaces of `SPEC.md` whose contract is a feature of `directory` that
/// the lane of `target` carries: the surfaces whose exports the lane executes.
/// A feature of literal steps runs in the language's own suite, never through
/// a lane, so its surface is not one the lane executes.
///
/// # Errors
/// See [`features_in_scope`]; and a feature no surface of `SPEC.md` owns.
pub fn surfaces_in_scope(directory: &Path, target: &str) -> Result<BTreeSet<String>, String> {
    let contracts: Vec<String> = features_in_scope(directory, target)?
        .iter()
        .filter(|path| {
            let stem = path.file_stem().and_then(|stem| stem.to_str());
            !stem.is_some_and(|stem| LITERAL_STEP_FEATURES.contains(&stem))
        })
        .map(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            format!("tests/sdk-call/features/{}", name.unwrap_or(""))
        })
        .collect();
    let (spec_md, _) = scope_sources()?;
    surfaces_of_contracts(&spec_md, &contracts)
}

/// The step texts of each scenario `scenario` stands for: its own for a plain
/// scenario, and for an outline one list per row of its examples, each
/// `<column>` replaced by the cell of the row.
fn expansions(written: &[&str], scenario: &gherkin::Scenario) -> Vec<Vec<String>> {
    if scenario.examples.is_empty() {
        return vec![written.iter().map(|step| (*step).to_owned()).collect()];
    }
    scenario
        .examples
        .iter()
        .filter_map(|examples| examples.table.as_ref())
        .flat_map(|table| {
            let header = table.rows.first();
            table.rows.iter().skip(1).map(move |row| {
                written
                    .iter()
                    .map(|step| {
                        header
                            .into_iter()
                            .flatten()
                            .zip(row)
                            .fold((*step).to_owned(), |text, (name, cell)| {
                                text.replace(&format!("<{name}>"), cell)
                            })
                    })
                    .collect()
            })
        })
        .collect()
}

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
    entries: BTreeMap<(String, usize, usize), Entry>,
    programs: BTreeMap<String, Arc<str>>,
    recorded: BTreeSet<String>,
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
    pub fn load(directory: &Path, target: &str) -> Result<Self, String> {
        let (spec_md, members) = scope_sources()?;
        let members: Vec<&str> = members.iter().map(String::as_str).collect();
        let mut corpus = Self::default();
        for path in feature_files(directory)? {
            let text = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let parsed = Feature::parse(&text, GherkinEnv::default())
                .map_err(|error| format!("{}: {error}", path.display()))?;
            refuse_tags(&text).map_err(|error| format!("{}: {error}", path.display()))?;
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| format!("{}: has no name", path.display()))?;
            let contract = format!("tests/sdk-call/features/{stem}.feature");
            let targets = scope(&contract, &spec_md, &members)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if !targets.contains(target) {
                continue;
            }
            if LITERAL_STEP_FEATURES.contains(&stem) {
                continue;
            }
            if targets.contains(RECORDING_TARGET) {
                corpus.recorded.insert(stem.to_owned());
            }
            corpus.add(stem, &text)?;
            corpus.reconcile(stem, &parsed)?;
        }
        Ok(corpus)
    }

    fn add(&mut self, stem: &str, text: &str) -> Result<(), String> {
        let compiled = compile_feature(stem, text).map_err(|error| format!("{stem}: {error}"))?;
        let problems = validate_feature(&compiled);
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
            let line = scenario.position.line;
            let at = || format!("{stem}: `{}` (line {line})", scenario.name);
            let mut held: Vec<&mut Entry> = self
                .entries
                .range_mut((stem.to_owned(), line, 0)..(stem.to_owned(), line + 1, 0))
                .map(|(_, entry)| entry)
                .collect();
            if held.is_empty() {
                return Err(format!("{} is in no program of the corpus", at()));
            }
            let written: Vec<&str> = parsed
                .background
                .iter()
                .chain(rule.and_then(|rule| rule.background.as_ref()))
                .flat_map(|background| &background.steps)
                .chain(&scenario.steps)
                .map(|step| step.value.as_str())
                .collect();
            let expansions = expansions(&written, scenario);
            if held.len() != expansions.len() {
                return Err(format!("{} has steps the corpus did not compile", at()));
            }
            count += held.len();
            let tags: Vec<String> = parsed
                .tags
                .iter()
                .chain(rule.into_iter().flat_map(|rule| &rule.tags))
                .chain(&scenario.tags)
                .cloned()
                .collect();
            for (entry, steps) in held.iter_mut().zip(expansions) {
                if !steps.iter().eq(&entry.authored) {
                    return Err(format!("{} has steps the corpus did not compile", at()));
                }
                entry.tags.clone_from(&tags);
            }
        }
        let compiled = self
            .entries
            .keys()
            .filter(|(feature, _, _)| feature == stem)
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
            let row = self
                .entries
                .range(
                    (feature.to_owned(), program.line, 0)
                        ..(feature.to_owned(), program.line + 1, 0),
                )
                .count();
            self.entries.insert(
                (feature.to_owned(), program.line, row),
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

    /// The scenario of `feature` whose `Scenario:` keyword is on `line`; of a
    /// `Scenario Outline:`, the scenario of its first row.
    #[must_use]
    pub fn find(&self, feature: &str, line: usize) -> Option<&Entry> {
        self.entries.get(&(feature.to_owned(), line, 0))
    }

    /// Whether the Rust core records a golden for each scenario of `feature`.
    /// A feature whose scope holds no Rust target, such as the lazy loading of
    /// the TypeScript catalogs, has nothing to be held to: its expectations are
    /// judged by the lane that carries it.
    #[must_use]
    pub fn has_golden(&self, feature: &str) -> bool {
        self.recorded.contains(feature)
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
    fn a_feature_no_rust_target_carries_has_no_golden() {
        let features = Path::new(&format!("{}/../features", env!("CARGO_MANIFEST_DIR"))).to_owned();
        let typescript = Corpus::load(&features, "typescript").unwrap();
        assert!(typescript.has_golden("sdk_call"));
        assert!(!typescript.has_golden("sdk_error_catalogs_loading"));
        assert!(
            typescript
                .entries()
                .any(|entry| entry.feature == "sdk_error_catalogs_loading")
        );
        let rust = Corpus::load(&features, "rust").unwrap();
        assert!(rust.has_golden("sdk_error_catalogs"));
        assert!(
            rust.entries()
                .all(|entry| entry.feature != "sdk_error_catalogs_loading")
        );
    }

    #[test]
    fn the_whole_contract_compiles_with_a_canary_for_every_form() {
        let corpus = Corpus::load(
            Path::new(&format!("{}/../features", env!("CARGO_MANIFEST_DIR"))),
            "rust",
        )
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
    fn a_feature_is_added_though_it_leaves_rows_of_the_table_unused() {
        let path = format!(
            "{}/../features/sdk_call.feature",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(path).unwrap();
        let mut corpus = Corpus::default();
        assert_eq!(corpus.add("sdk_call", &text), Ok(()));
        assert!(corpus.entries().any(|entry| !entry.canary));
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

    #[test]
    fn an_outline_is_one_scenario_per_row_of_its_examples() {
        let parsed = Feature::parse(
            "Feature: F\n  @a\n  Scenario Outline: S\n    Given x \"<v>\"\n\n    Examples:\n      | v |\n      | 1 |\n      | 2 |\n",
            GherkinEnv::default(),
        )
        .unwrap();
        let compiled = |rows: &[&str]| {
            let mut corpus = Corpus::default();
            let scenarios = rows.iter().map(|row| {
                let program = ScenarioProgram {
                    slug: format!("s-{row}"),
                    title: format!("S [{row}]"),
                    line: 3,
                    steps: Vec::new(),
                };
                (vec![format!("x \"{row}\"")], program)
            });
            corpus.insert("f", "sha", scenarios, false);
            corpus
        };
        let mut held = compiled(&["1", "2"]);
        assert_eq!(held.reconcile("f", &parsed), Ok(()));
        assert_eq!(held.entries().count(), 2);
        assert!(held.entries().all(|entry| entry.tags == ["a"]));
        assert!(compiled(&["1"]).reconcile("f", &parsed).is_err());
        assert!(compiled(&["1", "3"]).reconcile("f", &parsed).is_err());
    }

    /// What loading a directory that holds only `file`, of `text`, says.
    fn refusal_of(name: &str, file: &str, text: &str) -> String {
        let directory = crate::scratch(name);
        let path = directory.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let refused = Corpus::load(&directory, "rust").unwrap_err();
        std::fs::remove_dir_all(directory).unwrap();
        refused
    }

    #[test]
    fn a_file_that_is_not_gherkin_is_refused() {
        let refused = refusal_of("not-gherkin", "bad.feature", "not gherkin\n");
        assert!(refused.contains("bad.feature"), "{refused}");
    }

    #[test]
    fn a_language_tag_is_refused() {
        let refused = refusal_of("language-tag", "t.feature", "@ts-sdk-only\nFeature: F\n");
        assert!(
            refused.contains("@ts-sdk-only is not a selector"),
            "{refused}"
        );
    }

    #[test]
    fn the_rust_lane_holds_the_features_whose_scope_names_rust() {
        let directory = PathBuf::from(format!("{}/../features", env!("CARGO_MANIFEST_DIR")));
        let held: Vec<String> = features_in_scope(&directory, "rust")
            .unwrap()
            .iter()
            .filter_map(|path| path.file_stem()?.to_str().map(str::to_owned))
            .collect();
        assert!(held.contains(&"sdk_call".to_owned()), "{held:?}");
        assert!(!held.contains(&"sdk_object_hold".to_owned()), "{held:?}");
        assert!(!held.contains(&"sdk_object_release".to_owned()), "{held:?}");
    }

    #[test]
    fn the_kotlin_lane_holds_no_credential_object_feature() {
        let directory = PathBuf::from(format!("{}/../features", env!("CARGO_MANIFEST_DIR")));
        let holds = |target| {
            features_in_scope(&directory, target)
                .unwrap()
                .iter()
                .any(|path| path.file_stem() == Some("sdk_object_credential".as_ref()))
        };
        assert!(holds("rust"));
        assert!(holds("typescript"));
        assert!(!holds("kotlin"));
    }

    #[test]
    fn the_client_module_feature_runs_in_the_rust_and_typescript_lanes_alone() {
        let directory = PathBuf::from(format!("{}/../features", env!("CARGO_MANIFEST_DIR")));
        let holds = |target| {
            features_in_scope(&directory, target)
                .unwrap()
                .iter()
                .any(|path| path.file_stem() == Some("sdk_client_module".as_ref()))
        };
        for target in ["rust", "typescript"] {
            assert!(holds(target), "{target}");
        }
        for target in ["kotlin", "swift", "dart", "python", "go"] {
            assert!(!holds(target), "{target}");
        }
    }

    #[test]
    fn the_host_interface_features_run_in_the_lanes_whose_callers_can_pose_them() {
        let directory = PathBuf::from(format!("{}/../features", env!("CARGO_MANIFEST_DIR")));
        let holds = |target, feature: &str| {
            features_in_scope(&directory, target)
                .unwrap()
                .iter()
                .any(|path| path.file_stem() == Some(feature.as_ref()))
        };
        assert!(holds("rust", "sdk_host_interface"));
        assert!(holds("typescript", "sdk_host_interface"));
        assert!(holds("typescript", "sdk_host_interface_fault"));
        assert!(!holds("rust", "sdk_host_interface_fault"));
        for target in ["kotlin", "swift", "dart", "python", "go"] {
            assert!(!holds(target, "sdk_host_interface"), "{target}");
            assert!(!holds(target, "sdk_host_interface_fault"), "{target}");
        }
    }

    #[test]
    fn an_unknown_client_identity_member_is_posed_by_the_typescript_lane_alone() {
        let directory = PathBuf::from(format!("{}/../features", env!("CARGO_MANIFEST_DIR")));
        let holds = |target| {
            features_in_scope(&directory, target)
                .unwrap()
                .iter()
                .any(|path| path.file_stem() == Some("sdk_client_identity_fault".as_ref()))
        };
        assert!(holds("typescript"));
        for target in ["rust", "kotlin", "swift", "dart", "python", "go"] {
            assert!(!holds(target), "{target}");
        }
    }

    #[test]
    fn the_surfaces_in_scope_are_those_of_the_features_the_target_carries() {
        let directory = PathBuf::from(format!("{}/../features", env!("CARGO_MANIFEST_DIR")));
        let surfaces = surfaces_in_scope(&directory, "kotlin").unwrap();
        assert!(surfaces.contains("sdk-call"), "{surfaces:?}");
        assert!(!surfaces.contains("sdk-browser-host"), "{surfaces:?}");
        let typescript = surfaces_in_scope(&directory, "typescript").unwrap();
        assert!(typescript.contains("sdk-call"), "{typescript:?}");
        for literal in [
            "sdk-host-interface",
            "sdk-host-interface-fault",
            "sdk-object",
            "sdk-object-credential",
            "sdk-object-hold",
            "sdk-object-release",
        ] {
            assert!(!surfaces.contains(literal), "{surfaces:?}");
            assert!(!typescript.contains(literal), "{typescript:?}");
        }
    }

    #[test]
    fn a_target_no_feature_names_has_no_surface() {
        let directory = PathBuf::from(format!("{}/../features", env!("CARGO_MANIFEST_DIR")));
        assert!(surfaces_in_scope(&directory, "cobol").unwrap().is_empty());
    }

    #[test]
    fn a_feature_that_cannot_be_listed_has_no_surfaces() {
        let missing = PathBuf::from("/no/such/features");
        assert!(surfaces_in_scope(&missing, "kotlin").is_err());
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

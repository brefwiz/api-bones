// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What the `lane <language>` golden tests share: the generator run over the
//! test service, scratch directories, lane crates and the exports of a
//! methods document, and the cases every language's dispatch must pass.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use super::repo;

/// A directory of its own for the test `name`, empty.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "api-bones-sdk-call-gen-lane-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory");
    dir
}

/// `lane <language>` over the test service, its methods document `methods`,
/// the lane crate `lane_crate` and the file `out`, with the `--crate` and
/// `--methods` of each `further` package; `descriptor` is passed once per
/// package to the languages that take one.
pub fn run_lane(
    language: &str,
    descriptor: Option<&Path>,
    methods: &Path,
    further: &[(PathBuf, PathBuf)],
    lane_crate: &Path,
    out: &Path,
    check: bool,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-call-gen"));
    command
        .args(["lane", language, "--crate"])
        .arg(repo().join("tests/l2"));
    if let Some(descriptor) = descriptor {
        command.arg("--descriptor").arg(descriptor);
    }
    command.arg("--methods").arg(methods);
    for (krate, methods) in further {
        command.arg("--crate").arg(krate);
        command.arg("--methods").arg(methods);
        if let Some(descriptor) = descriptor {
            command.arg("--descriptor").arg(descriptor);
        }
    }
    command
        .arg("--lane-crate")
        .arg(lane_crate)
        .arg("--object-members")
        .arg(repo().join("docs/sdkspec-sdk-object.members.toml"))
        .arg("--out")
        .arg(out);
    if check {
        command.arg("--check");
    }
    command.output().expect("the generator runs")
}

pub fn methods_file(name: &str, text: &str) -> PathBuf {
    let path = scratch(name).join("l2-methods.json");
    fs::write(&path, text).expect("a methods document");
    path
}

pub fn lane_crate(name: &str, manifest: &str) -> PathBuf {
    let dir = scratch(name);
    fs::write(dir.join("Cargo.toml"), manifest).expect("a manifest");
    dir
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The run failed with a message holding `said` and wrote no `out`.
fn assert_refused(output: &Output, out: &Path, said: &str) {
    assert!(!output.status.success());
    assert!(stderr(output).contains(said), "{}", stderr(output));
    assert!(!out.exists(), "a refused run wrote the file");
}

/// The exports the methods document `methods` lists.
pub fn exports(methods: &str) -> Vec<String> {
    let document: serde_json::Value = serde_json::from_str(methods).expect("JSON");
    document["methods"]
        .as_array()
        .expect("methods")
        .iter()
        .map(|method| method["export"].as_str().expect("an export").to_owned())
        .collect()
}

/// The exports that take a host interface. A lane whose dispatch cannot ask its
/// parent for the caller's implementation lists them with no arm.
pub const HOST_TAKING: [&str; 3] = [
    "api_bones__WidgetsClient__claim_widget",
    "api_bones__WidgetsClient__unclaim_widget",
    "api_bones__WidgetsClient__watch_labels",
];

/// One language's lane: where its committed dispatch and its `l2-methods.json`
/// are, and how to read the export arms of the committed file.
pub struct Lane {
    pub language: &'static str,
    pub file: &'static str,
    pub committed: PathBuf,
    pub methods: PathBuf,
    /// The crate and methods document of each further wrapper package.
    pub further: Vec<(PathBuf, PathBuf)>,
    pub manifest: &'static str,
    pub descriptor: Option<PathBuf>,
    /// The indent of the export list the file carries.
    pub indent: &'static str,
    /// The start of the line that lists an export together with its surface.
    pub listed: fn(&str) -> String,
    /// The export each arm of the committed text runs, with the arm.
    pub arms: fn(&str) -> Vec<(String, String)>,
    /// The exports the dispatch lists and carries no arm for.
    pub unarmed: &'static [&'static str],
    /// The `test_only` exports the dispatch carries an arm for and lists to no
    /// harness.
    pub test_only: &'static [&'static str],
}

impl Lane {
    /// The committed dispatch; a file that is absent fails the test naming it.
    pub fn text(&self) -> String {
        fs::read_to_string(&self.committed)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", self.committed.display()))
    }

    pub fn methods_text(&self) -> String {
        fs::read_to_string(&self.methods).expect("a methods document")
    }

    /// The arm of `export` in the committed dispatch.
    pub fn arm(&self, export: &str) -> String {
        (self.arms)(&self.text())
            .into_iter()
            .find(|(name, _)| name == export)
            .expect("an arm")
            .1
    }

    pub fn run(&self, methods: &Path, lane_crate: &Path, out: &Path, check: bool) -> Output {
        run_lane(
            self.language,
            self.descriptor.as_deref(),
            methods,
            &self.further,
            lane_crate,
            out,
            check,
        )
    }

    /// A scratch directory of this language for the test `name`.
    pub fn scratch(&self, name: &str) -> PathBuf {
        scratch(&format!("{}-{name}", self.language))
    }

    /// The lane crate of the committed dispatch, laid out for the test `name`.
    pub fn lane_crate(&self, name: &str) -> PathBuf {
        lane_crate(&format!("{}-{name}-lane", self.language), self.manifest)
    }

    /// The dispatch the generator writes for the committed inputs.
    pub fn generated(&self, name: &str) -> String {
        let out = self.scratch(name).join(self.file);
        let output = self.run(&self.methods, &self.lane_crate(name), &out, false);
        assert!(output.status.success(), "{}", stderr(&output));
        fs::read_to_string(&out).expect("a written file")
    }

    pub fn written_is_committed(&self) {
        assert_eq!(self.generated("written"), self.text());
    }

    pub fn check_accepts_current_and_refuses_stale_or_absent(&self) {
        let committed = self.text();
        let lane_dir = self.lane_crate("check");
        let current = self.scratch("check").join(self.file);
        fs::write(&current, &committed).expect("a file");
        let output = self.run(&self.methods, &lane_dir, &current, true);
        assert!(output.status.success(), "{}", stderr(&output));

        let stale = self.scratch("stale").join(self.file);
        let edited = committed.replace("\"await\"", "\"awaited\"");
        fs::write(&stale, &edited).expect("a file");
        let refused = self.run(&self.methods, &lane_dir, &stale, true);
        assert!(!refused.status.success());
        let said = stderr(&refused);
        assert!(said.contains("is out of date"), "{said}");
        assert!(
            said.contains(&format!("+ {}\"await\",", self.indent)),
            "{said}"
        );
        assert_eq!(fs::read_to_string(&stale).expect("kept"), edited);

        let absent = self.scratch("absent").join(self.file);
        let refused = self.run(&self.methods, &lane_dir, &absent, true);
        assert!(!refused.status.success());
        assert!(
            stderr(&refused).contains("cannot read"),
            "{}",
            stderr(&refused)
        );
        assert!(!absent.exists(), "--check wrote the file");
    }

    /// The committed dispatch states `committed_license`, and one written for a
    /// lane crate that declares Apache-2.0 states `for_apache_crate`.
    pub fn file_states(&self, committed_license: &str, for_apache_crate: &str) {
        let committed = self.text();
        let header = format!(
            "// SPDX-License-Identifier: {committed_license}\n// Generated by api-bones-sdk-gen lane {}; do not edit.\n",
            self.language
        );
        assert!(committed.starts_with(&header), "{}", &committed[..160]);
        let other = lane_crate(
            &format!("{}-licensed", self.language),
            "[package]\nname = \"other\"\nlicense = \"Apache-2.0\"\n",
        );
        let out = self.scratch("licensed-out").join(self.file);
        let output = self.run(&self.methods, &other, &out, false);
        assert!(output.status.success(), "{}", stderr(&output));
        let text = fs::read_to_string(&out).expect("a file");
        assert!(
            text.starts_with(&format!("// SPDX-License-Identifier: {for_apache_crate}\n")),
            "{text}"
        );
    }

    pub fn lane_crate_without_a_literal_license_is_refused(&self) {
        let out = self.scratch("unlicensed-out").join(self.file);
        let inherited = lane_crate(
            &format!("{}-inherited", self.language),
            "[package]\nname = \"other\"\nlicense.workspace = true\n",
        );
        let output = self.run(&self.methods, &inherited, &out, false);
        assert_refused(&output, &out, "declares no literal license");
    }

    pub fn every_export_has_one_arm_and_is_listed_to_the_harness(&self) {
        let (committed, mut exports) = (self.text(), exports(&self.methods_text()));
        for (_, methods) in &self.further {
            let document = fs::read_to_string(methods).expect("a methods document");
            exports.extend(self::exports(&document));
        }
        let arms = (self.arms)(&committed);
        assert!(!exports.is_empty(), "the methods document lists no export");
        for export in &exports {
            assert_eq!(
                arms.iter().filter(|(name, _)| name == export).count(),
                usize::from(!self.unarmed.contains(&export.as_str())),
                "{export}"
            );
            assert_eq!(
                committed.matches(&(self.listed)(export)).count(),
                1,
                "{export} is not listed once"
            );
        }
        let mut expected = exports.clone();
        expected.retain(|name| !self.unarmed.contains(&name.as_str()));
        for hook in self.test_only {
            assert!(
                !committed.contains(&(self.listed)(hook)),
                "{hook} is listed"
            );
            expected.push((*hook).to_owned());
        }
        let mut carried: Vec<String> = arms.iter().map(|(name, _)| name.clone()).collect();
        expected.sort_unstable();
        carried.sort_unstable();
        let only_expected: Vec<&String> = expected
            .iter()
            .filter(|name| !carried.contains(name))
            .collect();
        let only_carried: Vec<&String> = carried
            .iter()
            .filter(|name| !expected.contains(name))
            .collect();
        assert!(
            only_expected.is_empty() && only_carried.is_empty(),
            "the arms are not the exports the methods document lists: missing {only_expected:?}, unexpected {only_carried:?}"
        );
    }

    pub fn an_empty_descriptor_set_is_refused(&self) {
        let out = self.scratch("lacking-out").join(self.file);
        let empty = self.scratch("lacking-set").join("empty.fds");
        fs::write(&empty, b"").expect("a file");
        let output = run_lane(
            self.language,
            Some(&empty),
            &self.methods,
            &self.further,
            &self.lane_crate("lacking"),
            &out,
            false,
        );
        assert_refused(&output, &out, "the descriptor set is empty");
    }

    pub fn methods_document_that_differs_from_the_crate_is_refused(&self) {
        let out = self.scratch("differ-out").join(self.file);
        let gone = self.methods_text().replace(
            "api_bones__EventsClient__watch",
            "api_bones__EventsClient__gone",
        );
        let methods = methods_file(&format!("{}-gone", self.language), &gone);
        let output = self.run(&methods, &self.lane_crate("differ"), &out, false);
        assert!(!output.status.success());
        let said = stderr(&output);
        assert!(
            said.contains("only the crate has [\"api_bones__EventsClient__watch\"]"),
            "{said}"
        );
        assert!(
            said.contains("only l2-methods.json has [\"api_bones__EventsClient__gone\"]"),
            "{said}"
        );
        assert!(!out.exists(), "a refused run wrote the file");
    }
}

/// The cases every language's dispatch passes, as tests of the module that
/// defines the `lane()` of the language.
macro_rules! shared_lane_tests {
    () => {
        #[test]
        fn the_dispatch_written_is_the_committed_one() {
            lane().written_is_committed();
        }

        #[test]
        fn the_committed_dispatch_passes_check_and_a_stale_or_missing_one_fails() {
            lane().check_accepts_current_and_refuses_stale_or_absent();
        }

        #[test]
        fn a_lane_crate_without_a_literal_license_is_refused() {
            lane().lane_crate_without_a_literal_license_is_refused();
        }

        #[test]
        fn every_export_of_the_methods_document_has_one_arm_and_is_listed_to_the_harness() {
            lane().every_export_has_one_arm_and_is_listed_to_the_harness();
        }

        #[test]
        fn an_empty_descriptor_set_is_refused() {
            lane().an_empty_descriptor_set_is_refused();
        }

        #[test]
        fn a_methods_document_that_differs_from_the_crate_is_refused() {
            lane().methods_document_that_differs_from_the_crate_is_refused();
        }
    };
}
pub(crate) use shared_lane_tests;

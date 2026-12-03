// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What the `tests <language>` golden tests share: the fixture project, its
//! recorded goldens, the generation and its snapshot. Included by path.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use api_bones_sdk_testkit::canary;
use api_bones_sdk_testkit::compile::compile_feature;
use api_bones_sdk_testkit::golden;

#[path = "unit_goldens.rs"]
mod unit_goldens;

/// The fixture directory of `language`.
fn fixtures(language: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/tests-{language}"))
}

/// The license of the scratch package unless a test names another.
const SCRATCH_LICENSE: &str = "LicenseRef-Brefwiz-Proprietary";

fn scratch(language: &str, name: &str, license: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "api-bones-sdk-call-gen-tests-{language}-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory");
    // The package the generated files belong to; their header states its license.
    fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"scratch\"\nlicense = \"{license}\"\n"),
    )
    .expect("a manifest");
    dir
}

/// A project root with the contract's feature and the committed goldens the
/// direct lane recorded for it, the same layout the real generation reads.
fn contract(dir: &Path) -> PathBuf {
    let root = dir.join("sdk-call");
    fs::create_dir_all(root.join("features")).expect("features");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let text = fs::read_to_string(repo.join("tests/sdk-call/features/sdk_call.feature"))
        .expect("the contract");
    fs::write(root.join("features/sdk_call.feature"), &text).expect("copied");
    let goldens = root.join("golden").join(canary::SOURCE);
    fs::create_dir_all(&goldens).expect("goldens");
    let recorded = repo.join("tests/sdk-call/golden").join(canary::SOURCE);
    for entry in fs::read_dir(&recorded).expect("the recorded goldens") {
        let entry = entry.expect("an entry");
        fs::copy(entry.path(), goldens.join(entry.file_name())).expect("a golden copied");
    }
    root
}

/// A project root with the feature and what the direct lane records for it.
fn project(language: &str, dir: &Path) -> PathBuf {
    let root = dir.join("sdk-call");
    fs::create_dir_all(root.join("features")).expect("features");
    let text = fs::read_to_string(fixtures(language).join("f.feature.txt")).expect("the feature");
    fs::write(root.join("features/f.feature"), &text).expect("copied");
    let compiled = compile_feature("f", &text).expect("compiles");
    for (slug, recorded) in unit_goldens::unit_goldens(&compiled.program) {
        golden::write(&root.join("golden"), &recorded, &slug).expect("a golden");
    }
    root
}

fn files(dir: &Path, relative: &Path, out: &mut BTreeMap<PathBuf, String>) {
    for entry in fs::read_dir(dir).expect("a directory") {
        let entry = entry.expect("an entry");
        let next = relative.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            files(&entry.path(), &next, out);
        } else {
            out.insert(next, fs::read_to_string(entry.path()).expect("a file"));
        }
    }
}

/// One language of `tests <command>` under test.
pub struct Target {
    /// The argument of `tests`, which also names the directory it writes.
    pub command: &'static str,
    /// The suffix of the fixture directory.
    pub language: &'static str,
}

impl Target {
    /// Runs the generator over a fresh project and reads what it wrote.
    pub fn generate(&self, scratch_name: &str) -> BTreeMap<PathBuf, String> {
        self.generate_licensed(scratch_name, SCRATCH_LICENSE)
    }

    /// Like [`Self::generate`], over a package that declares `license`.
    pub fn generate_licensed(
        &self,
        scratch_name: &str,
        license: &str,
    ) -> BTreeMap<PathBuf, String> {
        let root = project(
            self.language,
            &scratch(self.language, scratch_name, license),
        );
        self.run(&root, &fixtures(self.language).join("members.toml"))
    }

    /// Every generated source file opens with the license of the package that
    /// owns the tests, not a constant of the generator.
    pub fn assert_header_follows_the_package_license(&self) {
        let found = self.generate_licensed("licensed", "MIT");
        let header = "// SPDX-License-Identifier: MIT";
        let sources: Vec<_> = found
            .iter()
            .filter(|(path, _)| {
                path.extension()
                    .is_some_and(|ext| ext == "ts" || ext == "kt")
            })
            .collect();
        assert_eq!(
            sources.len(),
            3,
            "the host kit, the projector and the suite are the generated sources"
        );
        for (path, text) in sources {
            assert_eq!(
                text.lines().next(),
                Some(header),
                "{} does not carry the package license",
                path.display()
            );
        }
    }

    /// Runs the generator over the contract and its members file and reads
    /// what it wrote: the suite that holds the canaries.
    pub fn generate_contract(&self) -> BTreeMap<PathBuf, String> {
        let root = contract(&scratch(self.language, "contract", SCRATCH_LICENSE));
        let members =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/sdkspec-sdk-call.members.toml");
        self.run(&root, &members)
    }

    /// A `SPEC.md` whose `sdk-call` stanza, the surface every members file of
    /// the project names, owns the one feature under `root/features` for this
    /// language and for rust, whose direct lane records the goldens the
    /// generation reads, written beside `root`.
    fn spec_for(&self, root: &Path) -> PathBuf {
        let names: Vec<String> = fs::read_dir(root.join("features"))
            .expect("features")
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.ends_with(".feature"))
            .collect();
        let [name] = names.as_slice() else {
            panic!("a project holds one feature: {names:?}");
        };
        let spec = format!(
            "sdk_surfaces:\n  sdk-call:\n    contract: {}/features/{name}\n    targets:\n      rust:\n        delivery: package\n      {}:\n        delivery: package\n",
            root.display().to_string().replace('\\', "/"),
            self.command
        );
        let path = root.join("SPEC.md");
        fs::write(&path, spec).expect("spec");
        path
    }

    fn run(&self, root: &Path, members: &Path) -> BTreeMap<PathBuf, String> {
        let spec = self.spec_for(root);
        let output = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-call-gen"))
            .args(["tests", self.command, "--root"])
            .arg(root)
            .arg("--members")
            .arg(members)
            .arg("--spec")
            .arg(&spec)
            .arg("--crate")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/l2"))
            .output()
            .expect("runs");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut found = BTreeMap::new();
        files(&root.join(self.command), Path::new(""), &mut found);
        found
    }

    /// Compares the generation with the committed snapshot, or rewrites the
    /// snapshot under `SDK_GEN_UPDATE_FIXTURES`.
    pub fn assert_snapshot(&self) {
        let found = self.generate("snapshot");
        let expected = fixtures(self.language).join("expected");
        if std::env::var_os("SDK_GEN_UPDATE_FIXTURES").is_some() {
            let _ = fs::remove_dir_all(&expected);
            for (path, text) in &found {
                let target = expected.join(path);
                fs::create_dir_all(target.parent().expect("a parent")).expect("a directory");
                fs::write(target, text).expect("written");
            }
            return;
        }
        let mut want = BTreeMap::new();
        if expected.is_dir() {
            files(&expected, Path::new(""), &mut want);
        }
        assert_eq!(
            found.keys().collect::<Vec<_>>(),
            want.keys().collect::<Vec<_>>(),
            "the files differ; record them with SDK_GEN_UPDATE_FIXTURES=1"
        );
        for (path, text) in &found {
            assert_eq!(
                text,
                &want[path],
                "{} differs from the snapshot",
                path.display()
            );
        }
    }

    /// Two generations over two fresh projects are the same files.
    pub fn assert_deterministic(&self) {
        assert_eq!(self.generate("first"), self.generate("second"));
    }
}

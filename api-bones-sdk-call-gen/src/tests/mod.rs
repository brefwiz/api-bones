// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `tests <lang>`: writes, or checks, the native test suite of one language.
//!
//! The suite is a pure function of the features, the goldens and the members
//! file. The command plans it with the core, hands it to the emitter of the
//! language and owns everything about the files: where they go, that none
//! escapes the generated directory or is written twice, and that `--check`
//! sees every difference between the tree on disk and the rendering.

mod emit;
mod kotlin;
mod members;
#[path = "core.rs"]
mod suite;
mod ts;
#[cfg(test)]
#[path = "../../tests/golden/common/unit_goldens.rs"]
mod unit_goldens;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use clap::Args;

use members::Members;
use suite::Emitter;

/// The file the census reads, next to the `generated` directory.
const MANIFEST: &str = "census-manifest.json";

/// The directory an emitter writes into, under the language directory.
const GENERATED: &str = "generated";

/// Arguments of `tests`.
#[derive(Args, Debug, Clone)]
pub(crate) struct TestsArgs {
    /// The language to emit: the key of its target in the members file
    pub lang: String,
    /// Fail instead of writing when the tree on disk differs from the rendering
    #[arg(long)]
    pub check: bool,
    /// Root of the sdk-call tests: holds `features/`, `golden/` and one
    /// directory per language
    #[arg(long, default_value = "tests/sdk-call")]
    pub root: PathBuf,
    /// The members file of the surface
    #[arg(long, default_value = "docs/sdkspec-sdk-call.members.toml")]
    pub members: PathBuf,
    /// Directory of the Layer 2 crate whose exports the calls name (holds
    /// Cargo.toml and src/): the order of a call's arguments is the order of
    /// the parameters the wrappers declare
    #[arg(long = "crate", default_value = "tests/l2")]
    pub krate: PathBuf,
}

/// The emitter of `lang`, over the exports of the crate in `krate`.
///
/// # Errors
/// When no emitter exists for the language, or the crate cannot be read.
fn emitter_for(lang: &str, krate: &Path, root: &Path) -> anyhow::Result<Box<dyn Emitter>> {
    match lang {
        "kotlin" => Ok(Box::new(kotlin::Kotlin::new(
            api_bones_sdk_gen::features::read_model(krate)?,
            owning_license(root)?,
        ))),
        "typescript" => Ok(Box::new(ts::TypeScript::new(
            api_bones_sdk_gen::features::read_model(krate)?,
            owning_license(root)?,
        ))),
        _ => bail!("no emitter for {lang}"),
    }
}

/// The SPDX license of the package that owns the tests under `root`: the
/// `[package]` of the nearest `Cargo.toml` above it. The files the command
/// generates are that package's, whatever the license of the generator.
///
/// # Errors
/// When no manifest above `root` has a `[package]`, or it declares no literal
/// license.
fn owning_license(root: &Path) -> anyhow::Result<String> {
    let absolute =
        std::path::absolute(root).with_context(|| format!("cannot resolve {}", root.display()))?;
    license_above(&absolute, None)
}

/// [`owning_license`] over an absolute `start`, looking no higher than `ceiling`
/// when one is given.
fn license_above(start: &Path, ceiling: Option<&Path>) -> anyhow::Result<String> {
    for dir in start.ancestors() {
        if let Some(limit) = ceiling
            && !dir.starts_with(limit)
        {
            break;
        }
        let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
            continue;
        };
        if text.lines().any(|line| line.trim() == "[package]") {
            return api_bones_sdk_gen::wrapper_common::crate_license(dir);
        }
    }
    bail!("no Cargo.toml with a [package] above {}", start.display())
}

/// Runs the command.
///
/// # Errors
/// When the language has no emitter, or [`execute`] fails.
pub(crate) fn run(args: &TestsArgs) -> anyhow::Result<()> {
    let emitter = emitter_for(&args.lang, &args.krate, &args.root)?;
    execute(emitter.as_ref(), args)
}

/// Plans the suite, renders it with `emitter` and writes or checks the files.
///
/// # Errors
/// When the members file, a feature or a golden cannot be read or is unsound,
/// the emitter fails, a generated path escapes the generated directory or
/// repeats, a file cannot be written, or `--check` finds drift.
pub(crate) fn execute(emitter: &dyn Emitter, args: &TestsArgs) -> anyhow::Result<()> {
    let members = Members::load(&args.members)?;
    let suite = suite::load(
        &args.root.join("features"),
        &args.root.join("golden"),
        &members,
        emitter.target(),
    )?;
    let mut files: BTreeMap<PathBuf, String> = BTreeMap::new();
    for file in emitter.emit(&suite)? {
        suite::contained(&file.path)?;
        let path = Path::new(GENERATED).join(&file.path);
        ensure!(
            files.insert(path, file.text).is_none(),
            "the emitter writes `{}` twice",
            file.path.display()
        );
    }
    files.insert(PathBuf::from(MANIFEST), suite.manifest()?);
    let dir = args.root.join(emitter.target());
    if args.check {
        check(&dir, &files)
    } else {
        write(&dir, &files)
    }
}

/// Replaces the generated directory and the manifest with `files`.
fn write(dir: &Path, files: &BTreeMap<PathBuf, String>) -> anyhow::Result<()> {
    let generated = dir.join(GENERATED);
    if generated.exists() {
        std::fs::remove_dir_all(&generated)
            .with_context(|| format!("cannot clear {}", generated.display()))?;
    }
    for (relative, text) in files {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        std::fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))?;
    }
    Ok(())
}

/// Compares the tree under `dir` with `files`.
fn check(dir: &Path, files: &BTreeMap<PathBuf, String>) -> anyhow::Result<()> {
    let mut drift = Vec::new();
    for (relative, text) in files {
        match std::fs::read_to_string(dir.join(relative)) {
            Ok(found) if found == *text => {}
            Ok(found) => drift.push(format!(
                "differs: {}{}",
                relative.display(),
                first_difference(text, &found)
            )),
            Err(_) => drift.push(format!("missing: {}", relative.display())),
        }
    }
    let mut found = Vec::new();
    listing(&dir.join(GENERATED), Path::new(GENERATED), &mut found)?;
    for relative in found {
        if !files.contains_key(&relative) {
            drift.push(format!("stale: {}", relative.display()));
        }
    }
    ensure!(
        drift.is_empty(),
        "{} is out of date; run `tests` without --check:\n{}",
        dir.display(),
        drift.join("\n")
    );
    Ok(())
}

/// The longest line shown for a differing line.
const SHOWN: usize = 300;

/// ` line N` and both versions of the first line where `want` and `have` differ.
fn first_difference(want: &str, have: &str) -> String {
    let shown = |line: Option<&str>| {
        line.map_or_else(
            || "<end of file>".to_owned(),
            |line| line.chars().take(SHOWN).collect(),
        )
    };
    let mut wanted = want.lines();
    let mut found = have.lines();
    let mut number = 1;
    loop {
        let (a, b) = (wanted.next(), found.next());
        if a != b {
            return format!(" line {number}\n  want: {}\n  have: {}", shown(a), shown(b));
        }
        if a.is_none() {
            return " (line endings or the final newline)".to_owned();
        }
        number += 1;
    }
}

/// The files under `dir`, as paths relative to the language directory.
fn listing(dir: &Path, relative: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let next = relative.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            listing(&entry.path(), &next, out)?;
        } else {
            out.push(next);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::suite::testing::{FEATURE, MEMBERS, goldens};
    use super::suite::{Generated, Suite};
    use super::*;
    use api_bones_sdk_testkit::golden;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// A directory removed on drop.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "sdk-gen-tests-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An emitter that writes the files it is given.
    struct Fake {
        target: &'static str,
        files: Vec<(&'static str, &'static str)>,
    }

    impl Emitter for Fake {
        fn target(&self) -> &'static str {
            self.target
        }

        fn emit(&self, _: &Suite) -> anyhow::Result<Vec<Generated>> {
            Ok(self
                .files
                .iter()
                .map(|(path, text)| Generated {
                    path: PathBuf::from(path),
                    text: (*text).to_owned(),
                })
                .collect())
        }
    }

    fn fake(files: Vec<(&'static str, &'static str)>) -> Fake {
        Fake {
            target: "kotlin",
            files,
        }
    }

    /// A root with the feature, its goldens and a members file.
    fn project(tmp: &Tmp) -> TestsArgs {
        let root = tmp.0.join("tests");
        std::fs::create_dir_all(root.join("features")).expect("features");
        std::fs::write(root.join("features/f.feature"), FEATURE).expect("feature");
        for (slug, recorded) in goldens(FEATURE) {
            let path = golden::path(&root.join("golden"), "f", &slug);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("golden dir");
            std::fs::write(
                &path,
                serde_json::to_string_pretty(&recorded).expect("json"),
            )
            .expect("golden");
        }
        let members = tmp.0.join("members.toml");
        std::fs::write(&members, MEMBERS).expect("members");
        TestsArgs {
            lang: "kotlin".into(),
            check: false,
            root,
            members,
            krate: PathBuf::from("k"),
        }
    }

    fn checking(args: &TestsArgs) -> TestsArgs {
        TestsArgs {
            check: true,
            ..args.clone()
        }
    }

    #[test]
    fn no_emitter_exists_for_an_unknown_language() {
        let args = TestsArgs {
            lang: "cobol".into(),
            check: false,
            root: PathBuf::from("r"),
            members: PathBuf::from("m"),
            krate: PathBuf::from("k"),
        };
        let error = run(&args).expect_err("no emitter");
        assert!(error.to_string().contains("no emitter for cobol"));
    }

    #[test]
    fn write_then_check_round_trips() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        let emitter = fake(vec![("a/One.kt", "one"), ("Two.kt", "two")]);
        execute(&emitter, &args).expect("write");
        let dir = args.root.join("kotlin");
        assert_eq!(
            std::fs::read_to_string(dir.join("generated/a/One.kt")).expect("one"),
            "one"
        );
        assert!(dir.join("census-manifest.json").is_file());
        execute(&emitter, &checking(&args)).expect("no drift");
    }

    #[test]
    fn write_clears_the_generated_directory_first() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        execute(&fake(vec![("Old.kt", "old")]), &args).expect("first");
        execute(&fake(vec![("New.kt", "new")]), &args).expect("second");
        let generated = args.root.join("kotlin/generated");
        assert!(!generated.join("Old.kt").exists());
        assert!(generated.join("New.kt").is_file());
    }

    #[test]
    fn check_reports_differs_missing_and_stale() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        execute(&fake(vec![("Keep.kt", "k"), ("Gone.kt", "g")]), &args).expect("write");
        let dir = args.root.join("kotlin");
        std::fs::write(dir.join("generated/Keep.kt"), "changed").expect("edit");
        std::fs::remove_file(dir.join("generated/Gone.kt")).expect("remove");
        std::fs::write(dir.join("generated/Extra.kt"), "x").expect("extra");
        let error = execute(
            &fake(vec![("Keep.kt", "k"), ("Gone.kt", "g")]),
            &checking(&args),
        )
        .expect_err("drift");
        let text = error.to_string();
        assert!(text.contains("differs: generated/Keep.kt line 1"), "{text}");
        assert!(text.contains("  want: k\n  have: changed"), "{text}");
        assert!(text.contains("missing: generated/Gone.kt"), "{text}");
        assert!(text.contains("stale: generated/Extra.kt"), "{text}");
    }

    #[test]
    fn check_names_the_first_differing_line_and_a_missing_one() {
        let long = "x".repeat(SHOWN + 20);
        let text = first_difference(&format!("a\nb\n{long}"), "a\nb\ny");
        assert!(text.starts_with(" line 3\n  want: xxx"), "{text}");
        assert!(text.ends_with("\n  have: y"), "{text}");
        assert_eq!(text.matches('x').count(), SHOWN, "{text}");
        let text = first_difference("a\n", "a\nb\n");
        assert_eq!(text, " line 2\n  want: <end of file>\n  have: b");
        let text = first_difference("a", "a\n");
        assert_eq!(text, " (line endings or the final newline)");
    }

    #[test]
    fn check_reports_a_missing_manifest() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        let emitter = fake(vec![("A.kt", "a")]);
        execute(&emitter, &args).expect("write");
        std::fs::remove_file(args.root.join("kotlin/census-manifest.json")).expect("remove");
        let error = execute(&emitter, &checking(&args)).expect_err("drift");
        assert!(error.to_string().contains("missing: census-manifest.json"));
    }

    #[test]
    fn check_writes_nothing() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        execute(&fake(vec![("A.kt", "a")]), &checking(&args)).expect_err("nothing to match");
        assert!(!args.root.join("kotlin").exists());
    }

    #[test]
    fn an_escaping_path_is_refused() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        for path in ["../Out.kt", "/abs/Out.kt"] {
            let error = execute(&fake(vec![(path, "x")]), &args).expect_err("escapes");
            assert!(error.to_string().contains("not a path inside"), "{error}");
        }
        assert!(!args.root.join("kotlin").exists());
    }

    #[test]
    fn a_duplicate_path_is_refused() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        let error =
            execute(&fake(vec![("A.kt", "1"), ("A.kt", "2")]), &args).expect_err("duplicate");
        assert!(error.to_string().contains("twice"), "{error}");
    }

    #[test]
    fn a_target_the_members_file_lacks_is_refused() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        let emitter = Fake {
            target: "swift",
            files: vec![],
        };
        let error = execute(&emitter, &args).expect_err("wrong target");
        assert!(error.to_string().contains("not a target"), "{error}");
    }

    #[test]
    fn a_missing_golden_is_refused() {
        let tmp = Tmp::new();
        let args = project(&tmp);
        std::fs::remove_dir_all(args.root.join("golden")).expect("remove");
        let error = execute(&fake(vec![]), &args).expect_err("no golden");
        assert!(
            error.to_string().contains("SDK_CALL_GOLDEN=record"),
            "{error}"
        );
    }

    #[test]
    fn a_missing_members_file_is_refused() {
        let tmp = Tmp::new();
        let mut args = project(&tmp);
        args.members = tmp.0.join("absent.toml");
        let error = execute(&fake(vec![]), &args).expect_err("no members");
        assert!(error.to_string().contains("cannot read"), "{error}");
    }

    /// A scratch tree whose `top` directory is the ceiling of the search, and
    /// the directory the tests live under, `top/a/b`.
    fn nested(tmp: &Tmp) -> (PathBuf, PathBuf) {
        let top = tmp.0.join("top");
        let root = top.join("a/b");
        std::fs::create_dir_all(&root).expect("nested");
        (top, root)
    }

    #[test]
    fn a_root_with_no_package_manifest_above_it_is_refused() {
        let tmp = Tmp::new();
        let (top, root) = nested(&tmp);
        let error = license_above(&root, Some(&top)).expect_err("no manifest");
        assert!(
            error.to_string().contains("no Cargo.toml with a [package]"),
            "{error}"
        );
    }

    #[test]
    fn the_license_comes_from_the_nearest_package_above_a_manifest_less_root() {
        let tmp = Tmp::new();
        let (top, root) = nested(&tmp);
        std::fs::write(
            top.join("Cargo.toml"),
            "[package]\nname = \"p\"\nlicense = \"MIT\"\n",
        )
        .expect("manifest");
        assert_eq!(license_above(&root, Some(&top)).expect("license"), "MIT");
    }

    #[test]
    fn a_manifest_without_a_package_is_skipped() {
        let tmp = Tmp::new();
        let (top, root) = nested(&tmp);
        std::fs::write(
            top.join("Cargo.toml"),
            "[package]\nname = \"p\"\nlicense = \"Apache-2.0\"\n",
        )
        .expect("outer");
        std::fs::write(top.join("a/Cargo.toml"), "[workspace]\nmembers = []\n").expect("inner");
        assert_eq!(
            license_above(&root, Some(&top)).expect("license"),
            "Apache-2.0"
        );
    }

    #[test]
    fn a_license_that_is_not_literal_is_refused() {
        let tmp = Tmp::new();
        let (top, root) = nested(&tmp);
        std::fs::write(
            top.join("Cargo.toml"),
            "[package]\nname = \"p\"\nlicense.workspace = true\n",
        )
        .expect("manifest");
        let error = license_above(&root, Some(&top)).expect_err("not literal");
        assert!(
            error.to_string().contains("declares no literal license"),
            "{error}"
        );
    }

    #[test]
    fn the_command_resolves_the_license_of_the_package_above_its_root() {
        let tmp = Tmp::new();
        let (top, root) = nested(&tmp);
        std::fs::write(
            top.join("Cargo.toml"),
            "[package]\nname = \"p\"\nlicense = \"MIT\"\n",
        )
        .expect("manifest");
        assert_eq!(owning_license(&root).expect("license"), "MIT");
    }
}

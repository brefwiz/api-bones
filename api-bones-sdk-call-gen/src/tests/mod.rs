// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `tests <lang>`: writes, or checks, the native test suite of one language.
//!
//! The suite is a pure function of the features, the goldens and the members
//! file. The command plans it with the core, hands it to the emitter of the
//! language and owns everything about the files: where they go, that none
//! escapes the generated directory or is written twice, and that `--check`
//! sees every difference between the tree on disk and the rendering.

mod browser;
mod emit;
mod kotlin;
pub(crate) mod members;
#[path = "core.rs"]
mod suite;
mod ts;
#[cfg(test)]
#[path = "../../tests/golden/common/unit_goldens.rs"]
mod unit_goldens;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use clap::{Args, ValueEnum};

use members::Members;
use suite::Emitter;

/// The file the census reads, next to the `generated` directory.
const MANIFEST: &str = "census-manifest.json";

/// The directory an emitter writes into, under the language directory.
const GENERATED: &str = "generated";

/// The native-surface members file the browser host falls back to when
/// `--members` declares none.
const NATIVE_MEMBERS: &str = "docs/sdkspec-sdk-call.members.toml";

/// The runtime the generated suite targets.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Host {
    /// The language's own native runtime
    #[default]
    Native,
    /// A browser; TypeScript only
    Browser,
}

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
    /// A members file; repeatable. The one whose surface is `sdk-call` names
    /// the native members the suite renders; every one declares the surfaces
    /// that scope features to languages. Default: every
    /// `docs/sdkspec-*.members.toml`
    #[arg(long)]
    pub members: Vec<PathBuf>,
    /// The repository `SPEC.md` whose `sdk_surfaces` own the features
    #[arg(long, default_value = "SPEC.md")]
    pub spec: PathBuf,
    /// The members file of the object surfaces: its `object.*` rows join the
    /// rows of `--members`; an object op with no row there is `unsupported`
    #[arg(long, default_value = "docs/sdkspec-sdk-object.members.toml")]
    pub object_members: PathBuf,
    /// The members file of the fleet surfaces: its `fleet.*` rows join the
    /// rows of `--members`; a fleet op with no row there is `unsupported`
    #[arg(long, default_value = "docs/sdkspec-node-transport.members.toml")]
    pub fleet_members: PathBuf,
    /// The members file of the error catalog surfaces: its `catalog.*` rows
    /// join the rows of `--members`; a catalog op with no row there is
    /// `unsupported`
    #[arg(long, default_value = "docs/sdkspec-sdk-error-catalogs.members.toml")]
    pub catalog_members: PathBuf,
    /// The members file of the client-module surface: its `module.*` rows join
    /// the rows of `--members`; a module op with no row there is `unsupported`
    #[arg(long, default_value = "docs/sdkspec-sdk-client-module.members.toml")]
    pub module_members: PathBuf,
    /// The runtime the suite targets
    #[arg(long, value_enum, default_value = "native")]
    pub host: Host,
    /// The members file of the host surfaces: its `host.*` rows join the rows
    /// of `--members`, its `browser.*` rows only when `--host browser`
    #[arg(long, default_value = "docs/sdkspec-browser-host.members.toml")]
    pub host_members: PathBuf,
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
fn emitter_for(
    lang: &str,
    host: Host,
    krate: &Path,
    root: &Path,
) -> anyhow::Result<Box<dyn Emitter>> {
    if host == Host::Browser && lang != "typescript" {
        bail!("the browser host emits typescript only, not {lang}");
    }
    match lang {
        "kotlin" => Ok(Box::new(kotlin::Kotlin::new(
            api_bones_sdk_gen::features::read_model(krate)?,
            owning_license(root)?,
        ))),
        "typescript" if host == Host::Browser => Ok(Box::new(browser::BrowserEmitter::new(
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
    let emitter = emitter_for(&args.lang, args.host, &args.krate, &args.root)?;
    execute(emitter.as_ref(), args)
}

/// The members files a run reads: `given`, or every
/// `docs/sdkspec-*.members.toml` when none is.
///
/// # Errors
/// When the default directory cannot be read.
fn members_files(given: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    if !given.is_empty() {
        return Ok(given.to_vec());
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir("docs")
        .context("cannot read docs/")?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("sdkspec-") && name.ends_with(".members.toml"))
        })
        .collect();
    found.sort();
    Ok(found)
}

/// The native members read from `fallback` when it exists, its text added to
/// `texts`; `None` otherwise.
///
/// # Errors
/// When the file exists but cannot be read or loaded.
fn browser_fallback(fallback: &Path, texts: &mut Vec<String>) -> anyhow::Result<Option<Members>> {
    if !fallback.exists() {
        return Ok(None);
    }
    texts.push(
        std::fs::read_to_string(fallback)
            .with_context(|| format!("cannot read {}", fallback.display()))?,
    );
    Ok(Some(Members::load(fallback)?))
}

/// The rows of the host members file `path` a suite for `host` renders: the
/// `host.*` rows for every host, the `browser.*` rows for the browser only.
/// None when the file does not exist.
///
/// # Errors
/// When the file exists but cannot be read or is not a members file.
fn host_members(path: &Path, host: Host) -> anyhow::Result<Option<Members>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut members = Members::load(path)?;
    if host != Host::Browser {
        members.drop_rows("browser.");
    }
    Ok(Some(members))
}

/// Plans the suite, renders it with `emitter` and writes or checks the files.
///
/// # Errors
/// When the members file, a feature or a golden cannot be read or is unsound,
/// the emitter fails, a generated path escapes the generated directory or
/// repeats, a file cannot be written, or `--check` finds drift.
pub(crate) fn execute(emitter: &dyn Emitter, args: &TestsArgs) -> anyhow::Result<()> {
    let paths = members_files(&args.members)?;
    let mut texts = Vec::new();
    let mut native = None;
    for path in &paths {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        if native.is_none() && Members::is_native_surface(&text) {
            native = Some(Members::load(path)?);
        }
        texts.push(text);
    }
    if native.is_none() && args.host == Host::Browser {
        native = browser_fallback(Path::new(NATIVE_MEMBERS), &mut texts)?;
    }
    let mut members = native.context("no members file declares the sdk-call surface")?;
    if args.object_members.exists() {
        members.add(Members::load(&args.object_members)?);
    }
    if args.fleet_members.exists() {
        members.add(Members::load(&args.fleet_members)?);
    }
    if args.catalog_members.exists() {
        members.add(Members::load(&args.catalog_members)?);
    }
    if args.module_members.exists() {
        members.add(Members::load(&args.module_members)?);
    }
    if let Some(host) = host_members(&args.host_members, args.host)? {
        members.add(host);
    }
    let features = args.root.join("features");
    let source = suite::ScopeSource {
        spec_md: std::fs::read_to_string(&args.spec)
            .with_context(|| format!("cannot read {}", args.spec.display()))?,
        members: texts,
        contract_dir: features.to_string_lossy().replace('\\', "/"),
        model: emitter.model().cloned().unwrap_or_default(),
        catalogs: suite::read_catalogs(&args.krate)?,
    };
    let suite = suite::load(
        &features,
        &args.root.join("golden"),
        &members,
        emitter.target(),
        &source,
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
    use super::members::Cell;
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
        let spec = tmp.0.join("SPEC.md");
        std::fs::write(
            &spec,
            format!(
                "sdk_surfaces:\n  sdk-call:\n    contract: {}/features/f.feature\n    targets:\n      rust:\n        delivery: package\n      kotlin:\n        delivery: package\n",
                root.display()
            ),
        )
        .expect("spec");
        TestsArgs {
            lang: "kotlin".into(),
            check: false,
            root,
            members: vec![members],
            spec,
            object_members: tmp.0.join("absent-object-members.toml"),
            fleet_members: tmp.0.join("absent-fleet-members.toml"),
            catalog_members: tmp.0.join("absent-catalog-members.toml"),
            module_members: tmp.0.join("absent-module-members.toml"),
            host: Host::Native,
            host_members: tmp.0.join("absent-host-members.toml"),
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
        let args = no_emitter_args();
        let error = run(&args).expect_err("no emitter");
        assert!(error.to_string().contains("no emitter for cobol"));
    }

    #[test]
    fn the_browser_host_refuses_a_language_other_than_typescript() {
        let args = TestsArgs {
            lang: "kotlin".into(),
            host: Host::Browser,
            ..no_emitter_args()
        };
        let error = run(&args).expect_err("kotlin has no browser host");
        assert!(
            error.to_string().contains("typescript only, not kotlin"),
            "{error}"
        );
    }

    fn no_emitter_args() -> TestsArgs {
        TestsArgs {
            lang: "cobol".into(),
            check: false,
            root: PathBuf::from("r"),
            members: vec![PathBuf::from("m")],
            spec: PathBuf::from("s"),
            object_members: PathBuf::from("o"),
            fleet_members: PathBuf::from("f"),
            catalog_members: PathBuf::from("c"),
            module_members: PathBuf::from("m"),
            host: Host::Native,
            host_members: PathBuf::from("h"),
            krate: PathBuf::from("k"),
        }
    }

    #[test]
    fn the_browser_fallback_loads_the_native_members_and_their_text() {
        let tmp = Tmp::new();
        let file = tmp.0.join("native.toml");
        std::fs::write(&file, MEMBERS).expect("members");
        let mut texts = Vec::new();
        let loaded = browser_fallback(&file, &mut texts).expect("loads");
        assert!(loaded.is_some());
        assert_eq!(texts, vec![MEMBERS.to_owned()]);
        let mut none = Vec::new();
        let absent = browser_fallback(&tmp.0.join("absent.toml"), &mut none).expect("absent");
        assert!(absent.is_none() && none.is_empty());
    }

    #[test]
    fn host_members_are_read_under_every_host() {
        let tmp = Tmp::new();
        let mut args = project(&tmp);
        args.host_members = tmp.0.join("host.toml");
        std::fs::write(&args.host_members, "not toml [").expect("host members");
        for host in [Host::Native, Host::Browser] {
            args.host = host;
            let error = execute(&fake(vec![("A.kt", "a")]), &args).expect_err("joined and unsound");
            assert!(error.to_string().contains("host.toml"), "{error:#}");
        }
    }

    const HOST_MEMBERS: &str = include_str!("../../../docs/sdkspec-browser-host.members.toml");

    #[test]
    fn a_native_target_resolves_the_host_rows_and_not_the_browser_rows() {
        let tmp = Tmp::new();
        let file = tmp.0.join("host.toml");
        std::fs::write(&file, HOST_MEMBERS).expect("host members");
        let native = host_members(&file, Host::Native)
            .expect("loads")
            .expect("exists");
        assert!(matches!(
            native.cell("typescript", "host.bare"),
            Cell::Locked { .. }
        ));
        assert!(matches!(
            native.cell("kotlin", "host.remember"),
            Cell::Locked { .. }
        ));
        assert_eq!(native.cell("typescript", "browser.recall"), Cell::Missing);
        let browser = host_members(&file, Host::Browser)
            .expect("loads")
            .expect("exists");
        assert!(matches!(
            browser.cell("typescript", "browser.recall"),
            Cell::Locked { .. }
        ));
        assert!(matches!(
            browser.cell("typescript", "host.bare"),
            Cell::Locked { .. }
        ));
        assert!(
            host_members(&tmp.0.join("absent.toml"), Host::Native)
                .expect("absent")
                .is_none()
        );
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
        args.members = vec![tmp.0.join("absent.toml")];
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

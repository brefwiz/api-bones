// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `wrapper build-ts`: the wasm build of a Layer 2 crate, its wasm-bindgen
//! glue, the generated TypeScript sources and the compiled package.
//!
//! The wasm is built for `wasm32-unknown-unknown` with the crate's `wasm`
//! and `sdk-all` features, so every client the package declares is exported,
//! under the generator's own size profile ([`WASM_PROFILE`]), bound with
//! `wasm-bindgen --target web --weak-refs` and shrunk with `wasm-opt -Oz`; no
//! `wasm-pack` is involved. The library is compiled as a `cdylib` by
//! `cargo rustc --crate-type`, so the crate's manifest need declare no
//! `crate-type`; one it does declare is overridden for this build, which also
//! lets the profile's LTO apply where an `rlib` would turn it off. The profile
//! travels as `--config` arguments, so
//! the consumer's own profiles are never read or changed, and the module that
//! ships is the module the size probe measures.
//!
//! An export behind `#[cfg(feature = "...")]` is no part of the package: a
//! second module with those features on and its sources go to `test-only/`,
//! which no `files` or `exports` entry reaches. A published module that
//! carries one fails the build. That second module never ships, so it is built
//! unoptimised ([`WASM_TEST_ONLY_PROFILE`], no `wasm-opt`), and
//! `--published-only` leaves it out.
//!
//! The SHA-256 of the module as `wasm-opt` leaves it is stamped into the
//! generated `init.ts`; the loader reads no digest of its own except when the
//! run collects evidence.
//!
//! The built module and glue are held to the sizes the package records in
//! `sdk-size.json`.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};

use crate::size;
use crate::wrapper_common::Contract;
use crate::wrapper_files;
use crate::wrapper_package;
use crate::wrapper_ts::{self, SOURCE_DIR, TEST_ONLY_DIR};

/// The cargo profile the wasm is built under.
pub const WASM_PROFILE_NAME: &str = "api-bones-wasm";

/// The settings of [`WASM_PROFILE_NAME`], as the `--config` values cargo takes:
/// release, optimised for size, one codegen unit, fat LTO, abort on panic,
/// stripped. `tools/wasm-size-probe/build-report.sh` repeats them; a test pins
/// the two together.
pub const WASM_PROFILE: [&str; 6] = [
    "profile.api-bones-wasm.inherits=\"release\"",
    "profile.api-bones-wasm.opt-level=\"z\"",
    "profile.api-bones-wasm.lto=\"fat\"",
    "profile.api-bones-wasm.codegen-units=1",
    "profile.api-bones-wasm.panic=\"abort\"",
    "profile.api-bones-wasm.strip=true",
];

/// The cargo profile the test-only module is built under.
pub const WASM_TEST_ONLY_PROFILE_NAME: &str = "api-bones-wasm-test-only";

/// The settings of [`WASM_TEST_ONLY_PROFILE_NAME`]: behaving as release does,
/// with no optimisation and no LTO, since the module never ships.
pub const WASM_TEST_ONLY_PROFILE: [&str; 6] = [
    "profile.api-bones-wasm-test-only.inherits=\"release\"",
    "profile.api-bones-wasm-test-only.opt-level=0",
    "profile.api-bones-wasm-test-only.lto=\"off\"",
    "profile.api-bones-wasm-test-only.codegen-units=16",
    "profile.api-bones-wasm-test-only.panic=\"abort\"",
    "profile.api-bones-wasm-test-only.strip=true",
];

/// How a module is compiled.
struct Profile {
    name: &'static str,
    settings: &'static [&'static str],
    /// Whether `wasm-opt -Oz` runs over the bound module.
    shrink: bool,
}

/// The module the package ships.
const PUBLISHED: Profile = Profile {
    name: WASM_PROFILE_NAME,
    settings: &WASM_PROFILE,
    shrink: true,
};

/// The module of the test-only entry.
const TEST_ONLY: Profile = Profile {
    name: WASM_TEST_ONLY_PROFILE_NAME,
    settings: &WASM_TEST_ONLY_PROFILE,
    shrink: false,
};

/// The features rustc's `wasm32-unknown-unknown` output uses; `wasm-opt`
/// rejects the module at validation without them.
pub const WASM_OPT_FEATURES: [&str; 7] = [
    "--enable-bulk-memory",
    "--enable-bulk-memory-opt",
    "--enable-sign-ext",
    "--enable-nontrapping-float-to-int",
    "--enable-mutable-globals",
    "--enable-reference-types",
    "--enable-multivalue",
];

/// One external command of the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What the step is, named in its failure.
    pub what: &'static str,
    pub program: &'static str,
    pub args: Vec<OsString>,
    /// Where the command runs; the current directory when `None`.
    pub dir: Option<PathBuf>,
}

/// Where the build's external commands run: the toolchain of the machine, or
/// a record of them.
pub trait Tools {
    /// Runs `step`, failing with its name when it does not succeed.
    ///
    /// # Errors
    ///
    /// A command that cannot start or does not succeed.
    fn run(&self, step: &Step) -> anyhow::Result<()>;

    /// The bytes of the file at `path`, which a step wrote.
    ///
    /// # Errors
    ///
    /// A file that cannot be read.
    fn read(&self, path: &Path) -> anyhow::Result<Vec<u8>>;

    /// Replaces the file at `path` with `bytes`.
    ///
    /// # Errors
    ///
    /// A file that cannot be written.
    fn write(&self, path: &Path, bytes: &[u8]) -> anyhow::Result<()>;
}

/// The toolchain installed on this machine.
pub struct System;

impl Tools for System {
    fn run(&self, step: &Step) -> anyhow::Result<()> {
        let mut command = Command::new(step.program);
        command.args(&step.args);
        if let Some(dir) = &step.dir {
            command.current_dir(dir);
        }
        run(&mut command, step.what)
    }

    fn read(&self, path: &Path) -> anyhow::Result<Vec<u8>> {
        std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        std::fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
    }
}

/// The lowercase hexadecimal SHA-256 of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// Runs `command`, failing with its name when it does not succeed.
fn run(command: &mut Command, what: &str) -> anyhow::Result<()> {
    let status = command
        .status()
        .with_context(|| format!("cannot start {what}"))?;
    ensure!(status.success(), "{what} exited with {status}");
    Ok(())
}

/// The `buf generate` template that writes the protobuf-es messages of the
/// descriptor set into the directory the generated sources import them from.
/// Their imports of each of [`wrapper_ts::RUNTIME_PROTOS`] are rewritten to the
/// runtime package.
const PROTOC_GEN_ES_TEMPLATE: &str = r#"{"version":"v2","plugins":[{"local":"./node_modules/.bin/protoc-gen-es","out":"src/generated/proto","opt":["target=ts","import_extension=js","rewrite_imports=./bones/v1/annotations_pb.js:@brefwiz/api-bones-sdk-runtime","rewrite_imports=./bones/v1/errors_pb.js:@brefwiz/api-bones-sdk-runtime","rewrite_imports=./bones/v1/pagination_pb.js:@brefwiz/api-bones-sdk-runtime","rewrite_imports=./bones/v1/plan_requirement_pb.js:@brefwiz/api-bones-sdk-runtime"]}]}"#;

/// `buf generate` arguments that skip the files of [`wrapper_ts::RUNTIME_PROTOS`]:
/// the runtime package ships their output, so the package writes no copy.
fn runtime_proto_exclusions() -> impl Iterator<Item = OsString> {
    wrapper_ts::RUNTIME_PROTOS
        .iter()
        .flat_map(|proto| [OsString::from("--exclude-path"), OsString::from(*proto)])
}

/// The descriptor set a build runs on: the contract read from it, and its
/// absolute path for the protobuf-es generation.
pub struct Descriptors<'a> {
    pub contract: &'a Contract,
    pub path: &'a Path,
}

/// Builds the package of `krate` into `out` with the toolchain of this
/// machine; `published_only` leaves the test-only entry out.
///
/// # Errors
///
/// A step that cannot start or does not succeed, or a SPEC the sources do not
/// satisfy, or a descriptor set that does not declare the messages the
/// exports cross as.
pub fn run_build(
    spec: &Path,
    krate: &Path,
    out: &Path,
    target_dir: &Path,
    descriptor: &Path,
    published_only: bool,
) -> anyhow::Result<()> {
    let contract = Contract::read(descriptor)?;
    let descriptor = std::path::absolute(descriptor)?;
    build(
        &System,
        spec,
        krate,
        out,
        target_dir,
        &Descriptors {
            contract: &contract,
            path: &descriptor,
        },
        published_only,
    )
}

/// The glue as wasm-bindgen wrote it, made droppable by a bundler, so a class a
/// page does not import goes with its finalizer registry: `[Symbol.dispose]`,
/// assigned to the prototype after the class, is declared in the class body,
/// and the registry's construction is marked pure.
fn droppable(glue: &str) -> anyhow::Result<String> {
    let mut disposable = BTreeSet::new();
    let mut kept = Vec::new();
    for line in glue.split_inclusive('\n') {
        match disposed_class(line.trim_end()) {
            Some(class) => {
                disposable.insert(class);
            }
            None => kept.push(line),
        }
    }
    let mut out = String::with_capacity(glue.len());
    for line in kept {
        out.push_str(&line.replace(
            ": new FinalizationRegistry(",
            ": /*#__PURE__*/ new FinalizationRegistry(",
        ));
        let declared = line
            .trim_end()
            .trim_start_matches("export ")
            .strip_prefix("class ")
            .and_then(|rest| rest.strip_suffix(" {"));
        if declared.is_some_and(|class| disposable.remove(class)) {
            out.push_str("    [Symbol.dispose]() { this.free(); }\n");
        }
    }
    ensure!(
        disposable.is_empty(),
        "the glue disposes of classes it does not declare: {}",
        disposable.into_iter().collect::<Vec<_>>().join(", ")
    );
    Ok(out)
}

/// The class whose `[Symbol.dispose]` `line` assigns after its declaration.
fn disposed_class(line: &str) -> Option<&str> {
    let (class, assigned) = line
        .strip_prefix("if (Symbol.dispose) ")?
        .split_once(".prototype[Symbol.dispose] = ")?;
    (assigned.strip_suffix(".prototype.free;") == Some(class)).then_some(class)
}

/// Compiles the wasm module of `krate` under `profile` with `features` on,
/// binds it into `source` and shrinks it when the profile says so; answers the
/// digest of the module.
fn module(
    tools: &dyn Tools,
    krate: &Path,
    target_dir: &Path,
    glue: &str,
    profile: &Profile,
    features: &str,
    source: &Path,
) -> anyhow::Result<String> {
    tools.run(&Step {
        what: "cargo build for wasm32",
        program: "cargo",
        args: [
            "rustc",
            "--lib",
            "--crate-type",
            "cdylib",
            "--profile",
            profile.name,
        ]
        .into_iter()
        .chain(
            profile
                .settings
                .iter()
                .copied()
                .flat_map(|setting| ["--config", setting]),
        )
        .chain([
            "--target",
            "wasm32-unknown-unknown",
            "--features",
            features,
            "--manifest-path",
        ])
        .map(OsString::from)
        .chain([
            krate.join("Cargo.toml").into_os_string(),
            "--target-dir".into(),
            target_dir.as_os_str().to_owned(),
        ])
        .collect(),
        dir: None,
    })?;
    let wasm = target_dir
        .join("wasm32-unknown-unknown")
        .join(profile.name)
        .join(format!("{glue}.wasm"));
    tools.run(&Step {
        what: "wasm-bindgen",
        program: "wasm-bindgen",
        args: vec![
            OsString::from("--target"),
            OsString::from("web"),
            OsString::from("--weak-refs"),
            OsString::from("--out-name"),
            OsString::from(glue),
            OsString::from("--out-dir"),
            source.to_owned().into_os_string(),
            wasm.into_os_string(),
        ],
        dir: None,
    })?;
    let script = source.join(format!("{glue}.js"));
    let written = String::from_utf8(tools.read(&script)?).context("the glue is not UTF-8")?;
    tools.write(&script, droppable(&written)?.as_bytes())?;
    let bound = source.join(format!("{glue}_bg.wasm"));
    if profile.shrink {
        shrink(tools, &bound)?;
    }
    Ok(sha256_hex(&tools.read(&bound)?))
}

/// Shrinks the module at `bound` in place. A missing wasm-opt is a failed
/// build, never a skipped step: the module that ships is the one the size probe
/// built.
fn shrink(tools: &dyn Tools, bound: &Path) -> anyhow::Result<()> {
    tools.run(&Step {
        what: "wasm-opt",
        program: "wasm-opt",
        args: ["-Oz"]
            .into_iter()
            .chain(WASM_OPT_FEATURES)
            .map(OsString::from)
            .chain([
                bound.as_os_str().to_owned(),
                OsString::from("-o"),
                bound.as_os_str().to_owned(),
            ])
            .collect(),
        dir: None,
    })
}

/// Builds the package of `krate` into `out`, running every external command
/// through `tools`. The SPEC is read before any command runs, and a failing
/// step stops the build.
///
/// # Errors
///
/// As [`run_build`].
pub fn build(
    tools: &dyn Tools,
    spec: &Path,
    krate: &Path,
    out: &Path,
    target_dir: &Path,
    descriptors: &Descriptors,
    published_only: bool,
) -> anyhow::Result<()> {
    let Descriptors { contract, path } = descriptors;
    let mut package = wrapper_package::package_of(spec, krate, out)?;
    let glue = package.crate_name.replace('-', "_");
    package.wasm_sha256 = module(
        tools,
        krate,
        target_dir,
        &glue,
        &PUBLISHED,
        "wasm,sdk-all",
        &out.join(SOURCE_DIR),
    )?;
    let model = crate::features::read_supported_model(krate)?;
    // The module and its declarations ship as built, so they are read as built.
    let mut exports = model.clients.iter().flat_map(|client| &client.exports);
    if exports.any(|export| export.gate.is_some()) {
        for name in [format!("{glue}.js"), format!("{glue}.d.ts")] {
            let bytes = tools.read(&out.join(SOURCE_DIR).join(&name))?;
            let text = String::from_utf8_lossy(&bytes);
            wrapper_ts::refuse_leak(&model, &package.service, [(name.as_str(), text.as_ref())])?;
        }
    }
    wrapper_files::write(out, &wrapper_ts::generate(&model, &package, contract)?)?;
    ensure!(
        out.join("package-lock.json").is_file(),
        "{} has no package-lock.json; run `npm install --package-lock-only` there and commit it",
        out.display()
    );
    tools.run(&Step {
        what: "npm ci",
        program: "npm",
        args: ["ci", "--ignore-scripts", "--no-audit", "--no-fund"]
            .into_iter()
            .map(OsString::from)
            .collect(),
        dir: Some(out.to_owned()),
    })?;
    tools.run(&Step {
        what: "protoc-gen-es",
        program: "./node_modules/.bin/buf",
        args: vec![
            OsString::from("generate"),
            path.as_os_str().to_owned(),
            OsString::from("--template"),
            OsString::from(PROTOC_GEN_ES_TEMPLATE),
        ]
        .into_iter()
        .chain(runtime_proto_exclusions())
        .collect(),
        dir: Some(out.to_owned()),
    })?;
    tools.run(&Step {
        what: "npm run build",
        program: "npm",
        args: vec![OsString::from("run"), OsString::from("build")],
        dir: Some(out.to_owned()),
    })?;
    let gates: BTreeSet<String> = package
        .spec
        .scope_test_only(&model)
        .clients
        .iter()
        .flat_map(|client| &client.exports)
        .filter_map(|export| export.gate.clone())
        .collect();
    if !published_only && !gates.is_empty() {
        let features = gates.iter().fold("wasm,sdk-all".to_owned(), |all, gate| {
            format!("{all},{gate}")
        });
        package.wasm_sha256 = module(
            tools,
            krate,
            target_dir,
            &glue,
            &TEST_ONLY,
            &features,
            &out.join(TEST_ONLY_DIR).join(SOURCE_DIR),
        )?;
        let files = wrapper_ts::generate_test_only(&model, &package, contract)?;
        compile_test_only(tools, out, &glue, path, &files)?;
    }
    // Last, so a size refusal still leaves the whole package built.
    hold_to_record(tools, out, &glue, &package.crate_name)
}

/// Holds the published module and glue of the package at `out` to the sizes it
/// records, and reports every size.
fn hold_to_record(
    tools: &dyn Tools,
    out: &Path,
    glue: &str,
    crate_name: &str,
) -> anyhow::Result<()> {
    let source = out.join(SOURCE_DIR);
    let measured = size::document_of(
        &tools.read(&source.join(format!("{glue}_bg.wasm")))?,
        &tools.read(&source.join(format!("{glue}.js")))?,
        &source,
        crate_name,
    )?;
    size::check(out, &measured)?;
    eprint!("{measured}");
    Ok(())
}

/// Writes `files`, the sources of the test-only entry of the package at `out`,
/// and compiles them over the module already bound beside them.
fn compile_test_only(
    tools: &dyn Tools,
    out: &Path,
    glue: &str,
    descriptor: &Path,
    files: &[wrapper_files::File],
) -> anyhow::Result<()> {
    wrapper_files::write(&out.join(TEST_ONLY_DIR), files)?;
    tools.run(&Step {
        what: "protoc-gen-es of the test-only entry",
        program: "./node_modules/.bin/buf",
        args: vec![
            OsString::from("generate"),
            descriptor.as_os_str().to_owned(),
            OsString::from("--template"),
            OsString::from(PROTOC_GEN_ES_TEMPLATE),
            OsString::from("--output"),
            OsString::from(TEST_ONLY_DIR),
        ]
        .into_iter()
        .chain(runtime_proto_exclusions())
        .collect(),
        dir: Some(out.to_owned()),
    })?;
    tools.run(&Step {
        what: "the package version of the test-only entry",
        program: "node",
        args: vec![
            OsString::from("-e"),
            OsString::from(wrapper_ts::package_version_script(&format!(
                "{TEST_ONLY_DIR}/"
            ))),
        ],
        dir: Some(out.to_owned()),
    })?;
    tools.run(&Step {
        what: "tsc of the test-only entry",
        program: "./node_modules/.bin/tsc",
        args: vec![
            OsString::from("-p"),
            OsString::from(format!("{TEST_ONLY_DIR}/tsconfig.json")),
        ],
        dir: Some(out.to_owned()),
    })?;
    tools.run(&Step {
        what: "the module of the test-only entry",
        program: "node",
        args: vec![
            OsString::from("-e"),
            OsString::from(wrapper_ts::copy_module_script(
                &format!("{TEST_ONLY_DIR}/"),
                glue,
            )),
        ],
        dir: Some(out.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "api-bones-sdk-gen-build-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The bytes the recorded `wasm-opt` is taken to have written.
    const OPTIMISED: &[u8] = b"optimised module";

    /// Records every step; fails the one named `fail_on`. It reads back
    /// [`OPTIMISED`] for any path, so no step needs a real module.
    struct Recorder {
        steps: RefCell<Vec<Step>>,
        fail_on: Option<&'static str>,
        read: RefCell<Vec<PathBuf>>,
        /// What the wasm-bindgen declarations read as.
        declarations: &'static str,
    }

    impl Recorder {
        fn new(fail_on: Option<&'static str>) -> Self {
            Self {
                steps: RefCell::default(),
                fail_on,
                read: RefCell::default(),
                declarations: "",
            }
        }

        fn whats(&self) -> Vec<&'static str> {
            self.steps.borrow().iter().map(|step| step.what).collect()
        }
    }

    impl Tools for Recorder {
        fn run(&self, step: &Step) -> anyhow::Result<()> {
            self.steps.borrow_mut().push(step.clone());
            ensure!(self.fail_on != Some(step.what), "{} failed", step.what);
            Ok(())
        }

        fn read(&self, path: &Path) -> anyhow::Result<Vec<u8>> {
            self.read.borrow_mut().push(path.to_owned());
            if path.extension().is_some_and(|extension| extension == "ts") {
                return Ok(self.declarations.as_bytes().to_vec());
            }
            Ok(OPTIMISED.to_vec())
        }

        fn write(&self, _path: &Path, _bytes: &[u8]) -> anyhow::Result<()> {
            Ok(())
        }
    }

    /// The generator replaced the tracked manifest with the one it writes.
    fn written(out: &Path) -> bool {
        std::fs::read_to_string(out.join("package.json"))
            .is_ok_and(|text| text.contains("\"version\""))
    }

    /// A lockfile, and the size record of what the recorded tools read back.
    fn with_lockfile(out: &Path) {
        std::fs::create_dir_all(out.join(SOURCE_DIR)).expect("a directory");
        std::fs::write(out.join("package-lock.json"), "").expect("a lockfile");
        let source = out.join("measured");
        std::fs::create_dir_all(&source).expect("a directory");
        std::fs::write(source.join("a.ts"), "").expect("a source");
        let record =
            size::document_of(OPTIMISED, OPTIMISED, &source, "recorded").expect("a document");
        std::fs::remove_dir_all(&source).expect("cleaned");
        size::record(out, &record).expect("a record");
    }

    /// A git work tree at `out` that tracks the `package.json` of the test
    /// service wrapper, the way the repository does.
    fn track_manifest(out: &Path) {
        std::fs::create_dir_all(out).expect("a directory");
        std::fs::write(
            out.join("package.json"),
            "{\"name\":\"@brefwiz/api-bones-test-service-sdk\"}",
        )
        .expect("a manifest");
        for args in [["init", "-q"], ["add", "package.json"]] {
            let status = Command::new("git")
                .arg("-C")
                .arg(out)
                .args(args)
                .status()
                .expect("git runs");
            assert!(status.success(), "git {args:?}");
        }
    }

    fn build_with(tools: &Recorder, out: &Path) -> anyhow::Result<()> {
        track_manifest(out);
        build_untracked(tools, out)
    }

    fn build_untracked(tools: &Recorder, out: &Path) -> anyhow::Result<()> {
        build(
            tools,
            &repo().join("SPEC.md"),
            &repo().join("tests/l2"),
            out,
            Path::new("/target"),
            &Descriptors {
                contract: &crate::wrapper_common::testkit::contract(),
                path: Path::new("/descriptor.binpb"),
            },
            false,
        )
    }

    /// Builds a Layer 2 crate outside this workspace with one export behind the
    /// feature `seed`, answering the build and its output directory.
    fn build_gated(
        tools: &Recorder,
        name: &str,
        published_only: bool,
    ) -> (anyhow::Result<()>, PathBuf) {
        let root = scratch(name);
        let (krate, out) = (root.join("krate"), root.join("out"));
        std::fs::create_dir_all(krate.join("src")).expect("a crate");
        with_lockfile(&out);
        for (path, text) in [
            (
                krate.join("Cargo.toml"),
                "[package]\nname = \"seeded\"\nversion = \"0.0.0\"\nedition = \"2024\"\nlicense = \"MIT\"\npublish = false\n\n[features]\nseed = []\nwasm = []\n\n[workspace]\n",
            ),
            (
                krate.join("src/lib.rs"),
                "#[client(surface = \"s\")]\nimpl Widgets {\n    #[export(sync)]\n    pub fn label(&self) -> String { body() }\n    #[cfg(feature = \"seed\")]\n    #[export(sync, test_only)]\n    pub fn seed_state(&self) -> String { body() }\n}\n",
            ),
            (
                root.join("SPEC.md"),
                "---\nservice: svc\nsdk_surfaces:\n  s:\n    targets:\n      typescript:\n        packages: [\"@x/y\"]\n---\n",
            ),
            (out.join("package.json"), "{\"name\":\"@x/y\"}"),
        ] {
            std::fs::write(path, text).expect("a file");
        }
        crate::wrapper_common::testkit::lock(&krate);
        for args in [["init", "-q"], ["add", "package.json"]] {
            let status = Command::new("git")
                .arg("-C")
                .arg(&out)
                .args(args)
                .status()
                .expect("git runs");
            assert!(status.success(), "git {args:?}");
        }
        let built = build(
            tools,
            &root.join("SPEC.md"),
            &krate,
            &out,
            Path::new("/target"),
            &Descriptors {
                contract: &crate::wrapper_common::testkit::contract(),
                path: Path::new("/descriptor.binpb"),
            },
            published_only,
        );
        (built, out)
    }

    #[test]
    fn a_gated_export_is_built_into_the_test_only_entry() {
        let tools = Recorder::new(None);
        let (built, out) = build_gated(&tools, "gated", false);
        built.expect("the build");
        let features: Vec<String> = tools
            .steps
            .borrow()
            .iter()
            .filter(|step| step.what == "cargo build for wasm32")
            .filter_map(|step| {
                let at = step.args.iter().position(|arg| arg == "--features")?;
                step.args.get(at + 1)?.to_str().map(str::to_owned)
            })
            .collect();
        assert_eq!(features, ["wasm,sdk-all", "wasm,sdk-all,seed"]);
        assert_eq!(
            tools.whats()[tools.whats().len() - 4..],
            [
                "protoc-gen-es of the test-only entry",
                "the package version of the test-only entry",
                "tsc of the test-only entry",
                "the module of the test-only entry",
            ]
        );
        let generate = tools
            .steps
            .borrow()
            .iter()
            .find(|step| step.what == "protoc-gen-es of the test-only entry")
            .map(|step| (step.program, step.dir.clone(), step.args.clone()))
            .expect("the test-only protoc-gen-es");
        assert_eq!(generate.0, "./node_modules/.bin/buf");
        assert_eq!(generate.1.as_deref(), Some(out.as_path()));
        assert_eq!(
            generate.2,
            [
                "generate",
                "/descriptor.binpb",
                "--template",
                PROTOC_GEN_ES_TEMPLATE,
                "--output",
                TEST_ONLY_DIR,
                "--exclude-path",
                "bones/v1/annotations.proto",
                "--exclude-path",
                "bones/v1/errors.proto",
                "--exclude-path",
                "bones/v1/pagination.proto",
                "--exclude-path",
                "bones/v1/plan_requirement.proto"
            ]
            .map(OsString::from)
        );
        let client = |root: &Path| {
            std::fs::read_to_string(root.join(SOURCE_DIR).join("client.ts")).expect("a client")
        };
        assert!(!client(&out).contains("__seed_state"));
        assert!(client(&out.join(TEST_ONLY_DIR)).contains("__seed_state"));
        let manifest = std::fs::read_to_string(out.join("package.json")).expect("a manifest");
        assert!(!manifest.contains(TEST_ONLY_DIR), "{manifest}");
    }

    #[test]
    fn a_published_module_that_carries_a_gated_export_fails_the_build() {
        let tools = Recorder {
            declarations: "export function svc__Widgets__seed_state(): string;",
            ..Recorder::new(None)
        };
        let (built, out) = build_gated(&tools, "leaked", false);
        let refused = built.expect_err("leaked").to_string();
        assert!(refused.contains("`svc__Widgets__seed_state`"), "{refused}");
        assert!(!out.join(SOURCE_DIR).join("client.ts").exists());
    }

    #[test]
    fn a_published_only_build_of_a_gated_crate_runs_one_cargo_build() {
        let tools = Recorder::new(None);
        let (built, out) = build_gated(&tools, "published-only", true);
        built.expect("the build");
        assert_eq!(
            tools.whats(),
            [
                "cargo build for wasm32",
                "wasm-bindgen",
                "wasm-opt",
                "npm ci",
                "protoc-gen-es",
                "npm run build",
            ]
        );
        assert!(!out.join(TEST_ONLY_DIR).exists());
    }

    #[test]
    fn a_published_only_build_still_refuses_a_leak() {
        let tools = Recorder {
            declarations: "export function svc__Widgets__seed_state(): string;",
            ..Recorder::new(None)
        };
        let (built, _) = build_gated(&tools, "published-only-leaked", true);
        let refused = built.expect_err("leaked").to_string();
        assert!(refused.contains("`svc__Widgets__seed_state`"), "{refused}");
    }

    #[test]
    fn only_the_published_module_is_optimised() {
        let tools = Recorder::new(None);
        let (built, _) = build_gated(&tools, "profiles", false);
        built.expect("the build");
        let steps = tools.steps.borrow();
        let builds: Vec<Vec<String>> = steps
            .iter()
            .filter(|step| step.what == "cargo build for wasm32")
            .map(|step| {
                step.args
                    .iter()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect()
            })
            .collect();
        assert_eq!(builds.len(), 2);
        for (build, (name, settings)) in builds.iter().zip([
            (WASM_PROFILE_NAME, WASM_PROFILE),
            (WASM_TEST_ONLY_PROFILE_NAME, WASM_TEST_ONLY_PROFILE),
        ]) {
            assert!(build.windows(2).any(|pair| pair == ["--profile", name]));
            for setting in settings {
                assert!(build.contains(&setting.to_owned()), "{setting}");
            }
        }
        let shrunk: Vec<&OsString> = steps
            .iter()
            .filter(|step| step.what == "wasm-opt")
            .filter_map(|step| step.args.last())
            .collect();
        assert_eq!(shrunk.len(), 1);
        assert!(
            !Path::new(shrunk[0])
                .components()
                .any(|part| part.as_os_str() == TEST_ONLY_DIR)
        );
    }

    #[test]
    fn the_glue_declares_dispose_in_the_class_and_marks_its_registry_pure() {
        let written = "export class a__B {\n    free() {}\n}\nif (Symbol.dispose) a__B.prototype[Symbol.dispose] = a__B.prototype.free;\n\nclass C {\n}\nconst a__BFinalization = (typeof FinalizationRegistry === 'undefined')\n    ? { register: () => {}, unregister: () => {} }\n    : new FinalizationRegistry(ptr => wasm.__wbg_b_free(ptr, 1));\n";
        assert_eq!(
            droppable(written).expect("glue"),
            "export class a__B {\n    [Symbol.dispose]() { this.free(); }\n    free() {}\n}\n\nclass C {\n}\nconst a__BFinalization = (typeof FinalizationRegistry === 'undefined')\n    ? { register: () => {}, unregister: () => {} }\n    : /*#__PURE__*/ new FinalizationRegistry(ptr => wasm.__wbg_b_free(ptr, 1));\n"
        );
    }

    #[test]
    fn a_dispose_of_a_class_the_glue_does_not_declare_fails_the_build() {
        let refused = droppable(
            "if (Symbol.dispose) Gone.prototype[Symbol.dispose] = Gone.prototype.free;\n",
        )
        .expect_err("no class");
        assert!(refused.to_string().ends_with(": Gone"), "{refused}");
    }

    #[test]
    fn the_system_writes_a_file_and_names_one_it_cannot() {
        let dir = scratch("write");
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("glue.js");
        System.write(&file, b"glue").expect("written");
        assert_eq!(System.read(&file).expect("read"), b"glue");
        let refused = System.write(&dir, b"glue").expect_err("a directory");
        assert!(
            refused.to_string().starts_with("cannot write "),
            "{refused}"
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_succeeding_command_passes_and_a_failing_one_names_itself() {
        run(&mut Command::new("true"), "the true tool").expect("exit 0");
        let failed = run(&mut Command::new("false"), "the false tool").expect_err("exit 1");
        assert!(failed.to_string().starts_with("the false tool exited with"));
    }

    #[test]
    fn a_command_that_cannot_start_names_itself() {
        let missing = run(
            &mut Command::new("api-bones-no-such-tool"),
            "the missing tool",
        )
        .expect_err("not installed");
        assert_eq!(missing.to_string(), "cannot start the missing tool");
    }

    #[test]
    fn the_system_runs_a_step_in_its_directory() {
        let dir = scratch("system");
        std::fs::create_dir_all(&dir).expect("a directory");
        let step = |program, dir| Step {
            what: "a tool",
            program,
            args: vec!["-d".into(), ".".into()],
            dir,
        };
        System
            .run(&step("test", Some(dir.clone())))
            .expect("the directory is the working one");
        System.run(&step("test", None)).expect("here");
        assert!(System.run(&step("false", None)).is_err());
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_build_runs_cargo_then_wasm_bindgen_then_writes_then_npm() {
        let out = scratch("steps");
        with_lockfile(&out);
        let tools = Recorder::new(None);
        build_with(&tools, &out).expect("the build");
        assert_eq!(
            tools.whats(),
            [
                "cargo build for wasm32",
                "wasm-bindgen",
                "wasm-opt",
                "npm ci",
                "protoc-gen-es",
                "npm run build",
                "cargo build for wasm32",
                "wasm-bindgen",
                "protoc-gen-es of the test-only entry",
                "the package version of the test-only entry",
                "tsc of the test-only entry",
                "the module of the test-only entry"
            ]
        );
        let steps = tools.steps.borrow();
        let args = |step: &Step| -> Vec<String> {
            step.args
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        };
        let cargo = args(&steps[0]);
        assert_eq!(cargo[..4], ["rustc", "--lib", "--crate-type", "cdylib"]);
        assert!(cargo.contains(&"wasm32-unknown-unknown".to_owned()));
        assert!(cargo.contains(&"/target".to_owned()));
        assert!(
            !cargo.contains(&"--release".to_owned()),
            "the generator's profile, not the consumer's release"
        );
        let profile = cargo
            .iter()
            .position(|arg| arg == "--profile")
            .expect("a profile");
        assert_eq!(cargo[profile + 1], WASM_PROFILE_NAME);
        for setting in WASM_PROFILE {
            assert!(cargo.contains(&setting.to_owned()), "{setting}");
        }
        assert!(cargo.contains(&"wasm,sdk-all".to_owned()));
        assert!(cargo.iter().any(|arg| arg.ends_with("tests/l2/Cargo.toml")));
        let bindgen = args(&steps[1]);
        assert!(bindgen.contains(&"--weak-refs".to_owned()));
        assert_eq!(
            bindgen.last().map(String::as_str),
            Some("/target/wasm32-unknown-unknown/api-bones-wasm/api_bones_test_service_l2.wasm")
        );
        let opt = args(&steps[2]);
        assert_eq!(opt[0], "-Oz");
        for feature in WASM_OPT_FEATURES {
            assert!(opt.contains(&feature.to_owned()), "{feature}");
        }
        let module = opt[opt.len() - 1].clone();
        assert!(
            module.ends_with("api_bones_test_service_l2_bg.wasm"),
            "{module}"
        );
        assert_eq!(
            opt[opt.len() - 3],
            module,
            "wasm-opt rewrites the module in place"
        );
        assert_eq!(opt[opt.len() - 2], "-o");
        assert_eq!(steps[3].dir.as_deref(), Some(out.as_path()));
        assert_eq!(
            args(&steps[3]),
            ["ci", "--ignore-scripts", "--no-audit", "--no-fund"].map(str::to_owned)
        );
        assert_eq!(steps[4].dir.as_deref(), Some(out.as_path()));
        assert_eq!(steps[4].program, "./node_modules/.bin/buf");
        assert_eq!(
            args(&steps[4]),
            [
                "generate",
                "/descriptor.binpb",
                "--template",
                PROTOC_GEN_ES_TEMPLATE,
                "--exclude-path",
                "bones/v1/annotations.proto",
                "--exclude-path",
                "bones/v1/errors.proto",
                "--exclude-path",
                "bones/v1/pagination.proto",
                "--exclude-path",
                "bones/v1/plan_requirement.proto"
            ]
            .map(str::to_owned)
        );
        assert_eq!(steps[5].dir.as_deref(), Some(out.as_path()));
        assert!(out.join(SOURCE_DIR).join("client.ts").is_file());
        assert!(written(&out));
        std::fs::remove_dir_all(&out).expect("cleaned");
    }

    #[test]
    fn the_protobuf_es_template_writes_into_the_directory_the_sources_import() {
        let template: serde_json::Value =
            serde_json::from_str(PROTOC_GEN_ES_TEMPLATE).expect("json");
        let mut opt = vec!["target=ts".to_owned(), "import_extension=js".to_owned()];
        opt.extend(wrapper_ts::RUNTIME_PROTOS.iter().map(|proto| {
            format!(
                "rewrite_imports=./{}_pb.js:{}",
                proto.strip_suffix(".proto").expect("a proto file"),
                wrapper_ts::RUNTIME_PACKAGE
            )
        }));
        assert_eq!(
            template,
            serde_json::json!({
                "version": "v2",
                "plugins": [{
                    "local": "./node_modules/.bin/protoc-gen-es",
                    "out": format!("{SOURCE_DIR}/{}", wrapper_ts::PROTO_DIR),
                    "opt": opt
                }]
            })
        );
    }

    #[test]
    fn a_failing_step_stops_the_build() {
        for (failing, ran) in [
            ("cargo build for wasm32", 1),
            ("wasm-bindgen", 2),
            ("wasm-opt", 3),
            ("npm ci", 4),
            ("protoc-gen-es", 5),
            ("npm run build", 6),
            ("protoc-gen-es of the test-only entry", 9),
            ("the package version of the test-only entry", 10),
            ("tsc of the test-only entry", 11),
            ("the module of the test-only entry", 12),
        ] {
            let out = scratch("failing");
            with_lockfile(&out);
            let tools = Recorder::new(Some(failing));
            let error = build_with(&tools, &out).expect_err(failing);
            assert_eq!(error.to_string(), format!("{failing} failed"));
            assert_eq!(tools.steps.borrow().len(), ran, "{failing}");
            assert_eq!(
                written(&out),
                ran >= 4,
                "{failing}: the sources are written after wasm-opt and before npm ci"
            );
            let _ = std::fs::remove_dir_all(&out);
        }
    }

    #[test]
    fn a_build_without_a_lockfile_stops_before_npm() {
        let out = scratch("no-lockfile");
        let tools = Recorder::new(None);
        let error = build_with(&tools, &out).expect_err("no lockfile");
        assert!(error.to_string().contains("package-lock.json"), "{error}");
        assert_eq!(tools.steps.borrow().len(), 3);
        assert!(written(&out));
        std::fs::remove_dir_all(&out).expect("cleaned");
    }

    #[test]
    fn every_module_is_built_as_a_cdylib_the_manifest_need_not_declare() {
        let tools = Recorder::new(None);
        let (built, out) = build_gated(&tools, "cdylib-at-build", false);
        built.expect("builds");
        let steps = tools.steps.borrow();
        let cargo: Vec<_> = steps
            .iter()
            .filter(|step| step.program == "cargo")
            .collect();
        assert_eq!(cargo.len(), 2, "the published and the test-only module");
        for step in cargo {
            assert_eq!(step.args[..4], ["rustc", "--lib", "--crate-type", "cdylib"]);
        }
        // The opener fixture declares none, so its `build-ts` proves it needs none.
        let manifest = std::fs::read_to_string(repo().join("tests/l2-opener/Cargo.toml"))
            .expect("the opener manifest");
        assert!(!manifest.contains("crate-type"), "{manifest}");
        std::fs::remove_dir_all(out.parent().expect("a root")).expect("cleaned");
    }

    #[test]
    fn the_size_probe_builds_under_the_generators_profile() {
        let script = std::fs::read_to_string(repo().join("tools/wasm-size-probe/build-report.sh"))
            .expect("the probe script");
        for setting in WASM_PROFILE {
            assert!(script.contains(setting), "the probe script lacks {setting}");
        }
        for feature in WASM_OPT_FEATURES {
            assert!(script.contains(feature), "the probe script lacks {feature}");
        }
        assert!(
            script.contains("cargo rustc") && script.contains("--lib --crate-type cdylib"),
            "the probe builds its module as the generator does"
        );
        assert!(
            !std::fs::read_to_string(repo().join("Cargo.toml"))
                .expect("the root manifest")
                .contains("[profile.wasm-size"),
            "the generator owns the wasm profile; the workspace declares none"
        );
    }

    #[test]
    fn an_output_without_a_tracked_package_json_runs_no_tool() {
        let tools = Recorder::new(None);
        let out = scratch("absent");
        let error = build_untracked(&tools, &out).expect_err("no package.json");
        assert!(
            error.to_string().contains("tracked package.json"),
            "{error}"
        );
        assert_eq!(tools.steps.borrow().len(), 0);
    }

    #[test]
    fn the_system_build_fails_before_any_tool_without_a_tracked_package_json() {
        let out = scratch("system-absent");
        run_build(
            &repo().join("SPEC.md"),
            &repo().join("tests/l2"),
            &out,
            Path::new("/target"),
            &crate::wrapper_common::testkit::descriptor_file("absent-surface"),
            false,
        )
        .expect_err("no package.json");
        assert!(!out.exists());
    }

    #[test]
    fn a_missing_descriptor_set_fails_the_build_before_any_tool() {
        let out = scratch("no-descriptor");
        let error = run_build(
            &repo().join("SPEC.md"),
            &repo().join("tests/l2"),
            &out,
            Path::new("/target"),
            Path::new("/no/such/descriptor.binpb"),
            false,
        )
        .expect_err("no descriptor set");
        assert!(error.to_string().contains("descriptor.binpb"), "{error}");
        assert!(!out.exists());
    }

    #[test]
    fn the_stamp_is_the_digest_of_the_module_wasm_opt_left() {
        let out = scratch("stamp");
        with_lockfile(&out);
        let tools = Recorder::new(None);
        build_with(&tools, &out).expect("the build");
        let published = out.join(SOURCE_DIR);
        assert_eq!(
            tools.read.borrow().as_slice(),
            [
                published.join("api_bones_test_service_l2.js"),
                published.join("api_bones_test_service_l2_bg.wasm"),
                published.join("api_bones_test_service_l2.js"),
                published.join("api_bones_test_service_l2.d.ts"),
                out.join(TEST_ONLY_DIR)
                    .join(SOURCE_DIR)
                    .join("api_bones_test_service_l2.js"),
                out.join(TEST_ONLY_DIR)
                    .join(SOURCE_DIR)
                    .join("api_bones_test_service_l2_bg.wasm"),
                published.join("api_bones_test_service_l2_bg.wasm"),
                published.join("api_bones_test_service_l2.js"),
            ],
            "each glue is read after wasm-bindgen, the published module after wasm-opt and the \
             test-only one as bound, from where each was written, the published declarations \
             for a leak, and the published module and glue for their size"
        );
        let init = std::fs::read_to_string(out.join(SOURCE_DIR).join("init.ts")).expect("init.ts");
        assert!(
            init.contains(&format!(
                "const WASM_SHA256 = \"{}\";",
                sha256_hex(OPTIMISED)
            )),
            "{init}"
        );
        std::fs::remove_dir_all(&out).expect("cleaned");
    }

    #[test]
    fn a_build_without_a_size_record_is_refused_after_the_package_is_built() {
        let out = scratch("unrecorded");
        with_lockfile(&out);
        std::fs::remove_file(out.join(size::RECORD)).expect("removed");
        let tools = Recorder::new(None);
        let refused = build_with(&tools, &out).expect_err("no record").to_string();
        assert!(refused.contains(size::RECORD), "{refused}");
        assert!(refused.contains(size::SCHEMA), "{refused}");
        assert_eq!(
            tools.whats().last(),
            Some(&"the module of the test-only entry")
        );
        std::fs::remove_dir_all(&out).expect("cleaned");
    }

    #[test]
    fn a_digest_is_lowercase_hex_of_sha256() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn the_system_reads_a_written_file_and_names_a_missing_one() {
        let dir = scratch("read");
        std::fs::create_dir_all(&dir).expect("a directory");
        std::fs::write(dir.join("m.wasm"), b"bytes").expect("a module");
        assert_eq!(System.read(&dir.join("m.wasm")).expect("read"), b"bytes");
        let error = System.read(&dir.join("absent.wasm")).expect_err("absent");
        assert!(error.to_string().contains("absent.wasm"), "{error}");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }
}

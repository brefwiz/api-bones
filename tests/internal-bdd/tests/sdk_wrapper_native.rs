// SPDX-License-Identifier: MIT
//! Runs the features of the native-language wrappers: one World, and the
//! language the scenario's `Given` names selects the fixture SPEC, the bindgen
//! output and the layout of the package.
//!
//! The wrapper generator is build tooling no SDK call reaches (SPEC.md
//! `internal_behavior_owners`); each scenario runs it over the test service's
//! Layer 2 crate, its fixture SPEC and the tracked bindgen output, each
//! altered by the scenario's steps.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cucumber::{World, given, then, when};

#[path = "../../../api-bones-sdk-gen/tests/common/descriptors.rs"]
mod descriptors;
#[path = "../../../api-bones-sdk-gen/tests/common/options.rs"]
mod options;
#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;

/// What differs between the native languages a wrapper is generated for.
struct Language {
    /// The key of the language under a surface's `targets` and the `wrapper`
    /// subcommand's name.
    key: &'static str,
    /// The fixture SPEC the wrapper's golden test is also run over.
    spec: &'static str,
    /// The package the SPEC declares.
    package: &'static str,
    /// The directory of the package's sources.
    root: &'static str,
    /// The tracked bindgen output, under the repository root.
    bindings: &'static str,
    /// The file of the client entry under `root`.
    client: &'static str,
}

const KOTLIN: Language = Language {
    key: "kotlin",
    spec: include_str!("../../../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/spec.fixture.md"),
    package: "com.brefwiz.apibones.testservice",
    root: "src/main/kotlin/com/brefwiz/apibones/testservice",
    bindings: "tests/testdata/ffi/kotlin",
    client: "ApiBonesClient.kt",
};

/// The language `key` names.
fn language_of(key: &str) -> &'static Language {
    match key {
        "kotlin" => &KOTLIN,
        other => panic!("no wrapper language `{other}`"),
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[derive(Default, World)]
struct NativeWorld {
    language: Option<&'static Language>,
    scratch: Option<Scratch>,
    spec: String,
    bindings: Option<PathBuf>,
    /// The contract protos' options message gains this field.
    option_field: Option<String>,
    output: Option<Output>,
}

impl std::fmt::Debug for NativeWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeWorld").finish()
    }
}

impl NativeWorld {
    fn language(&self) -> &'static Language {
        self.language.expect("a Given named the language")
    }

    fn dir(&mut self) -> PathBuf {
        self.scratch
            .get_or_insert_with(|| Scratch::new("api-bones-sdk-wrapper-native"))
            .path()
    }

    fn out(&mut self) -> PathBuf {
        self.dir().join("out")
    }

    fn output(&self) -> &Output {
        self.output.as_ref().expect("a generation ran")
    }

    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.output().stderr).into_owned()
    }

    /// The descriptor set of the contract protos, with the shipped `bones`
    /// protos they import; the options message declares the scenario's extra
    /// field when there is one.
    fn descriptor(&mut self) -> PathBuf {
        let dir = self.dir();
        let contract = dir.join("contract");
        options::copy_dir(&repo().join("tests/l2/proto"), &contract);
        if let Some(field) = &self.option_field {
            options::add_option_field(&contract, field);
        }
        descriptors::compile(&contract, &dir.join("shipped"))
    }
}

#[given(expr = "the test service's Layer 2 crate, its SPEC and its {word} bindgen output")]
fn given_service(world: &mut NativeWorld, key: String) {
    let language = language_of(&key);
    world.language = Some(language);
    world.spec = language.spec.to_owned();
    world.bindings = Some(repo().join(language.bindings));
}

#[given("the SPEC declares no kotlin package")]
fn given_no_package(world: &mut NativeWorld) {
    let language = world.language();
    world.spec = world.spec.replace(
        &format!(
            "      {}:\n        delivery: package\n        packages: [{}]\n",
            language.key, language.package
        ),
        "      typescript:\n        delivery: package\n        packages: [\"@brefwiz/x\"]\n",
    );
}

#[given(expr = "the SPEC declares the extra kotlin package {string}")]
fn given_two_packages(world: &mut NativeWorld, extra: String) {
    let package = world.language().package;
    world.spec = world.spec.replace(
        &format!("packages: [{package}]\n"),
        &format!("packages: [{package}, {extra}]\n"),
    );
}

#[given(expr = "the SPEC names the kotlin package {string}")]
fn given_named_package(world: &mut NativeWorld, name: String) {
    world.spec = world.spec.replace(world.language().package, &name);
}

#[given("the exports' surface is no kotlin target")]
fn given_no_target(world: &mut NativeWorld) {
    let language = world.language();
    let target = format!(
        "      {}:\n        delivery: package\n        packages: [{}]\n",
        language.key, language.package
    );
    world.spec = world
        .spec
        .replace(
            "---\nFixture",
            &format!("  other:\n    targets:\n{target}---\nFixture"),
        )
        .replacen(
            &format!("    targets:\n{target}  other:"),
            "    targets:\n      typescript:\n        delivery: package\n        packages: [\"@brefwiz/x\"]\n  other:",
            1,
        );
}

#[given("the bindgen output is an empty directory")]
fn given_empty_bindings(world: &mut NativeWorld) {
    let empty = world.dir().join("empty-bindings");
    fs::create_dir_all(&empty).expect("a directory");
    world.bindings = Some(empty);
}

#[given("the bindgen output declares no FfiHandle")]
fn given_handleless_bindings(world: &mut NativeWorld) {
    let dir = world.dir().join("handleless-bindings");
    fs::create_dir_all(&dir).expect("a directory");
    fs::write(dir.join("other.kt"), "package uniffi.other\n").expect("a file");
    world.bindings = Some(dir);
}

#[given(expr = "the bindgen output no longer declares the function {string}")]
fn given_lacking_function(world: &mut NativeWorld, function: String) {
    let dir = world.dir().join("lacking-bindings");
    options::copy_dir(&repo().join(world.language().bindings), &dir);
    let file = dir.join("uniffi/api_bones_test_service_l2/api_bones_test_service_l2.kt");
    let text = fs::read_to_string(&file).expect("a bindgen file");
    let declaration = format!("fun `{function}`(");
    assert!(text.contains(&declaration), "{declaration} is not declared");
    fs::write(
        &file,
        text.replace(&declaration, &format!("fun `{function}Gone`(")),
    )
    .expect("an altered file");
    world.bindings = Some(dir);
}

#[given("the bindgen output directory does not exist")]
fn given_missing_bindings(world: &mut NativeWorld) {
    world.bindings = Some(world.dir().join("absent"));
}

#[given(expr = "the numbers client's options declare the field {string}")]
fn given_option_field(world: &mut NativeWorld, field: String) {
    world.option_field = Some(field);
}

#[when(expr = "the {word} wrapper is generated")]
fn when_generated(world: &mut NativeWorld, key: String) {
    assert!(
        key.eq_ignore_ascii_case(world.language().key),
        "the scenario's Given names {}, not {key}",
        world.language().key
    );
    let descriptor = world.descriptor();
    let spec = world.dir().join("SPEC.md");
    fs::write(&spec, &world.spec).expect("a SPEC");
    let out = world.out();
    let output = Command::new(env!("CARGO"))
        .args(["run", "--locked", "-q", "-p", "api-bones-sdk-gen", "--"])
        .args(["wrapper", world.language().key, "--crate"])
        .arg(repo().join("tests/l2"))
        .arg("--spec")
        .arg(&spec)
        .arg("--descriptor")
        .arg(&descriptor)
        .arg("--bindings")
        .arg(world.bindings.as_ref().expect("bindgen output"))
        .arg("--out")
        .arg(&out)
        .current_dir(repo())
        .output()
        .expect("the generator runs");
    world.output = Some(output);
}

#[then("the generation succeeded")]
fn then_succeeded(world: &mut NativeWorld) {
    assert!(world.output().status.success(), "{}", world.stderr());
}

#[then(expr = "the package writes the file {string}")]
fn then_file(world: &mut NativeWorld, file: String) {
    assert!(world.out().join(&file).is_file(), "no {file} written");
}

#[then(expr = "the client entry takes only {string}")]
fn then_entry(world: &mut NativeWorld, parameters: String) {
    let client = client_source(world);
    assert!(
        client.contains(&format!("class ApiBonesSdk({parameters})")),
        "{client}"
    );
}

/// The source of the generated client entry.
fn client_source(world: &mut NativeWorld) -> String {
    let language = world.language();
    fs::read_to_string(
        world
            .out()
            .join(format!("{}/{}", language.root, language.client)),
    )
    .expect("a client")
}

#[then(expr = "the client source declares {string}")]
fn then_declares(world: &mut NativeWorld, signature: String) {
    let client = client_source(world);
    assert!(client.contains(&signature), "{client}");
}

#[then("no written source names a root, pin or verifier")]
fn then_no_custody(world: &mut NativeWorld) {
    let root = world.language().root;
    for file in ["ApiBonesClient.kt", "Errors.kt", "Pages.kt"] {
        let text =
            fs::read_to_string(world.out().join(format!("{root}/{file}"))).expect("a source");
        let lower = text.to_lowercase();
        for word in ["root", "cert", "pin", "verif", "tls", "insecure"] {
            assert!(!lower.contains(word), "{file} names `{word}`");
        }
    }
}

#[then(expr = "the generation is refused with {string}")]
fn then_refused(world: &mut NativeWorld, message: String) {
    assert!(!world.output().status.success(), "the generation succeeded");
    let stderr = world.stderr();
    assert!(stderr.contains(&message), "{stderr}");
    assert!(
        !world.out().join("build.gradle.kts").exists(),
        "a refused run wrote a package"
    );
}

#[tokio::main]
async fn main() {
    for feature in ["sdk_wrapper_kotlin"] {
        NativeWorld::run(format!(
            "{}/tests/features/{feature}.feature",
            env!("CARGO_MANIFEST_DIR")
        ))
        .await;
    }
}

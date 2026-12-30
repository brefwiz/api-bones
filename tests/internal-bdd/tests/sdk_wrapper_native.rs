// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the features of the native-language wrappers: one World, and the
//! language the scenario's `Given` names selects the fixture SPEC, the bindgen
//! output and the layout of the package.
//!
//! The wrapper generator is build tooling no SDK call reaches (SPEC.md
//! `internal_behavior_owners`); each scenario runs it over the test service's
//! Layer 2 crate, its fixture SPEC and the tracked bindgen output, each
//! altered by the scenario's steps.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use api_bones_descriptor_support::repo;
use cucumber::{World, given, then, when};

#[path = "common/generator.rs"]
mod generator;
#[path = "../../../api-bones-sdk-gen/tests/common/options.rs"]
mod options;
#[path = "common/scratch.rs"]
mod scratch;

use generator::generator_command;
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
    /// The file of the package a refused run must not have written.
    marker: &'static str,
    /// The extension of the language's source files.
    extension: &'static str,
    /// The sources that name no root, pin or verifier: Swift's `escaping`
    /// holds "pin", so only its client is read for the words.
    custody: &'static [&'static str],
    /// The text before and after the parameters of the client entry.
    entry: (&'static str, &'static str),
    /// The text before and after the name of a function the bindgen output
    /// declares.
    declaration: (&'static str, &'static str),
    /// The bindgen file, under `bindings`, that declares the test service's
    /// functions.
    functions: &'static str,
}

const KOTLIN: Language = Language {
    key: "kotlin",
    spec: include_str!("../../../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/spec.fixture.md"),
    package: "com.brefwiz.apibones.testservice",
    root: "src/main/kotlin/com/brefwiz/apibones/testservice",
    bindings: "tests/testdata/ffi/kotlin",
    client: "ApiBonesClient.kt",
    marker: "build.gradle.kts",
    extension: "kt",
    custody: &["ApiBonesClient", "Errors", "Pages"],
    entry: ("class ApiBonesSdk(", ")"),
    declaration: ("fun `", "`("),
    functions: "uniffi/api_bones_test_service_l2/api_bones_test_service_l2.kt",
};

const SWIFT: Language = Language {
    key: "swift",
    spec: include_str!("../../../api-bones-sdk-gen/tests/fixtures/wrapper-swift/spec.fixture.md"),
    package: "ApiBonesTestService",
    root: "Sources/ApiBonesTestService",
    bindings: "tests/testdata/ffi/swift",
    client: "ApiBonesClient.swift",
    marker: "Package.swift",
    extension: "swift",
    custody: &["ApiBonesClient"],
    entry: ("public init(", ") throws"),
    declaration: ("func ", "("),
    functions: "api_bones_test_service_l2.swift",
};

/// The language `key` names.
fn language_of(key: &str) -> &'static Language {
    match key {
        "kotlin" => &KOTLIN,
        "swift" => &SWIFT,
        other => panic!("no wrapper language `{other}`"),
    }
}

#[derive(Default, World)]
struct NativeWorld {
    language: Option<&'static Language>,
    scratch: Option<Scratch>,
    spec: String,
    bindings: Option<PathBuf>,
    /// The contract protos' options message gains this field.
    option_field: Option<String>,
    /// The eight-field message of the contract protos renames this field to
    /// the second name.
    renamed_field: Option<(String, String)>,
    /// The eight-field message of the contract protos declares the fields from
    /// the first through the second as members of the oneof named third.
    wrapped_fields: Option<(String, String, String)>,
    /// The contract protos' options message gains a oneof of this name.
    option_oneof: Option<String>,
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
        if let Some((from, to)) = &self.renamed_field {
            let numbers = contract.join("contract/sdk/v1/numbers.proto");
            let text = fs::read_to_string(&numbers).expect("the numbers proto");
            let altered = text.replace(&format!("string {from} = "), &format!("string {to} = "));
            assert_ne!(text, altered, "the field `{from}` is not declared");
            fs::write(&numbers, altered).expect("an altered proto");
        }
        if let Some((first, last, oneof)) = &self.wrapped_fields {
            wrap_in_oneof(&contract, first, last, oneof);
        }
        if let Some(oneof) = &self.option_oneof {
            options::add_option_field(&contract, "tenant");
            wrap_in_oneof(&contract, "tenant", "tenant", oneof);
        }
        api_bones_descriptor_support::compile(&contract, &dir.join("shipped"))
    }
}

/// Declares the fields from `first` through `last` of the numbers protos
/// copied under `contract` as members of the oneof `oneof`.
fn wrap_in_oneof(contract: &std::path::Path, first: &str, last: &str, oneof: &str) {
    let numbers = contract.join("contract/sdk/v1/numbers.proto");
    let text = fs::read_to_string(&numbers).expect("the numbers proto");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line_of = |field: &str| {
        lines
            .iter()
            .position(|line| line.contains(&format!(" {field} = ")))
            .unwrap_or_else(|| panic!("the field `{field}` is not declared"))
    };
    let (start, end) = (line_of(first), line_of(last));
    // A oneof member declares no label.
    for line in &mut lines[start..=end] {
        *line = line.replace("optional ", "");
    }
    lines.insert(end + 1, "  }".to_owned());
    lines.insert(start, format!("  oneof {oneof} {{"));
    fs::write(&numbers, lines.join("\n") + "\n").expect("an altered proto");
}

#[given(expr = "the test service's Layer 2 crate, its SPEC and its {word} bindgen output")]
fn given_service(world: &mut NativeWorld, key: String) {
    let language = language_of(&key);
    world.language = Some(language);
    world.spec = language.spec.to_owned();
    world.bindings = Some(repo().join(language.bindings));
}

#[given(expr = "the SPEC declares no {word} package")]
fn given_no_package(world: &mut NativeWorld, _key: String) {
    let language = world.language();
    world.spec = world.spec.replace(
        &format!(
            "      {}:\n        delivery: package\n        packages: [{}]\n",
            language.key, language.package
        ),
        "      typescript:\n        delivery: package\n        packages: [\"@brefwiz/x\"]\n",
    );
}

#[given(expr = "the SPEC declares the extra {word} package {string}")]
fn given_two_packages(world: &mut NativeWorld, _key: String, extra: String) {
    let package = world.language().package;
    world.spec = world.spec.replace(
        &format!("packages: [{package}]\n"),
        &format!("packages: [{package}, {extra}]\n"),
    );
}

#[given(expr = "the SPEC names the {word} package {string}")]
fn given_named_package(world: &mut NativeWorld, _key: String, name: String) {
    world.spec = world.spec.replace(world.language().package, &name);
}

#[given(expr = "the exports' surface is no {word} target")]
fn given_no_target(world: &mut NativeWorld, _key: String) {
    let language = world.language();
    let target = format!(
        "      {}:\n        delivery: package\n        packages: [{}]\n",
        language.key, language.package
    );
    world.spec = world
        .spec
        .replace(
            &format!("    targets:\n{target}"),
            "    targets:\n      typescript:\n        delivery: package\n        packages: [\"@brefwiz/x\"]\n",
        )
        .replace(
            "---\nFixture",
            &format!("  other:\n    targets:\n{target}---\nFixture"),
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
    let file = format!("other.{}", world.language().extension);
    fs::write(dir.join(file), "package uniffi.other\n").expect("a file");
    world.bindings = Some(dir);
}

/// The bindgen output with `from` replaced by `to` in the file that declares
/// the test service's functions, under the scenario's directory.
fn alter_bindings(world: &mut NativeWorld, from: &str, to: &str) {
    let language = world.language();
    let dir = world.dir().join("altered-bindings");
    options::copy_dir(&repo().join(language.bindings), &dir);
    let file = dir.join(language.functions);
    let text = fs::read_to_string(&file).expect("a bindgen file");
    assert!(text.contains(from), "{from} is not in the bindgen output");
    fs::write(&file, text.replace(from, to)).expect("an altered file");
    world.bindings = Some(dir);
}

#[given(expr = "the bindgen output no longer declares the function {string}")]
fn given_lacking_function(world: &mut NativeWorld, function: String) {
    let (before, after) = world.language().declaration;
    alter_bindings(
        world,
        &format!("{before}{function}{after}"),
        &format!("{before}{function}Gone{after}"),
    );
}

#[given(expr = "the bindgen output declares {string} as {string}")]
fn given_other_declaration(world: &mut NativeWorld, from: String, to: String) {
    alter_bindings(world, &from, &to);
}

#[given("no bindgen output is given")]
fn given_no_bindings(world: &mut NativeWorld) {
    world.bindings = None;
}

#[given("the bindgen output directory does not exist")]
fn given_missing_bindings(world: &mut NativeWorld) {
    world.bindings = Some(world.dir().join("absent"));
}

#[given(expr = "the surface names the endpoint {string}")]
fn given_unserved(world: &mut NativeWorld, endpoint: String) {
    let spec = world.spec.replacen(
        "    l2_methods:\n",
        &format!("    l2_methods:\n      {endpoint}:\n        rust: [unserved]\n"),
        1,
    );
    assert_ne!(spec, world.spec, "the SPEC lists no l2_methods");
    world.spec = spec;
}

#[given(expr = "the contract renames the field {string} to {string}")]
fn given_renamed_field(world: &mut NativeWorld, from: String, to: String) {
    world.renamed_field = Some((from, to));
}

#[given(expr = "the contract declares the fields {string} through {string} as the oneof {string}")]
fn given_wrapped_fields(world: &mut NativeWorld, first: String, last: String, oneof: String) {
    world.wrapped_fields = Some((first, last, oneof));
}

#[given(expr = "the numbers client's options declare the oneof {string}")]
fn given_option_oneof(world: &mut NativeWorld, oneof: String) {
    world.option_oneof = Some(oneof);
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
    let mut command = generator_command();
    command
        .args(["wrapper", world.language().key, "--crate"])
        .arg(repo().join("tests/l2"))
        .arg("--spec")
        .arg(&spec)
        .arg("--descriptor")
        .arg(&descriptor)
        .arg("--out")
        .arg(&out)
        .current_dir(repo());
    if let Some(bindings) = &world.bindings {
        command.arg("--bindings").arg(bindings);
    }
    world.output = Some(command.output().expect("the generator runs"));
}

#[then("the generation succeeded")]
fn then_succeeded(world: &mut NativeWorld) {
    assert!(world.output().status.success(), "{}", world.stderr());
}

#[then(expr = "no written file names {string}")]
fn then_unnamed(world: &mut NativeWorld, word: String) {
    let mut pending = vec![world.out()];
    let mut read = 0;
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            let entries = std::fs::read_dir(&path).expect("a directory");
            pending.extend(entries.map(|entry| entry.expect("an entry").path()));
            continue;
        }
        let bytes = std::fs::read(&path).expect("a file");
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(&word), "{} names `{word}`", path.display());
        read += 1;
    }
    assert!(read > 0, "the package wrote no file");
}

#[then(expr = "the package writes the file {string}")]
fn then_file(world: &mut NativeWorld, file: String) {
    assert!(world.out().join(&file).is_file(), "no {file} written");
}

#[then(expr = "the client entry takes only {string}")]
fn then_entry(world: &mut NativeWorld, parameters: String) {
    let client = client_source(world);
    let (before, after) = world.language().entry;
    assert!(
        client.contains(&format!("{before}{parameters}{after}")),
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

#[then(expr = "the client source never names {string}")]
fn then_never_names(world: &mut NativeWorld, text: String) {
    let client = client_source(world);
    assert!(!client.contains(&text), "the client names `{text}`");
}

#[then(expr = "the errors source declares {string}")]
fn then_errors_declare(world: &mut NativeWorld, signature: String) {
    let language = world.language();
    let file = format!("{}/Errors.{}", language.root, language.extension);
    let errors = fs::read_to_string(world.out().join(file)).expect("an errors source");
    assert!(errors.contains(&signature), "{errors}");
}

#[then("no written source names a root, pin or verifier")]
fn then_no_custody(world: &mut NativeWorld) {
    let language = world.language();
    for name in language.custody {
        let file = format!("{name}.{}", language.extension);
        let text = fs::read_to_string(world.out().join(format!("{}/{file}", language.root)))
            .expect("a source");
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
        !world.out().join(world.language().marker).exists(),
        "a refused run wrote a package"
    );
}

#[then(expr = "the refusal says {string}")]
fn then_says(world: &mut NativeWorld, message: String) {
    let stderr = world.stderr();
    assert!(stderr.contains(&message), "{stderr}");
}

/// The generated source `file` from its `pages()` walk up to its `items()`
/// walk, whitespace collapsed.
fn walk_by_pages(world: &mut NativeWorld, file: &str) -> String {
    let source = fs::read_to_string(world.out().join(file)).expect("a source");
    let (_, from_pages) = source.split_once(" pages()").expect("a walk by pages");
    let (walk, _) = from_pages
        .split_once(" items()")
        .expect("a walk by items after the walk by pages");
    walk.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[then(expr = "the walk by pages in {string} holds {string}")]
fn then_walk_holds(world: &mut NativeWorld, file: String, text: String) {
    let walk = walk_by_pages(world, &file);
    assert!(walk.contains(&text), "{walk}");
}

/// Counts the walk's own cancels of the list; `task.cancel()` ends the task
/// that reads it, not the list.
#[then(expr = "the walk by pages in {string} cancels the list {int} time\\(s\\)")]
fn then_walk_cancels(world: &mut NativeWorld, file: String, times: usize) {
    let walk = walk_by_pages(world, &file);
    let cancels = walk.matches("cancel()").count() - walk.matches("task.cancel()").count();
    assert_eq!(cancels, times, "{walk}");
}

/// Counts the walk's own leaves of the list through the core.
#[then(expr = "the walk by pages in {string} leaves the list {int} time\\(s\\)")]
fn then_walk_leaves(world: &mut NativeWorld, file: String, times: usize) {
    let walk = walk_by_pages(world, &file);
    assert_eq!(walk.matches("ffi.leave()").count(), times, "{walk}");
}

/// The generated `Reader` class of `file`, whitespace collapsed.
fn list_reader(world: &mut NativeWorld, file: &str) -> String {
    let source = fs::read_to_string(world.out().join(file)).expect("a source");
    let (_, from_reader) = source
        .split_once("final class Reader")
        .expect("a list reader");
    let (reader, _) = from_reader
        .split_once("\n    }\n")
        .expect("the end of the list reader");
    reader.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[then(expr = "the list reader in {string} holds {string}")]
fn then_reader_holds(world: &mut NativeWorld, file: String, text: String) {
    let reader = list_reader(world, &file);
    assert!(reader.contains(&text), "{reader}");
}

#[then(expr = "the list reader in {string} leaves the list through the core {int} time\\(s\\)")]
fn then_reader_leaves(world: &mut NativeWorld, file: String, times: usize) {
    let reader = list_reader(world, &file);
    assert_eq!(reader.matches("ffi?.leave()").count(), times, "{reader}");
}

#[then(expr = "the list reader in {string} cancels the list {int} time\\(s\\)")]
fn then_reader_cancels(world: &mut NativeWorld, file: String, times: usize) {
    let reader = list_reader(world, &file);
    assert_eq!(reader.matches("cancel()").count(), times, "{reader}");
}

#[tokio::main]
async fn main() {
    for feature in ["sdk_wrapper_kotlin", "sdk_wrapper_swift"] {
        NativeWorld::run(format!(
            "{}/tests/features/{feature}.feature",
            env!("CARGO_MANIFEST_DIR")
        ))
        .await;
    }
}

// SPDX-License-Identifier: MIT
//! `wrapper kotlin` against the test service's Layer 2 crate: the files it
//! writes equal the goldens under `fixtures/wrapper-kotlin`, the bindgen
//! output it is given is copied into the package unchanged, every symbol the
//! package imports is declared by that output and called with its arity, no
//! written file names a root, certificate, pin, verifier or transport switch,
//! and each refusal leaves no package behind.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod common;
#[path = "common/options.rs"]
mod options;

use common::{descriptor, read, repo, wrapper};
use options::{add_option_field, copy_dir};

const GOLDEN_CLIENT: &str = include_str!("fixtures/wrapper-kotlin/ApiBonesClient.kt");
const GOLDEN_ERRORS: &str = include_str!("fixtures/wrapper-kotlin/Errors.kt");
const GOLDEN_PAGES: &str = include_str!("fixtures/wrapper-kotlin/Pages.kt");
const GOLDEN_GRADLE: &str = include_str!("fixtures/wrapper-kotlin/build.gradle.kts");
const GOLDEN_BUF: &str = include_str!("fixtures/wrapper-kotlin/buf.gen.yaml");
const GOLDEN_SURFACE: &str = include_str!("fixtures/wrapper-kotlin/api-surface.kt.txt");
const GOLDEN_METHODS: &str = include_str!("fixtures/wrapper-kotlin/l2-methods.golden.json");
const BINDGEN_FFI: &str =
    include_str!("../../tests/testdata/ffi/kotlin/uniffi/api_bones_sdk_ffi/api_bones_sdk_ffi.kt");
const BINDGEN_L2: &str = include_str!(
    "../../tests/testdata/ffi/kotlin/uniffi/api_bones_test_service_l2/api_bones_test_service_l2.kt"
);
const SPEC: &str = include_str!("fixtures/wrapper-kotlin/spec.fixture.md");

/// The package directory of the SPEC's one kotlin package.
const ROOT: &str = "src/main/kotlin/com/brefwiz/apibones/testservice";

/// The bindgen output the package is generated over.
fn bindings() -> PathBuf {
    repo().join("tests/testdata/ffi/kotlin")
}

/// A scratch directory of its own for the test `name`, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("api-bones-sdk-gen-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory");
    dir
}

/// The descriptor set of the test service's contract with the optional
/// string `field` added to its `NumbersOptions` message.
fn descriptor_with_option(field: &str) -> PathBuf {
    let contract = scratch(&format!("option-{field}-protos"));
    copy_dir(&repo().join("tests/l2/proto"), &contract);
    add_option_field(&contract, field);
    common::descriptors::compile(&contract, &scratch(&format!("option-{field}-shipped")))
}

fn spec_file(name: &str, text: &str) -> PathBuf {
    let path = scratch(&format!("{name}-spec")).join("SPEC.md");
    fs::write(&path, text).expect("a spec");
    path
}

/// `wrapper kotlin` over the test service's crate, short of `--bindings`.
fn wrapper_command(spec: &Path, descriptor: &Path, out: &Path) -> Command {
    wrapper("kotlin", spec, descriptor, out)
}

fn wrapper_run(spec: &Path, bindings: &Path, out: &Path) -> Output {
    wrapper_command(spec, descriptor(), out)
        .arg("--bindings")
        .arg(bindings)
        .output()
        .expect("the generator runs")
}

fn generate(name: &str) -> PathBuf {
    let out = scratch(name);
    let output = wrapper_run(&spec_file(name, SPEC), &bindings(), &out);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    out
}

fn refused(name: &str, spec: &str, bindings: &Path) -> String {
    let out = scratch(name);
    let output = wrapper_run(&spec_file(name, spec), bindings, &out);
    assert!(!output.status.success(), "the generator accepted {name}");
    assert!(
        !out.join("build.gradle.kts").exists(),
        "a refused run wrote a package"
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn the_client_written_is_the_golden_one() {
    let out = generate("client");
    assert_eq!(
        read(&out, &format!("{ROOT}/ApiBonesClient.kt")),
        GOLDEN_CLIENT
    );
}

#[test]
fn the_errors_and_pages_written_are_the_golden_ones() {
    let out = generate("support");
    assert_eq!(read(&out, &format!("{ROOT}/Errors.kt")), GOLDEN_ERRORS);
    assert_eq!(read(&out, &format!("{ROOT}/Pages.kt")), GOLDEN_PAGES);
}

#[test]
fn the_build_files_and_documents_written_are_the_golden_ones() {
    let out = generate("build");
    assert_eq!(read(&out, "build.gradle.kts"), GOLDEN_GRADLE);
    assert_eq!(read(&out, "buf.gen.yaml"), GOLDEN_BUF);
    assert_eq!(read(&out, "api-surface.kt.txt"), GOLDEN_SURFACE);
    assert_eq!(read(&out, "l2-methods.json"), GOLDEN_METHODS);
}

#[test]
fn the_bindgen_output_is_copied_unchanged_beside_the_client() {
    let out = generate("bindings");
    assert_eq!(
        read(
            &out,
            &format!("{ROOT}/ffi/uniffi/api_bones_sdk_ffi/api_bones_sdk_ffi.kt")
        ),
        BINDGEN_FFI
    );
    assert_eq!(
        read(
            &out,
            &format!("{ROOT}/ffi/uniffi/api_bones_test_service_l2/api_bones_test_service_l2.kt")
        ),
        BINDGEN_L2
    );
}

/// Whether `text` declares `name` as a class, interface, object or function.
fn declares(text: &str, name: &str) -> bool {
    let tokens: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || "(:{<".contains(c))
        .map(|token| token.trim_matches('`'))
        .filter(|token| !token.is_empty())
        .collect();
    tokens
        .windows(2)
        .any(|pair| ["class", "interface", "object", "fun"].contains(&pair[0]) && pair[1] == name)
}

fn package_of(text: &str) -> &str {
    text.lines()
        .find_map(|line| line.strip_prefix("package "))
        .expect("a package line")
        .trim()
}

/// The number of top-level arguments in the text that follows an opening
/// parenthesis, up to its closing one.
fn arity(after_open: &str) -> usize {
    let mut depth = 0_usize;
    let mut commas = 0;
    let mut any = false;
    for c in after_open.chars() {
        match c {
            '(' => {
                depth += 1;
                any = true;
            }
            ')' if depth == 0 => break,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                commas += 1;
                any = true;
            }
            c if !c.is_whitespace() => any = true,
            _ => {}
        }
    }
    if any { commas + 1 } else { 0 }
}

/// The argument counts of every call of `name` in `text`.
fn calls_of(text: &str, name: &str) -> Vec<usize> {
    let needle = format!("{name}(");
    text.match_indices(&needle)
        .filter(|(at, _)| {
            !text[..*at].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '`')
        })
        .map(|(at, _)| arity(&text[at + needle.len()..]))
        .collect()
}

#[test]
fn every_symbol_the_package_imports_is_declared_by_the_bindgen_output_and_called_with_its_arity() {
    let out = generate("symbols");
    let bindgen = [BINDGEN_FFI, BINDGEN_L2];
    let mut checked = 0;
    for file in ["ApiBonesClient.kt", "Errors.kt", "Pages.kt"] {
        let text = read(&out, &format!("{ROOT}/{file}"));
        for line in text
            .lines()
            .filter_map(|l| l.strip_prefix("import uniffi."))
        {
            let path = format!("uniffi.{line}");
            let (qualified, alias) = path
                .split_once(" as ")
                .map_or((path.as_str(), None), |(qualified, alias)| {
                    (qualified, Some(alias))
                });
            let (package, name) = qualified.rsplit_once('.').expect("a qualified name");
            let declaring = bindgen
                .iter()
                .find(|bindgen| package_of(bindgen) == package)
                .unwrap_or_else(|| panic!("no bindgen file declares the package {package}"));
            assert!(declares(declaring, name), "{package} declares no {name}");
            let function = format!("fun `{name}`(");
            if let Some(at) = declaring.find(&function) {
                let declared = arity(&declaring[at + function.len()..]);
                let calls = calls_of(&text, alias.unwrap_or(name));
                assert!(
                    !calls.is_empty(),
                    "{file} imports {name} and never calls it"
                );
                for called in calls {
                    assert_eq!(
                        called, declared,
                        "{file} calls {name} with {called} arguments"
                    );
                }
            }
            checked += 1;
        }
    }
    assert!(checked > 10, "only {checked} imports were checked");
}

#[test]
fn the_members_the_package_reads_are_declared_by_the_bindgen_output() {
    let out = generate("members");
    let pages = read(&out, &format!("{ROOT}/Pages.kt"));
    for (member, declaration) in [
        ("handle.next()", "suspend fun `next`(): kotlin.ByteArray?"),
        ("handle.cancel()", "fun `cancel`()"),
        (
            "handle.close()",
            "open class FfiHandle: Disposable, AutoCloseable",
        ),
    ] {
        assert!(pages.contains(member), "{member}");
        assert!(BINDGEN_FFI.contains(declaration), "{declaration}");
    }
    let errors = read(&out, &format!("{ROOT}/Errors.kt"));
    assert!(errors.contains("is FfiException.Call -> bytes"), "{errors}");
    assert!(BINDGEN_FFI.contains("val `bytes`: kotlin.ByteArray"));
    let client = read(&out, &format!("{ROOT}/ApiBonesClient.kt"));
    assert!(
        client.contains("NumbersClientFfi(baseUrl, host, "),
        "{client}"
    );
    assert!(BINDGEN_L2.contains(
        "constructor(`baseUrl`: kotlin.String, `host`: FfiHost, `options`: kotlin.ByteArray)"
    ));
}

/// The bindgen output with `from` replaced by `to` in `file`.
fn altered_bindings(name: &str, file: &str, from: &str, to: &str) -> PathBuf {
    let dir = scratch(&format!("{name}-bindings"));
    copy_dir(&bindings(), &dir);
    let path = dir.join(file);
    let text = fs::read_to_string(&path).expect("a bindgen file");
    assert!(text.contains(from), "{from} is not in {file}");
    fs::write(&path, text.replace(from, to)).expect("an altered file");
    dir
}

#[test]
fn bindings_that_lack_a_function_the_package_calls_are_refused() {
    let altered = altered_bindings(
        "lacks-function",
        "uniffi/api_bones_test_service_l2/api_bones_test_service_l2.kt",
        "fun `apiBonesNumbersclientClamp`(",
        "fun `apiBonesNumbersclientClamped`(",
    );
    let stderr = refused("lacks-function", SPEC, &altered);
    assert!(
        stderr.contains("the bindings declare no `apiBonesNumbersclientClamp` in a Kotlin package"),
        "{stderr}"
    );
}

#[test]
fn bindings_that_lack_the_format_function_are_refused() {
    let altered = altered_bindings(
        "lacks-format",
        "uniffi/api_bones_sdk_ffi/api_bones_sdk_ffi.kt",
        "fun `formatError`(",
        "fun `formatErrors`(",
    );
    let stderr = refused("lacks-format", SPEC, &altered);
    assert!(
        stderr.contains("the bindings declare no `formatError` in a Kotlin package"),
        "{stderr}"
    );
}

#[test]
fn no_written_file_names_a_root_pin_or_verifier() {
    let out = generate("custody");
    let files = [
        read(&out, &format!("{ROOT}/ApiBonesClient.kt")),
        read(&out, &format!("{ROOT}/Errors.kt")),
        read(&out, &format!("{ROOT}/Pages.kt")),
        read(&out, "api-surface.kt.txt"),
    ];
    for text in &files {
        let lower = text.to_lowercase();
        for word in ["root", "cert", "pin", "verif", "tls", "insecure"] {
            assert!(!lower.contains(word), "a generated file names `{word}`");
        }
    }
    let client = &files[0];
    assert_eq!(
        client.matches("baseUrl: String").count(),
        1,
        "the address is taken only by the entry's constructor"
    );
    assert!(
        client.contains("class ApiBonesSdk(baseUrl: String, host: FfiHost"),
        "{client}"
    );
}

#[test]
fn an_options_message_that_declares_a_certificate_field_is_refused() {
    let altered_set = descriptor_with_option("ca_pem");
    let out = scratch("options-out");
    let output = wrapper_command(&spec_file("options", SPEC), &altered_set, &out)
        .arg("--bindings")
        .arg(bindings())
        .output()
        .expect("the generator runs");
    assert!(!output.status.success(), "the generator accepted `caPem`");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("option `NumbersOptions.ca_pem` names transport trust"),
        "{stderr}"
    );
    assert!(
        stderr.contains("the options of `NumbersClient`"),
        "{stderr}"
    );
    assert!(
        !out.join("build.gradle.kts").exists(),
        "a refused run wrote a package"
    );
}

#[test]
fn a_person_is_never_shown_the_diagnostic_message() {
    let out = generate("message");
    let errors = read(&out, &format!("{ROOT}/Errors.kt"));
    assert!(!errors.contains(".message"), "{errors}");
    assert!(errors.contains("Exception(call.code)"), "{errors}");
    assert!(errors.contains("hasRefusedRule"), "{errors}");
}

#[test]
fn a_spec_that_declares_no_kotlin_package_is_refused() {
    let spec = SPEC.replace(
        "      kotlin:\n        delivery: package\n        packages: [com.brefwiz.apibones.testservice]\n",
        "      typescript:\n        delivery: package\n        packages: [\"@brefwiz/x\"]\n",
    );
    let stderr = refused("none", &spec, &bindings());
    assert!(
        stderr.contains("no sdk_surfaces entry lists a kotlin target package"),
        "{stderr}"
    );
}

#[test]
fn a_spec_that_declares_two_kotlin_packages_is_refused() {
    let spec = SPEC.replace(
        "packages: [com.brefwiz.apibones.testservice]\n",
        "packages: [com.brefwiz.apibones.testservice, com.brefwiz.other]\n",
    );
    let stderr = refused("two", &spec, &bindings());
    assert!(stderr.contains("a wrapper is one package"), "{stderr}");
}

#[test]
fn a_package_that_is_not_a_lower_case_dotted_name_is_refused() {
    let spec = SPEC.replace("com.brefwiz.apibones.testservice", "Com.Brefwiz-Bad");
    let stderr = refused("name", &spec, &bindings());
    assert!(stderr.contains("not a lower-case dotted name"), "{stderr}");
}

#[test]
fn an_export_of_a_surface_that_is_no_kotlin_target_is_refused() {
    let spec = SPEC.replace(
        "---\nFixture",
        "  other:\n    targets:\n      kotlin:\n        delivery: package\n        packages: [com.brefwiz.apibones.testservice]\n---\nFixture",
    )
    .replace(
        "    targets:\n      kotlin:\n        delivery: package\n        packages: [com.brefwiz.apibones.testservice]\n  other:",
        "    targets:\n      typescript:\n        delivery: package\n        packages: [\"@brefwiz/x\"]\n  other:",
    );
    let stderr = refused("surface", &spec, &bindings());
    assert!(
        stderr.contains("is not a kotlin target of surface `sdk-call`"),
        "{stderr}"
    );
}

#[test]
fn an_empty_bindings_directory_is_refused() {
    let empty = scratch("empty-bindings");
    let stderr = refused("empty", SPEC, &empty);
    assert!(stderr.contains("holds no file"), "{stderr}");
}

#[test]
fn bindings_that_declare_no_ffi_handle_are_refused() {
    let bindings = scratch("handleless-bindings");
    fs::write(bindings.join("other.kt"), "package uniffi.other\n").expect("a file");
    let stderr = refused("handleless", SPEC, &bindings);
    assert!(stderr.contains("declare no FfiHandle"), "{stderr}");
}

#[test]
fn a_missing_bindings_directory_is_refused() {
    let missing = scratch("missing-parent").join("absent");
    let stderr = refused("absent", SPEC, &missing);
    assert!(stderr.contains("cannot read"), "{stderr}");
}

#[test]
fn a_run_without_bindings_is_refused() {
    let out = scratch("unbound");
    let output = wrapper_command(&spec_file("unbound", SPEC), descriptor(), &out)
        .output()
        .expect("the generator runs");
    assert!(!output.status.success(), "the generator ran unbound");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--bindings is required"), "{stderr}");
    assert!(
        !out.join("build.gradle.kts").exists(),
        "a refused run wrote a package"
    );
}

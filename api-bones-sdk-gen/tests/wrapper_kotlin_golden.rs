// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `wrapper kotlin` against the test service's Layer 2 crate: the files it
//! writes equal the goldens under `fixtures/wrapper-kotlin`, the bindgen
//! output it is given is copied into the package unchanged, every symbol the
//! package imports is declared by that output and called with its arity, no
//! written file names a root, certificate, pin, verifier or transport switch,
//! and each refusal leaves no package behind.

use std::fs;

mod common;
#[path = "common/generated.rs"]
mod generated;
#[path = "common/native_wrapper.rs"]
mod native_wrapper;
#[path = "common/options.rs"]
mod options;

use generated::{assert_golden, read};
use native_wrapper::{Language, descriptor_with_option, scratch};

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

const KOTLIN: Language = Language {
    key: "kotlin",
    marker: "build.gradle.kts",
    bindings: "tests/testdata/ffi/kotlin",
    spec: SPEC,
};

#[test]
fn the_client_written_is_the_golden_one() {
    let out = KOTLIN.generate("client");
    assert_golden(
        &read(&out, &format!("{ROOT}/ApiBonesClient.kt")),
        "wrapper-kotlin/ApiBonesClient.kt",
        GOLDEN_CLIENT,
    );
}

#[test]
fn the_errors_and_pages_written_are_the_golden_ones() {
    let out = KOTLIN.generate("support");
    assert_golden(
        &read(&out, &format!("{ROOT}/Errors.kt")),
        "wrapper-kotlin/Errors.kt",
        GOLDEN_ERRORS,
    );
    assert_golden(
        &read(&out, &format!("{ROOT}/Pages.kt")),
        "wrapper-kotlin/Pages.kt",
        GOLDEN_PAGES,
    );
}

#[test]
fn the_build_files_and_documents_written_are_the_golden_ones() {
    let out = KOTLIN.generate("build");
    for (file, fixture, golden) in [
        (
            "build.gradle.kts",
            "wrapper-kotlin/build.gradle.kts",
            GOLDEN_GRADLE,
        ),
        ("buf.gen.yaml", "wrapper-kotlin/buf.gen.yaml", GOLDEN_BUF),
        (
            "api-surface.kt.txt",
            "wrapper-kotlin/api-surface.kt.txt",
            GOLDEN_SURFACE,
        ),
        (
            "l2-methods.json",
            "wrapper-kotlin/l2-methods.golden.json",
            GOLDEN_METHODS,
        ),
    ] {
        assert_golden(&read(&out, file), fixture, golden);
    }
}

#[test]
fn the_bindgen_output_is_copied_unchanged_beside_the_client() {
    let out = KOTLIN.generate("bindings");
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
    let out = KOTLIN.generate("symbols");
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
    let out = KOTLIN.generate("members");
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
    for (member, declaration) in [
        ("ffi.next()", "suspend fun `next`(): kotlin.ByteArray?"),
        (
            "ffi.firstPage()",
            "suspend fun `firstPage`(): kotlin.ByteArray",
        ),
        (
            "ffi.withPrefetch(",
            "fun `withPrefetch`(`pages`: kotlin.UByte)",
        ),
        ("ffi.resumeAt(", "fun `resumeAt`(`cursor`: kotlin.String)"),
        ("ffi.cancel()", "fun `cancel`()"),
        ("ffi.leave()", "fun `leave`()"),
        ("ffi.span()", "fun `span`(): kotlin.String?"),
        (
            "private val ffi: FfiListCall",
            "open class FfiListCall: Disposable, AutoCloseable",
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
        client.contains("NumbersClientFfi(baseUrl, hostGuard, "),
        "{client}"
    );
    assert!(BINDGEN_L2.contains(
        "constructor(`baseUrl`: kotlin.String?, `host`: FfiHost, `options`: kotlin.ByteArray)"
    ));
}

#[test]
fn bindings_that_lack_a_function_the_package_calls_are_refused() {
    let altered = KOTLIN.altered_bindings(
        "lacks-function",
        "uniffi/api_bones_test_service_l2/api_bones_test_service_l2.kt",
        "fun `apiBonesNumbersclientClamp`(",
        "fun `apiBonesNumbersclientClamped`(",
    );
    KOTLIN.refuses(
        "lacks-function",
        SPEC,
        &altered,
        &["the bindings declare no `apiBonesNumbersclientClamp` in a Kotlin package"],
    );
}

#[test]
fn bindings_that_lack_the_format_function_are_refused() {
    let altered = KOTLIN.altered_bindings(
        "lacks-format",
        "uniffi/api_bones_test_service_l2/api_bones_test_service_l2.kt",
        "fun `formatError`(",
        "fun `formatErrors`(",
    );
    KOTLIN.refuses(
        "lacks-format",
        SPEC,
        &altered,
        &["the bindings declare no `formatError` in a Kotlin package"],
    );
}

#[test]
fn bindings_that_lack_the_list_call_object_are_refused() {
    let altered = KOTLIN.altered_bindings(
        "lacks-list-call",
        "uniffi/api_bones_sdk_ffi/api_bones_sdk_ffi.kt",
        "open class FfiListCall:",
        "open class FfiListCalls:",
    );
    KOTLIN.refuses(
        "lacks-list-call",
        SPEC,
        &altered,
        &["the bindings declare no `FfiListCall` in a Kotlin package"],
    );
}

#[test]
fn a_list_opens_its_call_at_once_and_a_batch_or_a_stream_stays_a_flow() {
    let out = KOTLIN.generate("list-call");
    let client = read(&out, &format!("{ROOT}/ApiBonesClient.kt"));
    assert_eq!(client.matches("): ListCall<").count(), 2, "{client}");
    assert_eq!(client.matches("return ListCall(").count(), 2, "{client}");
    assert!(!client.contains("pagesOf"), "{client}");
    let pages = read(&out, &format!("{ROOT}/Pages.kt"));
    for member in [
        "val span: String? get()",
        "suspend fun next(): Page<T>?",
        "suspend fun firstPage(): Page<T>",
        "fun withPrefetch(pages: UInt): ListCall<T>",
        "fun resumeAt(cursor: String): ListCall<T>",
        "fun pages(): Flow<Page<T>>",
        "fun items(): Flow<T>",
        "if (owned) ffi.leave()",
        "fun cancel() = ffi.cancel()",
        "override fun close() = cancel()",
    ] {
        assert!(pages.contains(member), "{member}");
    }
}

#[test]
fn no_written_file_names_a_root_pin_or_verifier() {
    let out = KOTLIN.generate("custody");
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
    let clients = client.matches("Client internal constructor(").count();
    assert_eq!(
        client
            .matches("fun open(host: FfiHost, baseUrl: String?")
            .count(),
        clients
    );
    assert_eq!(
        client.matches("baseUrl: String?").count(),
        clients + 1,
        "the address is taken only by the entry's constructor and each client's `open`"
    );
    assert!(
        client.contains("class ApiBonesSdk(baseUrl: String?, host: FfiHost"),
        "{client}"
    );
}

/// The hooks the bindgen output declares on its `FfiHost` interface.
fn host_hooks() -> Vec<String> {
    let declaration = BINDGEN_FFI
        .split_once("public interface FfiHost {")
        .expect("the FfiHost interface")
        .1;
    let body = declaration
        .split_once("companion object")
        .expect("the end of the interface")
        .0;
    body.lines()
        .filter_map(|line| line.trim().strip_prefix("fun `"))
        .map(|rest| rest.split_once('`').expect("a closing quote").0.to_owned())
        .collect()
}

#[test]
fn every_hook_of_the_host_runs_inside_a_guard_that_answers_a_fixed_value() {
    let out = KOTLIN.generate("host-guard");
    let client = read(&out, &format!("{ROOT}/ApiBonesClient.kt"));
    let adapter = client
        .split_once("private class GuardedHost(")
        .expect("the host adapter")
        .1
        .split_once("\n}\n")
        .expect("the end of the adapter")
        .0;
    let hooks = host_hooks();
    assert_eq!(hooks.len(), 6, "{hooks:?}");
    for hook in &hooks {
        let override_of = format!("override fun {hook}(");
        assert_eq!(adapter.matches(&override_of).count(), 1, "{hook}");
        let at = adapter.find(&override_of).expect("the override");
        let rest = &adapter[at..];
        let end = rest[1..]
            .find("override fun ")
            .map_or(rest.len(), |next| next + 1);
        let hook_text = &rest[..end];
        assert!(hook_text.contains("try { host."), "{hook}: {hook_text}");
        assert!(
            hook_text.contains("catch (refused: Throwable)"),
            "{hook}: {hook_text}"
        );
    }
    assert_eq!(adapter.matches("catch (").count(), hooks.len());
    assert!(
        !client.contains("refused."),
        "the failure of a hook is never read"
    );
    assert!(
        client.contains("throw FfiException.Call(ByteArray(0))"),
        "the credential hook refuses with a fixed answer"
    );
    assert_eq!(
        client
            .matches("NumbersClientFfi(baseUrl, hostGuard, ")
            .count(),
        1,
        "the host a client opens with is the guarded one"
    );
    assert!(!client.contains("Ffi(baseUrl, host,"), "{client}");
}

#[test]
fn no_written_source_installs_or_replaces_a_process_failure_handler() {
    let out = KOTLIN.generate("panic-hook");
    for file in ["ApiBonesClient.kt", "Errors.kt", "Pages.kt"] {
        let text = read(&out, &format!("{ROOT}/{file}"));
        for word in [
            "UncaughtExceptionHandler",
            "setDefaultUncaught",
            "panic",
            "Thread.setDefault",
            "System.setErr",
            "printStackTrace",
        ] {
            assert!(!text.contains(word), "{file} uses `{word}`");
        }
    }
}

#[test]
fn an_options_message_that_declares_a_certificate_field_is_refused() {
    KOTLIN.refuses_with(
        "options",
        SPEC,
        Some(&KOTLIN.bindings()),
        &descriptor_with_option("ca_pem"),
        &[
            "option `NumbersOptions.ca_pem` names transport trust",
            "the options of `NumbersClient`",
        ],
    );
}

#[test]
fn a_person_is_never_shown_the_diagnostic_message() {
    let out = KOTLIN.generate("message");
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
    KOTLIN.refuses(
        "none",
        &spec,
        &KOTLIN.bindings(),
        &["no sdk_surfaces entry lists a kotlin target package"],
    );
}

#[test]
fn a_spec_that_declares_two_kotlin_packages_is_refused() {
    let spec = SPEC.replace(
        "packages: [com.brefwiz.apibones.testservice]\n",
        "packages: [com.brefwiz.apibones.testservice, com.brefwiz.other]\n",
    );
    KOTLIN.refuses(
        "two",
        &spec,
        &KOTLIN.bindings(),
        &["a wrapper is one package"],
    );
}

#[test]
fn a_package_that_is_not_a_lower_case_dotted_name_is_refused() {
    let spec = SPEC.replace("com.brefwiz.apibones.testservice", "Com.Brefwiz-Bad");
    KOTLIN.refuses(
        "name",
        &spec,
        &KOTLIN.bindings(),
        &["not a lower-case dotted name"],
    );
}

#[test]
fn an_export_of_a_surface_the_spec_does_not_list_is_refused() {
    let spec = SPEC.replacen("\n  sdk-call:\n", "\n  other:\n", 1);
    assert_ne!(spec, SPEC, "the sdk-call surface is renamed");
    KOTLIN.refuses(
        "surface",
        &spec,
        &KOTLIN.bindings(),
        &["names surface `sdk-call`, which `sdk_surfaces` does not list"],
    );
}

#[test]
fn an_export_of_a_surface_that_does_not_list_the_package_is_left_out() {
    KOTLIN.assert_unlisted_surface_left_out(
        &format!("{ROOT}/ApiBonesClient.kt"),
        "api-surface.kt.txt",
    );
}

#[test]
fn an_empty_bindings_directory_is_refused() {
    let empty = scratch("empty-bindings");
    KOTLIN.refuses("empty", SPEC, &empty, &["holds no file"]);
}

#[test]
fn bindings_that_declare_no_ffi_handle_are_refused() {
    let bindings = scratch("handleless-bindings");
    fs::write(bindings.join("other.kt"), "package uniffi.other\n").expect("a file");
    KOTLIN.refuses("handleless", SPEC, &bindings, &["declare no FfiHandle"]);
}

#[test]
fn a_missing_bindings_directory_is_refused() {
    let missing = scratch("missing-parent").join("absent");
    KOTLIN.refuses("absent", SPEC, &missing, &["cannot read"]);
}

#[test]
fn a_run_without_bindings_is_refused() {
    KOTLIN.refuses_with(
        "unbound",
        SPEC,
        None,
        common::descriptor(),
        &["--bindings is required"],
    );
}

#[test]
fn a_package_listed_on_a_surface_that_takes_a_host_interface_is_refused() {
    let spec = SPEC.replace(
        "  sdk-host-interface:\n    targets:\n",
        "  sdk-host-interface:\n    targets:\n      kotlin:\n        delivery: package\n        packages: [com.brefwiz.apibones.testservice]\n",
    );
    assert_ne!(spec, SPEC);
    KOTLIN.refuses(
        "host-interface",
        &spec,
        &KOTLIN.bindings(),
        &["host interface WidgetClaims on claim_widget"],
    );
}

#[test]
fn a_package_listed_on_a_surface_that_reaches_a_credential_object_is_refused() {
    let spec = SPEC.replace(
        "  sdk-object-credential:\n    targets:\n",
        "  sdk-object-credential:\n    targets:\n      kotlin:\n        delivery: package\n        packages: [com.brefwiz.apibones.testservice]\n",
    );
    assert_ne!(spec, SPEC);
    KOTLIN.refuses(
        "credential-object",
        &spec,
        &KOTLIN.bindings(),
        &["`HeldCredential`", "credential object"],
    );
}

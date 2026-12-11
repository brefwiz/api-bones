// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Diffs the tree `wrapper swift` emits for `tests/l2` against
//! `fixtures/wrapper-swift`, and asserts each refusal.
//!
//! `fixtures/wrapper-swift/golden` is the expected package and
//! `tests/testdata/ffi/swift` the uniffi bindgen output of the test service
//! the package copies. A golden that drifts from the generator, and a call the
//! bindgen output does not declare, fail here.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

mod common;
#[path = "common/generated.rs"]
mod generated;
#[path = "common/native_wrapper.rs"]
mod native_wrapper;
#[path = "common/options.rs"]
mod options;

use generated::{assert_golden, read};
use native_wrapper::{Language, descriptor_edited, descriptor_with_option, scratch};

const PACKAGE_SWIFT: &str = include_str!("fixtures/wrapper-swift/golden/Package.swift");
const BUF_GEN: &str = include_str!("fixtures/wrapper-swift/golden/buf.gen.yaml");
const SURFACE: &str = include_str!("fixtures/wrapper-swift/golden/api-surface.swift.txt");
const CLIENT: &str =
    include_str!("fixtures/wrapper-swift/golden/Sources/ApiBonesTestService/ApiBonesClient.swift");
const ERRORS: &str =
    include_str!("fixtures/wrapper-swift/golden/Sources/ApiBonesTestService/Errors.swift");
const PAGES: &str =
    include_str!("fixtures/wrapper-swift/golden/Sources/ApiBonesTestService/Pages.swift");
const SPEC: &str = include_str!("fixtures/wrapper-swift/spec.fixture.md");

/// The bindgen file that declares the test service's functions.
const BINDGEN_L2: &str = "api_bones_test_service_l2.swift";

const SWIFT: Language = Language {
    key: "swift",
    marker: "Package.swift",
    bindings: "tests/testdata/ffi/swift",
    spec: SPEC,
};

/// The surfaces of the fixture SPEC that list the Swift package.
fn swift_surfaces() -> BTreeSet<&'static str> {
    let mut listed = BTreeSet::new();
    let mut surface = "";
    for line in SPEC.lines() {
        if let Some(name) = line
            .strip_prefix("  ")
            .and_then(|rest| rest.strip_suffix(':'))
            .filter(|name| !name.starts_with(' '))
        {
            surface = name;
        } else if line.trim() == "swift:" {
            listed.insert(surface);
        }
    }
    listed
}

/// The test service's `l2-methods.json` as the Swift package carries it: the
/// document of the TypeScript package, named for the Swift one and reduced to
/// the surfaces that list the Swift package.
fn swift_l2_methods() -> serde_json::Value {
    let text = include_str!("../../api-bones-test-service-sdk-ts/l2-methods.json")
        .replace("@brefwiz/api-bones-test-service-sdk", "ApiBonesTestService");
    let mut document: serde_json::Value = serde_json::from_str(&text).expect("a document");
    let listed = swift_surfaces();
    document["methods"]
        .as_array_mut()
        .expect("methods")
        .retain(|method| listed.contains(method["surface"].as_str().expect("surface")));
    document
}

/// Each file of the bindgen output by name, in name order.
fn bindgen_files() -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = fs::read_dir(SWIFT.bindings())
        .expect("the bindgen output")
        .map(|entry| {
            let path = entry.expect("an entry").path();
            let name = path
                .file_name()
                .expect("a file name")
                .to_string_lossy()
                .into_owned();
            (name, fs::read_to_string(&path).expect("a text file"))
        })
        .collect();
    files.sort();
    files
}

fn files_under(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).expect("a directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            files_under(root, &path, out);
        } else {
            let relative = path.strip_prefix(root).expect("under the root");
            out.insert(relative.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[test]
fn the_package_written_is_the_golden_one() {
    let out = SWIFT.generate("golden");
    let mut expected: Vec<(String, String)> = [
        ("Package.swift", PACKAGE_SWIFT),
        ("buf.gen.yaml", BUF_GEN),
        ("api-surface.swift.txt", SURFACE),
        ("Sources/ApiBonesTestService/ApiBonesClient.swift", CLIENT),
        ("Sources/ApiBonesTestService/Errors.swift", ERRORS),
        ("Sources/ApiBonesTestService/Pages.swift", PAGES),
    ]
    .map(|(path, golden)| (path.to_owned(), golden.to_owned()))
    .to_vec();
    for (file, text) in bindgen_files() {
        expected.push((format!("Sources/ApiBonesTestServiceFFI/{file}"), text));
    }
    let written: serde_json::Value =
        serde_json::from_str(&read(&out, "l2-methods.json")).expect("l2-methods.json parses");
    assert_eq!(written, swift_l2_methods(), "l2-methods.json");
    for (path, golden) in expected {
        if path.starts_with("Sources/ApiBonesTestServiceFFI/") {
            assert_eq!(read(&out, &path), golden, "{path}");
        } else {
            assert_golden(
                &read(&out, &path),
                &format!("wrapper-swift/golden/{path}"),
                &golden,
            );
        }
    }
}

#[test]
fn nothing_else_is_written() {
    let out = SWIFT.generate("files");
    let mut written = BTreeSet::new();
    files_under(&out, &out, &mut written);
    let mut expected: BTreeSet<String> = [
        "Package.swift",
        "buf.gen.yaml",
        "l2-methods.json",
        "api-surface.swift.txt",
        "Sources/ApiBonesTestService/ApiBonesClient.swift",
        "Sources/ApiBonesTestService/Errors.swift",
        "Sources/ApiBonesTestService/Pages.swift",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    expected.extend(
        bindgen_files()
            .into_iter()
            .map(|(file, _)| format!("Sources/ApiBonesTestServiceFFI/{file}")),
    );
    assert_eq!(written, expected);
}

#[test]
fn an_export_that_takes_its_message_whole_has_one_parameter_per_field() {
    let out = SWIFT.generate("whole");
    let signature = "public static func echoFields(name: String, quantity: UInt32, active: Bool, ratio: Double, offset: Int64, note: String, limit: Int32, serial: UInt64) throws -> Contract_Sdk_V1_EightFields";
    assert!(
        read(&out, "Sources/ApiBonesTestService/ApiBonesClient.swift").contains(signature),
        "the client declares no echoFields"
    );
    assert!(
        read(&out, "api-surface.swift.txt").contains(signature),
        "the surface lists no echoFields"
    );
}

#[test]
fn a_list_is_a_list_call_and_a_batch_or_a_stream_stays_a_sequence() {
    let out = SWIFT.generate("list-call");
    let client = read(&out, "Sources/ApiBonesTestService/ApiBonesClient.swift");
    assert_eq!(client.matches("-> ListCall<").count(), 2, "{client}");
    assert_eq!(client.matches("return ListCall(").count(), 2, "{client}");
    assert_eq!(client.matches("return streamOf(").count(), 4, "{client}");
    for signature in [
        "public func batchGetWidgets(ids: [String], trace: CallTrace? = nil) -> AsyncThrowingStream<[BatchItem<Contract_V1_Widget>], Error>",
        "public func watchView(view: WidgetView, ticks: UInt32, trace: CallTrace? = nil) -> AsyncThrowingStream<Contract_V1_Tick, Error>",
        "public func watch(ticks: UInt32, trace: CallTrace? = nil) -> AsyncThrowingStream<Contract_V1_Tick, Error>",
    ] {
        assert!(client.contains(signature), "{signature}");
    }
    let pages = read(&out, "Sources/ApiBonesTestService/Pages.swift");
    for member in [
        "public var span: String?",
        "public func next() async throws -> Page<Item>?",
        "public func firstPage() async throws -> Page<Item>",
        "public func withPrefetch(_ pages: UInt8) -> ListCall<Item>",
        "public func resumeAt(_ cursor: String) -> ListCall<Item>",
        "public func pages() -> AsyncThrowingStream<Page<Item>, Error>",
        "public func items() -> AsyncThrowingStream<Item, Error>",
        "public func cancel()",
        "list.ffi?.leave()",
    ] {
        assert!(pages.contains(member), "{member}");
    }
}

#[test]
fn no_wrapper_api_takes_roots_pins_or_a_verifier() {
    for (file, text) in [("client", CLIENT), ("api surface", SURFACE)] {
        let lowered = text.to_lowercase();
        for forbidden in ["root", "cert", "pin", "verif", "tls", "insecure"] {
            assert!(
                !lowered.contains(forbidden),
                "the {file} mentions `{forbidden}`"
            );
        }
    }
    let document = swift_l2_methods();
    let clients: BTreeSet<&str> = document["methods"]
        .as_array()
        .expect("methods")
        .iter()
        .map(|method| method["type"].as_str().expect("type"))
        .filter(|ty| ty.ends_with("Client"))
        .collect();
    assert_eq!(
        CLIENT.matches("baseUrl: String?").count(),
        2 * clients.len() + 1,
        "the entry, and each client of {clients:?} in its initializer and its `open`, take the address"
    );
}

#[test]
fn an_options_field_that_carries_a_ca_is_refused() {
    SWIFT.refuses_with(
        "forbidden-option",
        SPEC,
        Some(&SWIFT.bindings()),
        &descriptor_with_option("ca_pem"),
        &["option `NumbersOptions.ca_pem`", "transport trust"],
    );
}

#[test]
fn a_parameter_that_is_a_swift_keyword_is_refused() {
    let descriptor = descriptor_edited("keyword", |contract| {
        let numbers = contract.join("contract/sdk/v1/numbers.proto");
        let text = fs::read_to_string(&numbers).expect("the numbers proto");
        let altered = text.replace("string note = 6 ", "string class = 6 ");
        assert_ne!(text, altered, "the field was not found");
        fs::write(&numbers, altered).expect("an altered proto");
    });
    SWIFT.refuses_with(
        "keyword-out",
        SPEC,
        Some(&SWIFT.bindings()),
        &descriptor,
        &["`echo_fields`", "parameter `class` is a Swift keyword"],
    );
}

/// The fixture SPEC with `from` replaced by `to`.
fn altered_spec(from: &str, to: &str) -> String {
    let altered = SPEC.replacen(from, to, 1);
    assert_ne!(altered, SPEC, "`{from}` is rewritten");
    altered
}

#[test]
fn a_run_without_bindings_is_refused() {
    SWIFT.refuses_with(
        "no-bindings",
        SPEC,
        None,
        common::descriptor(),
        &["--bindings is required"],
    );
}

#[test]
fn an_empty_bindings_directory_is_refused() {
    let empty = scratch("empty-bindings");
    SWIFT.refuses("empty", SPEC, &empty, &["holds no file"]);
}

#[test]
fn bindings_that_lack_a_function_the_package_calls_are_refused() {
    let dir = SWIFT.altered_bindings(
        "missing-symbol",
        BINDGEN_L2,
        "apiBonesEventsclientWatch",
        "apiBonesEventsclientWatched",
    );
    let stderr = SWIFT.refuses(
        "missing-symbol",
        SPEC,
        &dir,
        &["func apiBonesEventsclientWatch(client:args:ctx:) async throws"],
    );
    assert!(!stderr.contains("class NumbersClientFfi"), "{stderr}");
}

#[test]
fn bindings_whose_function_takes_other_labels_than_the_package_passes_are_refused() {
    let dir = SWIFT.altered_bindings(
        "other-labels",
        BINDGEN_L2,
        "apiBonesNumbersclientClamp(args: Data)",
        "apiBonesNumbersclientClamp(req: Data)",
    );
    SWIFT.refuses(
        "other-labels",
        SPEC,
        &dir,
        &["func apiBonesNumbersclientClamp(args:) throws"],
    );
}

#[test]
fn a_spec_that_lists_no_swift_package_is_refused() {
    let listed =
        "      swift:\n        delivery: package\n        packages: [ApiBonesTestService]\n";
    assert!(
        SPEC.matches(listed).count() > 1,
        "every surface lists the package"
    );
    let spec = SPEC.replace(
        listed,
        "      swift:\n        delivery: package\n        packages: []\n",
    );
    SWIFT.refuses(
        "no-package",
        &spec,
        &SWIFT.bindings(),
        &["no sdk_surfaces entry lists a swift target package"],
    );
}

#[test]
fn two_swift_packages_are_refused() {
    let spec = altered_spec(
        "packages: [ApiBonesTestService]\n",
        "packages: [ApiBonesTestService, Other]\n",
    );
    SWIFT.refuses(
        "two-packages",
        &spec,
        &SWIFT.bindings(),
        &["more than one swift package"],
    );
}

#[test]
fn an_endpoint_the_crate_does_not_serve_is_refused() {
    let spec = altered_spec(
        "    l2_methods:\n",
        "    l2_methods:\n      contract.v1.NumbersService/Unserved:\n        rust: [unserved]\n",
    );
    SWIFT.refuses(
        "unserved",
        &spec,
        &SWIFT.bindings(),
        &["names endpoint `contract.v1.NumbersService/Unserved`, which no export of `api-bones-test-service-l2` serves"],
    );
}

#[test]
fn an_export_of_a_surface_the_spec_does_not_list_is_refused() {
    let spec = altered_spec("  sdk-call:\n", "  other-surface:\n");
    SWIFT.refuses(
        "unknown-surface",
        &spec,
        &SWIFT.bindings(),
        &["names surface `sdk-call`, which `sdk_surfaces` does not list"],
    );
}

#[test]
fn an_export_of_a_surface_that_does_not_list_the_package_is_left_out() {
    SWIFT.assert_unlisted_surface_left_out(
        "Sources/ApiBonesTestService/ApiBonesClient.swift",
        "api-surface.swift.txt",
    );
}

/// The identifiers of `text` with the offset each starts at.
fn identifiers(text: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        let word = c.is_alphanumeric() || c == '_';
        match (start, word) {
            (None, true) => start = Some(at),
            (Some(from), false) => {
                found.push((from, &text[from..at]));
                start = None;
            }
            _ => {}
        }
    }
    found
}

/// The labels of the parameter or argument list that opens at the start of
/// `list`.
fn labels(list: &str) -> Vec<String> {
    let label = |item: &str| {
        item.split(':')
            .next()
            .and_then(|head| head.split_whitespace().next())
            .unwrap_or_default()
            .to_owned()
    };
    let mut depth = 0_u32;
    let mut found = Vec::new();
    let mut item = String::new();
    for c in list.chars() {
        match c {
            '(' => {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            ',' if depth == 1 => {
                found.push(label(&item));
                item.clear();
                continue;
            }
            _ => {}
        }
        item.push(c);
    }
    if !item.trim().is_empty() {
        found.push(label(&item));
    }
    found
}

/// Whether `text` declares `keyword name` as a whole name.
fn declares_type(text: &str, keyword: &str, name: &str) -> bool {
    let needle = format!("{keyword} {name}");
    text.match_indices(&needle).any(|(at, _)| {
        text[at + needle.len()..]
            .chars()
            .next()
            .is_none_or(|next| !(next.is_alphanumeric() || next == '_'))
    })
}

/// The labels of every declaration `prefix` opens in `text`: `func name`,
/// `init`.
fn declared_labels(text: &str, prefix: &str) -> Vec<Vec<String>> {
    text.match_indices(prefix)
        .filter(|(at, _)| text[at + prefix.len()..].starts_with('('))
        .map(|(at, _)| labels(&text[at + prefix.len()..]))
        .collect()
}

/// The uniffi functions and objects the test service's `l2-methods.json`
/// names: each export is the lower case of its wasm export name in the lower
/// camel case of the bindgen, and each type has a `Ffi` object. The document
/// lists only the exports a lane can call, so a sync method of an object is
/// not in it; `formatError` is always called.
fn surface_symbols(methods: &serde_json::Value) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut functions = BTreeSet::from(["formatError".to_owned()]);
    let mut objects = BTreeSet::new();
    for method in methods["methods"].as_array().expect("methods") {
        let export = method["export"].as_str().expect("export").to_lowercase();
        let mut name = String::new();
        for (index, part) in export
            .split('_')
            .filter(|part| !part.is_empty())
            .enumerate()
        {
            if index == 0 {
                name.push_str(part);
            } else {
                name.push_str(&part[..1].to_uppercase());
                name.push_str(&part[1..]);
            }
        }
        functions.insert(name);
        objects.insert(format!("{}Ffi", method["type"].as_str().expect("type")));
    }
    (functions, objects)
}

/// The symbols of the exports the Swift package leaves out because their
/// surface lists no Swift package, though the bindgen output declares them.
fn unlisted_symbols() -> (BTreeSet<String>, BTreeSet<String>) {
    let all: serde_json::Value = serde_json::from_str(include_str!(
        "../../api-bones-test-service-sdk-ts/l2-methods.json"
    ))
    .expect("l2-methods.json parses");
    let (all_functions, all_objects) = surface_symbols(&all);
    let (listed_functions, listed_objects) = surface_symbols(&swift_l2_methods());
    (
        all_functions
            .difference(&listed_functions)
            .cloned()
            .collect(),
        all_objects.difference(&listed_objects).cloned().collect(),
    )
}

/// The functions the test service's bindgen output declares, with
/// `formatError`, and the `Ffi` objects it gives a constructor: the package
/// wraps every export, and builds only the clients, never an object a method
/// returns.
fn bindgen_symbols(bindgen: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut functions = BTreeSet::from(["formatError".to_owned()]);
    let mut constructed = BTreeSet::new();
    let mut class = None;
    for line in bindgen.lines() {
        if let Some(rest) = line.strip_prefix("open class ") {
            class = rest
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .filter(|name| name.ends_with("Ffi"))
                .map(str::to_owned);
        } else if line.starts_with("public convenience init(") {
            constructed.extend(class.clone());
        } else if let Some(rest) = line.strip_prefix("public func apiBones") {
            let name: String = rest
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            functions.insert(format!("apiBones{name}"));
        }
    }
    (functions, constructed)
}

/// Every uniffi function, object and type the package names is declared by
/// the bindgen output of the test service, and each call passes the labels
/// its declaration has, so a rename or a changed signature in the bindgen
/// output fails here and not in a consumer's build.
#[test]
fn every_symbol_the_package_calls_is_declared_by_the_bindgen_output() {
    let real: String = bindgen_files().into_iter().map(|(_, text)| text).collect();
    let out = SWIFT.generate("symbols");
    let mut functions = BTreeSet::new();
    let mut objects = BTreeSet::new();
    let mut types = BTreeSet::new();
    for file in ["ApiBonesClient", "Errors", "Pages"] {
        let text = read(&out, &format!("Sources/ApiBonesTestService/{file}.swift"));
        for (at, word) in identifiers(&text) {
            let end = at + word.len();
            let called = text[end..].starts_with('(');
            if called && word.starts_with("apiBones") {
                functions.insert(word.to_owned());
                let wanted = labels(&text[end..]);
                assert!(
                    declared_labels(&real, &format!("func {word}")).contains(&wanted),
                    "{word}{wanted:?} is not declared by the bindgen output"
                );
            } else if called && word == "formatError" && text[..at].ends_with("FFI.") {
                functions.insert(word.to_owned());
                let wanted = labels(&text[end..]);
                assert!(
                    declared_labels(&real, "func formatError").contains(&wanted),
                    "formatError{wanted:?} is not declared by the bindgen output"
                );
            } else if called && word.ends_with("Ffi") {
                objects.insert(word.to_owned());
                let wanted = labels(&text[end..]);
                assert!(
                    declared_labels(&real, "init").contains(&wanted),
                    "{word}{wanted:?} is not constructed by the bindgen output"
                );
            } else if [
                "FfiHost",
                "FfiError",
                "FfiHandle",
                "FfiListCall",
                "FfiCallCtx",
            ]
            .contains(&word)
            {
                types.insert(word.to_owned());
            }
        }
    }
    let l2 = bindgen_files()
        .into_iter()
        .find(|(name, _)| name == BINDGEN_L2)
        .map(|(_, text)| text)
        .expect("the bindgen output of the test service");
    let (declared_functions, declared_objects) = bindgen_symbols(&l2);
    let (unlisted_functions, unlisted_objects) = unlisted_symbols();
    let expected_functions: BTreeSet<String> = declared_functions
        .difference(&unlisted_functions)
        .cloned()
        .collect();
    let expected_objects: BTreeSet<String> = declared_objects
        .difference(&unlisted_objects)
        .cloned()
        .collect();
    let (named_functions, named_objects) = surface_symbols(&swift_l2_methods());
    assert!(
        named_functions.is_subset(&expected_functions),
        "{:?} is named by l2-methods.json and not declared by the bindgen output",
        named_functions.difference(&expected_functions)
    );
    assert!(
        expected_objects.is_subset(&named_objects),
        "{expected_objects:?}"
    );
    assert_eq!(functions, expected_functions, "{functions:?}");
    assert_eq!(objects, expected_objects);
    for object in &objects {
        assert!(declares_type(&real, "class", object), "{object}");
    }
    assert_eq!(
        types,
        BTreeSet::from(
            [
                "FfiCallCtx",
                "FfiError",
                "FfiHandle",
                "FfiHost",
                "FfiListCall"
            ]
            .map(str::to_owned)
        )
    );
    for (keyword, name) in [
        ("struct", "FfiCallCtx"),
        ("enum", "FfiError"),
        ("class", "FfiHandle"),
        ("class", "FfiListCall"),
        ("protocol", "FfiHost"),
    ] {
        assert!(declares_type(&real, keyword, name), "{keyword} {name}");
    }
    assert!(real.contains("case Call("), "the FfiError case");
    assert!(real.contains("func next()"), "the handle's next");
    assert!(real.contains("func cancel()"), "the handle's cancel");
    for method in [
        "func firstPage()",
        "func withPrefetch(pages:",
        "func resumeAt(cursor:",
        "func leave()",
        "func span()",
    ] {
        assert!(real.contains(method), "the list call's {method}");
    }
}

#[test]
fn a_package_listed_on_a_surface_that_takes_a_host_interface_is_refused() {
    let spec = SPEC.replace(
        "  sdk-host-interface:\n    targets:\n",
        "  sdk-host-interface:\n    targets:\n      swift:\n        delivery: package\n        packages: [ApiBonesTestService]\n",
    );
    assert_ne!(spec, SPEC);
    SWIFT.refuses(
        "host-interface",
        &spec,
        &SWIFT.bindings(),
        &["host interface WidgetClaims on claim_widget"],
    );
}

#[test]
fn a_package_listed_on_a_surface_that_reaches_a_credential_object_is_refused() {
    let spec = SPEC.replace(
        "  sdk-object-credential:\n    targets:\n",
        "  sdk-object-credential:\n    targets:\n      swift:\n        delivery: package\n        packages: [ApiBonesTestService]\n",
    );
    assert_ne!(spec, SPEC);
    SWIFT.refuses(
        "credential-object",
        &spec,
        &SWIFT.bindings(),
        &["`HeldCredential`", "credential object"],
    );
}

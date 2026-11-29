// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `lane kotlin` against the test service's Layer 2 crate: the dispatch it
//! writes is the one committed under `tests/sdk-call/kotlin`, `--check`
//! accepts that file and refuses a stale or missing one, the file carries the
//! license of the lane crate and not of the wrapper, names every export of
//! `l2-methods.json` once, and calls the wrapper with the parameters the
//! wrapper declares.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common::{descriptor, repo};

const COMMITTED: &str = include_str!("../../../tests/sdk-call/kotlin/LaneDispatch.kt");
const METHODS: &str =
    include_str!("../../../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json");
const SURFACE: &str =
    include_str!("../../../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/api-surface.kt.txt");

/// The manifest of the lane crate that loads the committed dispatch: the
/// license of the program is read from it. Kept under another name than
/// `Cargo.toml` so that nothing reads the fixture as a package of this tree.
const LANE_MANIFEST: &str = include_str!("../fixtures/lane-kotlin/lane-manifest.toml");

/// The license line of the test service's crate, which the dispatch must not state.
const WRAPPER_LICENSE: &str = "SPDX-License-Identifier: MIT";

fn methods_golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json")
}

/// A directory of its own for the test `name`, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "api-bones-sdk-call-gen-lane-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory");
    dir
}

/// `lane kotlin` over the test service, its methods document `methods`, the
/// lane crate `lane` and the file `out`.
fn lane(methods: &Path, lane_crate: &Path, out: &Path, check: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-call-gen"));
    command
        .args(["lane", "kotlin", "--crate"])
        .arg(repo().join("tests/l2"))
        .arg("--descriptor")
        .arg(descriptor())
        .arg("--methods")
        .arg(methods)
        .arg("--lane-crate")
        .arg(lane_crate)
        .arg("--out")
        .arg(out);
    if check {
        command.arg("--check");
    }
    command.output().expect("the generator runs")
}

fn methods_file(name: &str, text: &str) -> PathBuf {
    let path = scratch(name).join("l2-methods.json");
    fs::write(&path, text).expect("a methods document");
    path
}

fn lane_crate(name: &str, manifest: &str) -> PathBuf {
    let dir = scratch(name);
    fs::write(dir.join("Cargo.toml"), manifest).expect("a manifest");
    dir
}

/// The lane crate of the committed dispatch, laid out for the test `name`.
fn committed_lane_crate(name: &str) -> PathBuf {
    lane_crate(&format!("{name}-lane"), LANE_MANIFEST)
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The dispatch the generator writes for the committed inputs.
fn generated(name: &str) -> String {
    let out = scratch(name).join("LaneDispatch.kt");
    let output = lane(&methods_golden(), &committed_lane_crate(name), &out, false);
    assert!(output.status.success(), "{}", stderr(&output));
    fs::read_to_string(&out).expect("a written file")
}

/// The exports `l2-methods.json` lists.
fn exports() -> Vec<String> {
    let document: serde_json::Value = serde_json::from_str(METHODS).expect("JSON");
    document["methods"]
        .as_array()
        .expect("methods")
        .iter()
        .map(|method| method["export"].as_str().expect("an export").to_owned())
        .collect()
}

/// The `when` arms of the committed dispatch that run an export.
fn arms() -> Vec<&'static str> {
    COMMITTED
        .lines()
        .filter(|line| line.trim_start().starts_with("\"api_bones__") && line.contains("\" -> "))
        .collect()
}

#[test]
fn the_dispatch_written_is_the_committed_one() {
    assert_eq!(generated("written"), COMMITTED);
}

#[test]
fn the_committed_dispatch_passes_check_and_a_stale_or_missing_one_fails() {
    let methods = methods_golden();
    let lane_dir = committed_lane_crate("check");
    let committed = scratch("check").join("LaneDispatch.kt");
    fs::write(&committed, COMMITTED).expect("a file");
    let current = lane(&methods, &lane_dir, &committed, true);
    assert!(current.status.success(), "{}", stderr(&current));

    let stale = scratch("stale").join("LaneDispatch.kt");
    fs::write(&stale, COMMITTED.replace("\"await\"", "\"awaited\"")).expect("a file");
    let refused = lane(&methods, &lane_dir, &stale, true);
    assert!(!refused.status.success());
    let said = stderr(&refused);
    assert!(said.contains("is out of date"), "{said}");
    assert!(said.contains("+     \"await\","), "{said}");
    assert_eq!(
        fs::read_to_string(&stale).expect("kept"),
        COMMITTED.replace("\"await\"", "\"awaited\"")
    );

    let absent = scratch("absent").join("LaneDispatch.kt");
    let refused = lane(&methods, &lane_dir, &absent, true);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("cannot read"),
        "{}",
        stderr(&refused)
    );
    assert!(!absent.exists(), "--check wrote the file");
}

#[test]
fn the_file_states_the_license_of_the_lane_crate_and_not_of_the_wrapper() {
    assert!(
        COMMITTED.starts_with(
            "// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary\n// Generated by api-bones-sdk-gen lane kotlin; do not edit.\n"
        ),
        "{}",
        &COMMITTED[..160]
    );
    let other = lane_crate(
        "licensed",
        "[package]\nname = \"other\"\nlicense = \"Apache-2.0\"\n",
    );
    let out = scratch("licensed-out").join("LaneDispatch.kt");
    let output = lane(&methods_golden(), &other, &out, false);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(&out).expect("a file");
    assert!(
        text.starts_with("// SPDX-License-Identifier: Apache-2.0\n"),
        "{text}"
    );
    assert!(
        !text.contains(WRAPPER_LICENSE),
        "the wrapper's license leaked"
    );
}

#[test]
fn a_lane_crate_without_a_literal_license_is_refused() {
    let methods = methods_golden();
    let out = scratch("unlicensed-out").join("LaneDispatch.kt");
    let inherited = lane_crate(
        "inherited",
        "[package]\nname = \"other\"\nlicense.workspace = true\n",
    );
    let output = lane(&methods, &inherited, &out, false);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("declares no literal license"),
        "{}",
        stderr(&output)
    );
    assert!(!out.exists(), "a refused run wrote the file");
}

#[test]
fn every_export_of_the_methods_document_has_one_arm_and_is_listed_to_the_harness() {
    let exports = exports();
    assert_eq!(exports.len(), 8);
    for export in &exports {
        assert_eq!(
            arms()
                .iter()
                .filter(|arm| arm.contains(&format!("\"{export}\" ->")))
                .count(),
            1,
            "{export}"
        );
        assert_eq!(
            COMMITTED.matches(&format!("    \"{export}\",\n")).count(),
            1,
            "{export} is not listed once"
        );
    }
    assert_eq!(arms().len(), exports.len());
}

#[test]
fn a_methods_document_that_differs_from_the_crate_is_refused() {
    let lane_dir = committed_lane_crate("differ");
    let out = scratch("differ-out").join("LaneDispatch.kt");
    let gone = METHODS.replace(
        "api_bones__EventsClient__watch",
        "api_bones__EventsClient__gone",
    );
    let output = lane(&methods_file("gone", &gone), &lane_dir, &out, false);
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

#[test]
fn an_empty_descriptor_set_is_refused() {
    let out = scratch("lacking-out").join("LaneDispatch.kt");
    let empty = scratch("lacking-set").join("empty.fds");
    fs::write(&empty, b"").expect("a file");
    let mut command = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-call-gen"));
    let output = command
        .args(["lane", "kotlin", "--crate"])
        .arg(repo().join("tests/l2"))
        .arg("--descriptor")
        .arg(&empty)
        .arg("--methods")
        .arg(methods_golden())
        .arg("--lane-crate")
        .arg(committed_lane_crate("lacking"))
        .arg("--out")
        .arg(&out)
        .output()
        .expect("the generator runs");
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("the descriptor set is empty"),
        "{}",
        stderr(&output)
    );
    assert!(!out.exists(), "a refused run wrote the file");
}

/// The arm of `export` in the committed dispatch.
fn arm(export: &str) -> &'static str {
    arms()
        .into_iter()
        .find(|arm| arm.contains(&format!("\"{export}\" ->")))
        .expect("an arm")
}

#[test]
fn a_list_is_kept_as_the_wrappers_list_call_and_every_asynchronous_call_continues_the_trace() {
    for export in [
        "api_bones__NumbersClient__list",
        "api_bones__WidgetsClient__list_widget_parts",
    ] {
        let arm = arm(export);
        assert!(arm.contains("walk(cl<"), "{arm}");
        assert!(
            arm.contains("prefetch = prefetch(c.ctx), trace = trace(c.ctx)))"),
            "{arm}"
        );
    }
    for export in [
        "api_bones__WidgetsClient__get_widget",
        "api_bones__WidgetsClient__batch_get_widgets",
        "api_bones__EventsClient__watch",
    ] {
        let arm = arm(export);
        assert!(arm.contains("trace = trace(c.ctx))"), "{arm}");
        assert!(!arm.contains("prefetch"), "{arm}");
    }
    for export in [
        "api_bones__NumbersClient__MAX_PAGE_SIZE",
        "api_bones__NumbersClient__clamp",
        "api_bones__NumbersClient__echo_fields",
    ] {
        let arm = arm(export);
        assert!(
            !arm.contains("trace") && !arm.contains("prefetch") && !arm.contains("cl<"),
            "{arm}"
        );
    }
    assert!(!COMMITTED.contains("FfiCallCtx") && !COMMITTED.contains("ctx(c.ctx)"));
}

#[test]
fn every_call_names_a_member_of_the_wrapper_and_the_parameters_it_passes_by_name() {
    for arm in arms() {
        let Some(at) = arm.find("(c).") else { continue };
        let name = arm[at + 4..].split('(').next().expect("a member");
        let declaration = SURFACE
            .lines()
            .find(|line| line.contains(&format!("fun {name}(")))
            .unwrap_or_else(|| panic!("the wrapper declares no `{name}`"));
        for parameter in ["prefetch", "trace"] {
            if arm.contains(&format!("{parameter} = {parameter}(c.ctx)")) {
                assert!(
                    declaration.contains(&format!("{parameter}: ")),
                    "`{name}` takes no `{parameter}`: {declaration}"
                );
            }
        }
    }
    for function in ["maxPageSize", "clamp", "echoFields"] {
        assert!(SURFACE.contains(&format!("fun {function}(")), "{function}");
    }
}

#[test]
fn the_idioms_the_harness_counts_are_carried_and_a_list_answers_its_span_and_prefetch() {
    for idiom in [
        "await",
        "list",
        "prefetch",
        "first_page",
        "batch",
        "stream",
        "cancel",
        "span",
        "drop",
        "gc",
        "host.credential",
        "host.anonymous",
        "host.unauthenticated",
        "host.span_start",
        "host.span_end",
    ] {
        assert!(
            COMMITTED.contains(&format!("    \"{idiom}\",\n")),
            "{idiom}"
        );
    }
    assert!(
        COMMITTED.contains("Wire.HandleOp.Kind.SPAN -> if (entry is Walk<*>) span(entry.span())")
    );
    assert!(COMMITTED.contains("entry.withPrefetch(o.arg.toUInt())"));
    assert!(COMMITTED.contains(
        "Wire.HandleOp.Kind.FIRST_PAGE -> if (entry is Walk<*>) item(entry.firstPage()) else unsupported(\"first page\")"
    ));
    assert!(COMMITTED.contains("call.firstPage().encode()"));
}

#[test]
fn the_file_opens_a_client_of_each_type_that_has_methods_and_none_of_a_module() {
    for client in ["NumbersClient", "WidgetsClient", "EventsClient"] {
        assert_eq!(
            COMMITTED
                .matches(&format!("        \"{client}\" -> client(ApiBonesSdk("))
                .count(),
            1,
            "{client}"
        );
    }
    assert!(COMMITTED.contains(
        ", options = contract.sdk.v1.Numbers.NumbersOptions.parseFrom(o.options).let { m -> ApiBonesSdkOptions(defaultPageSize = if (m.hasDefaultPageSize()) m.defaultPageSize.toUInt() else null) }).numbersClient)"
    ));
    assert_eq!(
        COMMITTED
            .matches(
                "        \"ApiBonesSdk\" -> ApiBonesSdk(if (o.hasBaseUrl()) o.baseUrl else null, "
            )
            .count(),
        1
    );
    assert!(COMMITTED.contains(
        ".let { s -> sdk(\"NumbersClient\" to s.numbersClient, \"WidgetsClient\" to s.widgetsClient, \"EventsClient\" to s.eventsClient) }"
    ));
    assert!(!COMMITTED.contains("#325"));
    assert!(
        !COMMITTED.contains("@HEADER@")
            && !COMMITTED.contains("@CALL@")
            && !COMMITTED.contains("@OPEN@")
    );
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `lane kotlin` against the test service's Layer 2 crate, beyond the cases
//! every language shares: a list is kept as the wrapper's list call, calls
//! continue the trace, the file opens a client of each type that has methods,
//! and reset answers unit.

use std::path::Path;
use std::process::Command;

use crate::common::lane::{HOST_TAKING, Lane, shared_lane_tests, stderr};
use crate::common::{descriptor, repo};

const SURFACE: &str =
    include_str!("../../../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/api-surface.kt.txt");

fn lane() -> Lane {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    Lane {
        language: "kotlin",
        file: "LaneDispatch.kt",
        committed: root.join("tests/sdk-call/kotlin/LaneDispatch.kt"),
        methods: root
            .join("api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json"),
        further: Vec::new(),
        manifest: include_str!("../fixtures/lane-kotlin/lane-manifest.toml"),
        descriptor: Some(descriptor().to_path_buf()),
        indent: "    ",
        listed: |export| format!("    \"{export}\" to \""),
        arms,
        unarmed: &HOST_TAKING,
        test_only: &[],
    }
}

/// The `when` arms of the dispatch that run an export.
fn arms(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|line| line.trim_start().starts_with("\"api_bones__") && line.contains("\" -> "))
        .map(|line| {
            let key = &line.trim_start()[1..];
            (
                key[..key.find('"').expect("a key")].to_owned(),
                line.to_owned(),
            )
        })
        .collect()
}

shared_lane_tests!();

#[test]
fn the_file_states_the_license_of_the_lane_crate_and_not_of_the_wrapper() {
    lane().file_states("LicenseRef-Brefwiz-Proprietary", "Apache-2.0");
}

#[test]
fn a_list_is_kept_as_the_wrappers_list_call_and_every_asynchronous_call_continues_the_trace() {
    let committed = lane().text();
    for export in [
        "api_bones__NumbersClient__list",
        "api_bones__WidgetsClient__list_widget_parts",
    ] {
        let arm = lane().arm(export);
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
        let arm = lane().arm(export);
        assert!(arm.contains("trace = trace(c.ctx))"), "{arm}");
        assert!(!arm.contains("prefetch"), "{arm}");
    }
    for export in [
        "api_bones__NumbersClient__MAX_PAGE_SIZE",
        "api_bones__NumbersClient__clamp",
        "api_bones__NumbersClient__echo_fields",
    ] {
        let arm = lane().arm(export);
        assert!(
            !arm.contains("trace") && !arm.contains("prefetch") && !arm.contains("cl<"),
            "{arm}"
        );
    }
    assert!(!committed.contains("FfiCallCtx") && !committed.contains("ctx(c.ctx)"));
}

#[test]
fn every_call_names_a_member_of_the_wrapper_and_the_parameters_it_passes_by_name() {
    for (_, arm) in arms(&lane().text()) {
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
    let committed = lane().text();
    for idiom in [
        "await",
        "list",
        "prefetch",
        "first_page",
        "resume_at",
        "batch",
        "stream",
        "cancel",
        "abort",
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
            committed.contains(&format!("    \"{idiom}\",\n")),
            "{idiom}"
        );
    }
    assert!(
        committed
            .contains("Wire.HandleOp.Kind.KIND_SPAN -> if (entry is Walk<*>) span(entry.span())")
    );
    assert!(committed.contains("entry.withPrefetch(o.arg.toUInt())"));
    assert!(committed.contains(
        "Wire.HandleOp.Kind.KIND_FIRST_PAGE -> if (entry is Walk<*>) item(entry.firstPage()) else unsupported(\"first page\")"
    ));
    assert!(committed.contains("call.firstPage().encode()"));
}

#[test]
fn the_file_opens_a_client_of_each_type_that_has_methods_and_none_of_a_module() {
    let committed = lane().text();
    for client in ["NumbersClient", "WidgetsClient", "EventsClient"] {
        assert_eq!(
            committed
                .matches(&format!("        \"{client}\" -> client(ApiBonesSdk("))
                .count(),
            1,
            "{client}"
        );
    }
    assert!(committed.contains(
        ", options = contract.sdk.v1.Numbers.NumbersOptions.parseFrom(o.options).let { m -> ApiBonesSdkOptions(defaultPageSize = if (m.hasDefaultPageSize()) m.defaultPageSize.toUInt() else null) }).numbersClient)"
    ));
    assert_eq!(
        committed
            .matches(
                "        \"ApiBonesSdk\" -> ApiBonesSdk(if (o.hasBaseUrl()) o.baseUrl else null, "
            )
            .count(),
        1
    );
    assert!(committed.contains(
        ".let { s -> sdk(\"NumbersClient\" to s.numbersClient, \"WidgetsClient\" to s.widgetsClient, \"EventsClient\" to s.eventsClient) }"
    ));
    assert!(!committed.contains("#325"));
    assert!(
        !committed.contains("@HEADER@")
            && !committed.contains("@CALL@")
            && !committed.contains("@OPEN@")
    );
}

#[test]
fn reset_answers_unit_without_touching_a_client() {
    assert!(
        lane()
            .text()
            .contains("Wire.Command.OpCase.RESET -> unit()")
    );
}

#[test]
fn two_packages_are_refused_by_the_kotlin_lane_and_nothing_is_written() {
    let lane = lane();
    let krate = repo().join("tests/l2");
    for (name, crates, documents) in [("two", 2, 2), ("unequal", 2, 1)] {
        let out = lane
            .scratch(&format!("{name}-packages-out"))
            .join(lane.file);
        let mut command = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-call-gen"));
        command.args(["lane", "kotlin"]);
        for _ in 0..crates {
            command.arg("--crate").arg(&krate);
        }
        for _ in 0..documents {
            command.arg("--methods").arg(&lane.methods);
        }
        let output = command
            .arg("--descriptor")
            .arg(descriptor())
            .arg("--lane-crate")
            .arg(lane.lane_crate(&format!("{name}-packages")))
            .arg("--out")
            .arg(&out)
            .output()
            .expect("the generator runs");
        assert!(!output.status.success(), "{name}");
        assert!(
            stderr(&output).contains("this lane drives one package"),
            "{}",
            stderr(&output)
        );
        assert!(!out.exists(), "a refused run wrote the file");
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `lane typescript` against the test service's Layer 2 crate, beyond the cases
//! every language shares: the file opens a client of each type that has
//! methods, walks and yields what the wrapper hands back, calls the wrapper
//! with the parameters it declares, and answers reset and a missing `gc`.

use std::path::Path;

use crate::common::descriptor;
use crate::common::lane::{Lane, shared_lane_tests};

const SURFACE: &str = include_str!("../../../api-bones-test-service-sdk-ts/api-surface.d.ts");

fn lane() -> Lane {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    Lane {
        language: "typescript",
        file: "LaneDispatch.ts",
        committed: root.join("tests/sdk-call/lane-typescript/LaneDispatch.ts"),
        methods: root.join("api-bones-test-service-sdk-ts/l2-methods.json"),
        manifest: include_str!("../fixtures/lane-typescript/lane-manifest.toml"),
        descriptor: Some(descriptor().to_path_buf()),
        indent: "  ",
        listed: |export| format!("  [\"{export}\", \""),
        arms,
        unarmed: &["api_bones__entry_digits__halved"],
        test_only: &["api_bones__NumbersClient__seeded_page_size"],
    }
}

/// The `case` arms of the dispatch that run an export.
fn arms(text: &str) -> Vec<(String, String)> {
    text.split("\n      case \"")
        .skip(1)
        .filter(|arm| arm.starts_with("api_bones__"))
        .map(|arm| {
            (
                arm[..arm.find('"').expect("a key")].to_owned(),
                arm.to_owned(),
            )
        })
        .collect()
}

shared_lane_tests!();

#[test]
fn a_test_only_export_is_called_through_the_test_only_entry_of_the_wrapper() {
    let text = lane().text();
    assert!(
        lane()
            .arm("api_bones__NumbersClient__seeded_page_size")
            .contains("(W as any).seededPageSize()")
    );
    assert!(text.contains(
        "freshInstance<typeof Pkg>(new URL(\"../../test-only/dist/generated-l2/index.js\", import.meta.resolve(\"@brefwiz/api-bones-test-service-sdk\")).href,"
    ));
}

#[test]
fn a_testkit_command_runs_only_a_testkit_export_on_an_object_the_lane_keeps() {
    let text = lane().text();
    let method = &text[text
        .find("  async testkit(o: Testkit)")
        .expect("the testkit method")..];
    let method = &method[..method.find("\n  }\n").expect("its end")];
    assert!(text.contains("case \"testkit\":\n          return await this.testkit("));
    for refusal in [
        "this.#objects.has(o.object) ?",
        "if (found === undefined) return unsupported(`testkit object ${o.object}`);",
        "if (!/^__testkit_[a-z0-9_]+$/.test(o.export)) return unsupported(`testkit export ${o.export}`);",
        "if (typeof run !== \"function\") return unsupported(",
    ] {
        assert!(method.contains(refusal), "{refusal}: {method}");
    }
    let refused = method.find("o.export)) return").expect("the refusal");
    let loaded = method.find("await laneGlue()").expect("the module load");
    assert!(refused < loaded, "{method}");
}

#[test]
fn the_file_states_mit_whatever_the_lane_crate_declares() {
    lane().file_states("MIT", "MIT");
}

#[test]
fn a_list_is_walked_through_the_page_size_of_the_lane_and_batches_and_streams_are_yielded() {
    for export in [
        "api_bones__NumbersClient__list",
        "api_bones__WidgetsClient__list_widget_parts",
    ] {
        let arm = lane().arm(export);
        assert!(arm.contains("return this.walk(c, "), "{arm}");
        assert!(arm.contains("...this.lo(c"), "{arm}");
    }
    let lane = lane();
    assert!(
        lane.arm("api_bones__WidgetsClient__batch_get_widgets")
            .contains("return this.batch(c, ")
    );
    assert!(
        lane.arm("api_bones__EventsClient__watch")
            .contains("return this.stream(c, ")
    );
    assert!(
        lane.arm("api_bones__WidgetsClient__get_widget")
            .contains("await this.cl<Pkg.WidgetsClient>(c)")
    );
    for export in [
        "api_bones__NumbersClient__MAX_PAGE_SIZE",
        "api_bones__NumbersClient__clamp",
        "api_bones__NumbersClient__echo_fields",
    ] {
        let arm = lane.arm(export);
        assert!(
            !arm.contains("this.walk") && !arm.contains("this.lo(") && !arm.contains("await"),
            "{arm}"
        );
    }
}

#[test]
fn an_abandonment_aborts_the_signal_the_awaited_call_passes_to_the_wrapper() {
    let lane = lane();
    let arm = lane.arm("api_bones__WidgetsClient__get_widget");
    assert!(arm.contains(".getWidget(a.id, { signal })"), "{arm}");
    let committed = lane.text();
    assert!(committed.contains("this.#inflight.set(command.id, controller);"));
    assert!(committed.contains("this.#inflight.delete(command.id);"));
    assert!(committed.contains(
        "case \"abandon\":\n          this.#inflight.get(command.op.value.command)?.abort();\n          return unit();"
    ));
}

#[test]
fn every_call_names_a_member_of_the_wrapper() {
    for (_, arm) in arms(&lane().text()) {
        let Some(at) = arm.find(">(c).") else {
            continue;
        };
        let name = arm[at + 5..].split('(').next().expect("a member");
        assert!(
            SURFACE.contains(&format!("  {name}(")),
            "the wrapper declares no `{name}`"
        );
    }
    for function in ["maxPageSize", "clamp", "echoFields"] {
        assert!(SURFACE.contains(&format!("{function}(")), "{function}");
    }
}

#[test]
fn the_idioms_the_harness_counts_are_carried() {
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
        "catalog.render",
        "catalog.load",
    ] {
        assert!(committed.contains(&format!("  \"{idiom}\",\n")), "{idiom}");
    }
}

#[test]
fn the_file_opens_a_client_of_each_type_that_has_methods_and_none_of_a_module() {
    let committed = lane().text();
    for client in ["NumbersClient", "WidgetsClient", "EventsClient"] {
        assert_eq!(
            committed
                .matches(&format!("      case \"{client}\":\n"))
                .count(),
            1,
            "{client}"
        );
    }
    assert_eq!(
        committed.matches("      case \"ApiBonesSdk\": {\n").count(),
        1
    );
    assert!(
        !committed.contains("@HEADER@")
            && !committed.contains("@CALL@")
            && !committed.contains("@OPEN@")
            && !committed.contains("@EXPORTS@")
            && !committed.contains("@WRAPPER@")
            && !committed.contains("@GLUE@")
    );
}

#[test]
fn reset_replaces_the_wrapper_instance_and_answers_unit() {
    let committed = lane().text();
    assert!(committed.contains(
        "  async reset(): Promise<Outcome> {\n    await renewInstance();\n    return unit();\n  }"
    ));
    assert!(committed.contains("        case \"reset\":\n          return await this.reset();"));
    assert!(
        committed.contains(
            "(await laneGlue()) as unknown as { __testkit_clear_revisions: () => void };"
        )
    );
    assert!(committed.contains("glue.__testkit_clear_revisions();"));
    assert!(committed.contains("  await W.init();\n  for (const url of chunkUrls) {\n"));
}

#[test]
fn the_wrapper_is_a_fresh_instance_on_hello_and_on_every_reset() {
    let committed = lane().text();
    assert!(committed.contains("import type * as Pkg from \""));
    assert!(!committed.contains("import * as W from"));
    assert!(committed.contains("\nlet W: typeof Pkg;\n"));
    assert!(committed.contains("import { freshInstance } from \"@brefwiz/fresh-instance\";"));
    assert!(committed.contains(
        "W = await freshInstance<typeof Pkg>(new URL(\"../../test-only/dist/generated-l2/index.js\", import.meta.resolve(\""
    ));
    assert_eq!(
        committed.matches("await renewInstance();").count(),
        2,
        "once for hello, once for reset"
    );
    assert!(committed.contains("  chunkUrls = imported;\n"));
    assert!(committed.contains("    catalogs: true,\n"));
}

#[test]
fn a_catalog_command_renders_loads_and_counts_the_chunks_of_the_fresh_instance() {
    let committed = lane().text();
    assert!(committed.contains(
        "        case \"catalog\":\n          return await this.catalog(command.op.value);"
    ));
    assert!(committed.contains("const error = mapCallError(render.callError) as Pkg.BonesError;"));
    assert!(committed.contains("if (render.loadFirst) await W.loadErrorCatalog(render.locale);"));
    assert!(committed.contains(
        "W.formatError(error, render.locale, render.timeZone === undefined ? undefined : { timeZone: render.timeZone })"
    ));
    assert!(committed.contains("toBinary(FormatResultSchema, create(FormatResultSchema, { outcome: { case: \"formatted\", value: create(FormatResult_FormattedSchema,"));
    assert!(!committed.contains("FormattedErrorSchema"));
    assert!(committed.contains(
        "if (refused instanceof W.FormatErrorOptionError) {\n            return { case: \"formatRefused\", value: create(FormatRefusedSchema, { rule: refused.rule, message: refused.message }) };"
    ));
    assert!(committed.contains("      case \"load\":\n        await W.loadErrorCatalog(step.value.locale);\n        return unit();"));
    assert!(committed.contains(
        "      case \"chunks\":\n        return { case: \"chunkImports\", value: create(ChunkImportsSchema, { imported: await importedChunks() }) };"
    ));
    assert!(committed.contains("{ onImport: (url) => imported.push(url) }"));
    assert!(committed.contains("/\\/error-catalogs\\/([^/]+)\\/([^/]+?)\\.generated\\./"));
}

#[test]
fn the_objects_of_the_sdk_are_kept_called_and_released_through_the_object_table() {
    let committed = lane().text();
    assert!(committed.contains("readonly #objects = new Set<bigint>();"));
    for export in [
        "api_bones__WidgetsClient__open_view",
        "api_bones__WidgetView__label",
        "api_bones__WidgetView__reload",
    ] {
        assert!(
            lane().arm(export).contains("return this.object(c, "),
            "{export}"
        );
    }
    assert!(
        lane()
            .arm("api_bones__WidgetsClient__same_widget")
            .contains("this.ob<Pkg.WidgetView>(c, 0)")
    );
    assert!(
        committed.contains("if (o.kind === HandleOp_Kind.RELEASE) return this.release(o.handle);")
    );
    assert!(committed.contains("if (g.objects) this.forgetObjects();"));
}

#[test]
fn a_node_without_gc_is_refused_before_the_bridge_is_opened() {
    let committed = lane().text();
    let guard = committed
        .find(
            "if (collect === undefined) throw new Error(\"the lane runs under node --expose-gc\");",
        )
        .expect("the gc guard");
    assert!(guard < committed.find("new Bridge(socketPath").expect("the bridge"));
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `lane typescript` against the test service's Layer 2 crate, beyond the cases
//! every language shares: the file opens a client of each type that has
//! methods, walks and yields what the wrapper hands back, calls the wrapper
//! with the parameters it declares, and answers reset and a missing `gc`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common::lane::{Lane, lane_crate, scratch, shared_lane_tests, stderr};
use crate::common::{descriptor, repo};

const SURFACE: &str = include_str!("../../../api-bones-test-service-sdk-ts/api-surface.d.ts");
const OPENER_SURFACE: &str =
    include_str!("../../../api-bones-test-service-opener-ts/api-surface.d.ts");

fn lane() -> Lane {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    Lane {
        language: "typescript",
        file: "LaneDispatch.ts",
        committed: root.join("tests/sdk-call/lane-typescript/LaneDispatch.ts"),
        methods: root.join("api-bones-test-service-sdk-ts/l2-methods.json"),
        further: vec![(
            root.join("tests/l2-opener"),
            root.join("api-bones-test-service-opener-ts/l2-methods.json"),
        )],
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
fn an_object_a_static_call_returns_is_kept_without_a_host() {
    let text = lane().text();
    let method = text
        .split("\n  #hostOf(")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the host lookup");
    let exempt = method
        .find("if (c.client === 0n) return 0n;")
        .expect("client 0 is accepted");
    let refused = method.find("throw new Unsupported(").expect("the refusal");
    assert!(exempt < refused, "{method}");
    assert!(
        lane()
            .arm("api_bones__sql_fixtures__sql_session")
            .contains("return this.object(c, W.sqlSession());")
    );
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
fn a_message_name_two_packages_share_is_spelled_through_its_own_namespace() {
    let arm = lane().arm("api_bones__WidgetsClient__list_widget_parts");
    assert!(
        arm.contains(", W.contractSdkV1.WidgetPartSchema);"),
        "{arm}"
    );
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
        let receiver = arm[..at].rsplit('<').next().expect("a receiver type");
        let surface = if receiver.starts_with("Pkg1.") {
            OPENER_SURFACE
        } else {
            SURFACE
        };
        assert!(
            surface.contains(&format!("  {name}(")),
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
        "if (raised(refused, \"FormatErrorOptionError\")) {\n            return { case: \"formatRefused\", value: create(FormatRefusedSchema, { rule: refused.rule, message: refused.message }) };"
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

/// A second wrapper package, with a surface, a client and a host interface of
/// its own.
const SEEDING_CRATE: &str = r#"#[client(surface = "seeding", proto = generated::contract::sdk::v1)]
impl SeedClient {
    #[export(sync)]
    pub fn ready(&self) -> bool {
        true
    }

    #[export(sync)]
    pub fn claim_widget(&self, claims: &dyn SeedClaims, widget_id: String) -> Result<bool, Error> {
        Ok(claims.claim(&widget_id, 1))
    }
}

#[client(host, proto = generated::contract::sdk::v1)]
pub trait SeedClaims {
    #[export(sync)]
    fn claim(&self, widget_id: &str, at_unix: i64) -> bool;
}
"#;

const SEEDING_METHODS: &str = r#"{"service":"api-bones","package":"@brefwiz/seeding-sdk",
"methods":[{"export":"api_bones__SeedClient__ready","surface":"seeding"},
{"export":"api_bones__SeedClient__claim_widget","surface":"seeding"}]}"#;

/// The `--crate` and `--methods` of a package written from `source`.
fn package(name: &str, source: &str, document: &str) -> (PathBuf, PathBuf) {
    let krate = scratch(&format!("typescript-{name}"));
    fs::create_dir_all(krate.join("src")).expect("a source directory");
    fs::write(krate.join("src/lib.rs"), source).expect("a source");
    let methods = krate.join("l2-methods.json");
    fs::write(&methods, document).expect("a methods document");
    (krate, methods)
}

/// The `--crate` and `--methods` of the test service and of the seeding package.
fn two_packages(name: &str) -> [(PathBuf, PathBuf); 2] {
    [
        (repo().join("tests/l2"), lane().methods),
        package(&format!("{name}-seeding"), SEEDING_CRATE, SEEDING_METHODS),
    ]
}

/// `lane typescript` over `packages`, with `descriptors` times the descriptor
/// set of the test service.
fn drive(name: &str, packages: &[(PathBuf, PathBuf)], descriptors: usize) -> (Output, PathBuf) {
    let out = lane()
        .scratch(&format!("{name}-out"))
        .join("LaneDispatch.ts");
    let mut command = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-call-gen"));
    command.args(["lane", "typescript"]);
    for (krate, methods) in packages {
        command.arg("--crate").arg(krate);
        command.arg("--methods").arg(methods);
    }
    for _ in 0..descriptors {
        command.arg("--descriptor").arg(descriptor());
    }
    command
        .arg("--lane-crate")
        .arg(lane_crate(
            &format!("typescript-{name}-lane"),
            lane().manifest,
        ))
        .arg("--object-members")
        .arg(repo().join("docs/sdkspec-sdk-object.members.toml"))
        .arg("--out")
        .arg(&out);
    (command.output().expect("the generator runs"), out)
}

#[test]
fn two_packages_are_driven_by_one_file_that_opens_one_sdk_of_both() {
    let (output, out) = drive("two", &two_packages("two"), 2);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(&out).expect("a written file");
    for said in [
        "import type * as Pkg1 from \"@brefwiz/seeding-sdk\";\n",
        "\nlet W1: typeof Pkg1;\n",
        "  W1 = await freshInstance<typeof Pkg1>(\"@brefwiz/seeding-sdk\");\n  await W1.init();\n",
        "return [W, W1].some((instance: object) => {",
        "...(raised(error, \"PageError\")\n",
        "if (raised(refused, \"FormatErrorOptionError\")) {",
        "if (raised(error, \"BonesError\")) return",
        "this.cl<Pkg1.SeedClient>(c).ready()",
        "const a = fromBinary(W1.contractSdkV1.ClaimWidgetArgsSchema, c.args);",
        "this.cl<Pkg1.SeedClient>(c).claimWidget(this.hi(c, 0, hostSeedClaims), a.widgetId)",
        "function hostSeedClaims(ask: AskInterface): Pkg1.SeedClaims {",
        "  [\"api_bones__SeedClient__ready\", \"seeding\"]",
        "const s1 = await this.build(o, (session, b) => W1.apiBonesSdk(session, b));",
        "SeedClient: s1.seedClient",
    ] {
        assert!(text.contains(said), "{said}");
    }
    for unraised in [
        "instanceof W.BonesError",
        "instanceof W.PageError",
        "instanceof W.FormatErrorOptionError",
    ] {
        assert!(!text.contains(unraised), "{unraised}");
    }
    assert_eq!(
        text.matches("case \"api_bones__SeedClient__ready\"")
            .count(),
        1
    );
    assert_eq!(
        text.matches("[\"api_bones__WidgetsClient__get_widget\", ")
            .count(),
        1
    );
    assert_eq!(text.matches("      case \"ApiBonesSdk\": {\n").count(), 1);
    assert_eq!(
        text.matches("import { BinaryWriter, WireType } from ")
            .count(),
        1
    );
}

#[test]
fn one_package_is_checked_against_the_classes_of_its_own_wrapper() {
    let [first, _] = two_packages("one");
    let (output, out) = drive("one", &[first], 1);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(&out).expect("a written file");
    for said in [
        "...(error instanceof W.PageError\n",
        "if (refused instanceof W.FormatErrorOptionError) {",
        "if (error instanceof W.BonesError) return",
    ] {
        assert!(text.contains(said), "{said}");
    }
    for unwritten in ["function raised", "raised(", "type Raised"] {
        assert!(!text.contains(unwritten), "{unwritten}");
    }
}

#[test]
fn an_export_or_a_host_interface_two_packages_name_is_refused() {
    // A module opens no client, so the export is all the two share.
    const MODULE: &str = r#"#[client(surface = "seeding", proto = generated::contract::sdk::v1)]
pub mod fixtures {
    #[export(sync)]
    pub fn ready() -> bool {
        true
    }
}
"#;
    let module = |name: &str| {
        package(
            name,
            MODULE,
            &format!(
                r#"{{"service":"api-bones","package":"@brefwiz/{name}",
"methods":[{{"export":"api_bones__fixtures__ready","surface":"seeding"}}]}}"#
            ),
        )
    };
    let claimed = SEEDING_CRATE.replace("SeedClaims", "WidgetClaims");
    let [first, _] = two_packages("shared");
    for (name, packages, said) in [
        (
            "export",
            [module("one-sdk"), module("two-sdk")],
            "the export `api_bones__fixtures__ready` is claimed twice",
        ),
        (
            "host",
            [first, package("claims", &claimed, SEEDING_METHODS)],
            "the host interface `WidgetClaims` is claimed twice",
        ),
    ] {
        let (output, out) = drive(name, &packages, 2);
        assert!(!output.status.success(), "{name}");
        assert!(stderr(&output).contains(said), "{}", stderr(&output));
        assert!(!out.exists(), "a refused run wrote the file");
    }
}

#[test]
fn a_package_given_twice_and_a_package_without_a_descriptor_are_refused() {
    let [first, second] = two_packages("refused");
    for (name, packages, descriptors, said) in [
        (
            "twice",
            [second.clone(), second.clone()],
            2,
            "is claimed twice",
        ),
        (
            "undescribed",
            [first, second],
            1,
            "give one --descriptor for each --crate",
        ),
    ] {
        let (output, out) = drive(name, &packages, descriptors);
        assert!(!output.status.success(), "{name}");
        assert!(stderr(&output).contains(said), "{}", stderr(&output));
        assert!(!out.exists(), "a refused run wrote the file");
    }
}

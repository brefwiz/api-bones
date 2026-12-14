// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `wrapper typescript` against the test service's Layer 2 crate: the client
//! it writes is the golden one, and the manifest, `l2-methods.json` and
//! `api-surface.d.ts` it writes are the ones tracked beside the package.

use std::fs;
use std::path::{Path, PathBuf};

use std::process::Command;

mod common;
#[path = "common/generated.rs"]
mod generated;

use api_bones_descriptor_support::shipped_descriptor;
use common::{descriptor, repo};
use generated::{assert_golden, read, wrapper, wrapper_of};

/// The digest the generator is told the module has; the golden `init.ts`
/// states it.
const STAMP: &str = "abababababababababababababababababababababababababababababababab";

const GOLDEN_CLIENT: &str = include_str!("fixtures/wrapper-ts/client.ts.golden");
const GOLDEN_TYPES: &str = include_str!("fixtures/wrapper-ts/types.ts.golden");
const GOLDEN_ENUMS: &str = include_str!("fixtures/wrapper-ts/enums.ts.golden");
const GOLDEN_ERRORS: &str = include_str!("fixtures/wrapper-ts/errors.ts.golden");
const GOLDEN_INDEX: &str = include_str!("fixtures/wrapper-ts/index.ts.golden");
const GOLDEN_INIT: &str = include_str!("fixtures/wrapper-ts/init.ts.golden");
const GOLDEN_PAGES: &str = include_str!("fixtures/wrapper-ts/pages.ts.golden");
const TRACKED_METHODS: &str = include_str!("../../api-bones-test-service-sdk-ts/l2-methods.json");
const TRACKED_SURFACE: &str = include_str!("../../api-bones-test-service-sdk-ts/api-surface.d.ts");
const TRACKED_MANIFEST: &str = include_str!("../../api-bones-test-service-sdk-ts/package.json");
const OPENER_METHODS: &str = include_str!("../../api-bones-test-service-opener-ts/l2-methods.json");
const OPENER_SURFACE: &str =
    include_str!("../../api-bones-test-service-opener-ts/api-surface.d.ts");

fn generate(name: &str) -> PathBuf {
    generate_from(name, &repo().join("SPEC.md"))
}

/// The floor a wrapper declares: `>=` the release the floor lane pins.
fn runtime_floor() -> String {
    let lane: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/typescript-floor/package.json"))
            .expect("the floor lane manifest");
    let pinned = lane["devDependencies"]["@brefwiz/api-bones-sdk-runtime"]
        .as_str()
        .expect("a pinned runtime");
    format!(">={pinned}")
}

/// The package the SPEC lists for the test service's Layer 2 crate.
const PACKAGE: &str = "@brefwiz/api-bones-test-service-sdk";

/// A git work tree at `out` that tracks a `package.json` named `name`, the way
/// a repository tracks the manifest of a wrapper.
fn track_manifest(out: &Path, name: &str) {
    track_manifest_with(out, name, "");
}

/// As [`track_manifest`], with `extra` (JSON members, no braces) beside the
/// name.
fn track_manifest_with(out: &Path, name: &str, extra: &str) {
    fs::create_dir_all(out).expect("a directory");
    let extra = if extra.is_empty() {
        String::new()
    } else {
        format!(",{extra}")
    };
    fs::write(
        out.join("package.json"),
        format!("{{\"name\":\"{name}\"{extra}}}"),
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

fn wrapper_run(spec: &Path, out: &Path) -> std::process::Output {
    wrapper("typescript", spec, descriptor(), out)
        .args(["--wasm-sha256", STAMP])
        .output()
        .expect("the generator runs")
}

fn run_from(name: &str, spec: &Path) -> (std::process::Output, PathBuf) {
    let out = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out);
    track_manifest(&out, PACKAGE);
    let output = wrapper_run(spec, &out);
    (output, out)
}

fn generate_from(name: &str, spec: &Path) -> PathBuf {
    let (output, out) = run_from(name, spec);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    out
}

/// Runs `command` with the module digest and requires it to succeed.
fn assert_generates(command: &mut Command) {
    let output = command
        .args(["--wasm-sha256", STAMP])
        .output()
        .expect("the generator runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_client_written_is_the_golden_one() {
    let out = generate("client");
    assert_golden(
        &read(&out, "src/generated/client.ts"),
        "wrapper-ts/client.ts.golden",
        GOLDEN_CLIENT,
    );
    fs::remove_dir_all(&out).expect("cleaned");
}

#[test]
fn a_tracked_snapshot_missing_a_field_is_refused_and_left_untouched() {
    let out = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-drift",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out);
    track_manifest(&out, PACKAGE);
    let tracked = fs::read_to_string(repo().join("api-bones-test-service-sdk-ts/l2-methods.json"))
        .expect("the tracked snapshot");
    let stripped: String = tracked
        .lines()
        .filter(|line| !line.trim_start().starts_with("\"kind\":"))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_ne!(stripped, tracked);
    fs::write(out.join("l2-methods.json"), &stripped).expect("a drifted snapshot");
    let output = wrapper_run(&repo().join("SPEC.md"), &out);
    assert!(!output.status.success(), "a drifted snapshot was replaced");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("missing field `kind`"), "{stderr}");
    assert_eq!(read(&out, "l2-methods.json"), stripped);
    fs::remove_dir_all(&out).expect("cleaned");
}

#[test]
fn the_snapshot_and_manifest_written_are_the_tracked_ones() {
    let out = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-tracked",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out);
    track_manifest(&out, PACKAGE);
    assert_generates(&mut wrapper(
        "typescript",
        &repo().join("SPEC.md"),
        shipped_descriptor(),
        &out,
    ));
    assert_eq!(read(&out, "l2-methods.json"), TRACKED_METHODS);
    assert_eq!(read(&out, "api-surface.d.ts"), TRACKED_SURFACE);
    let (written, written_runtime) = without_runtime(&read(&out, "package.json"));
    let (tracked, tracked_runtime) = without_runtime(TRACKED_MANIFEST);
    assert_eq!(written, tracked);
    assert_eq!(
        written["peerDependencies"]["@brefwiz/api-bones-sdk-runtime"],
        runtime_floor()
    );
    assert!(written.get("private").is_none());
    let runtime: serde_json::Value =
        serde_json::from_str(include_str!("../../api-bones-sdk-runtime-ts/package.json"))
            .expect("the runtime manifest");
    assert_eq!(
        written["peerDependencies"]["pg"],
        runtime["peerDependencies"]["pg"]
    );
    assert_eq!(
        written["peerDependenciesMeta"],
        serde_json::json!({ "pg": { "optional": true } })
    );
    let link = tracked_runtime
        .strip_prefix("file:")
        .expect("a tracked file: link");
    assert_eq!(
        repo()
            .join("api-bones-test-service-sdk-ts")
            .join(link)
            .canonicalize()
            .expect("the tracked link resolves"),
        repo()
            .join("api-bones-sdk-runtime-ts")
            .canonicalize()
            .expect("the runtime package")
    );
    assert!(written_runtime.starts_with("file:"), "{written_runtime}");
    fs::remove_dir_all(&out).expect("cleaned");
}

#[test]
fn the_opener_snapshot_and_surface_written_are_the_tracked_ones() {
    let out = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-opener",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out);
    track_manifest(&out, "@brefwiz/api-bones-test-service-opener");
    assert_generates(&mut wrapper_of(
        &repo().join("tests/l2-opener"),
        "typescript",
        &repo().join("SPEC.md"),
        shipped_descriptor(),
        &out,
    ));
    assert_eq!(read(&out, "l2-methods.json"), OPENER_METHODS);
    assert_eq!(read(&out, "api-surface.d.ts"), OPENER_SURFACE);
    fs::remove_dir_all(&out).expect("cleaned");
}

/// The manifest without its runtime dev link (which spells the path from the
/// package directory), and that link. The runtime peer range stays in the
/// manifest, so the comparison covers it.
fn without_runtime(text: &str) -> (serde_json::Value, String) {
    let mut manifest: serde_json::Value = serde_json::from_str(text).expect("json");
    let runtime = manifest["devDependencies"]
        .as_object_mut()
        .and_then(|dependencies| dependencies.remove("@brefwiz/api-bones-sdk-runtime"))
        .and_then(|version| version.as_str().map(str::to_owned))
        .expect("a runtime dev link");
    (manifest, runtime)
}

#[test]
fn the_runtime_next_to_the_spec_is_linked_relative_to_the_output() {
    let out = generate("link");
    let (_, runtime) = without_runtime(&read(&out, "package.json"));
    let link = runtime.strip_prefix("file:").expect("a file: link");
    assert_eq!(
        out.join(link).canonicalize().expect("the link resolves"),
        repo()
            .join("api-bones-sdk-runtime-ts")
            .canonicalize()
            .expect("the runtime package")
    );
    fs::remove_dir_all(&out).expect("cleaned");
}

#[test]
fn a_published_wrapper_without_the_runtime_beside_its_spec_is_refused() {
    let home = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-lone-spec-home",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).expect("a directory");
    fs::copy(repo().join("SPEC.md"), home.join("SPEC.md")).expect("the SPEC");
    let (output, out) = run_from("floor", &home.join("SPEC.md"));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("publishConfig.registry"));
    assert!(!read(&out, "package.json").contains("version"));
    fs::remove_dir_all(&out).expect("cleaned");
    fs::remove_dir_all(&home).expect("cleaned");
}

#[test]
fn a_published_wrapper_without_the_runtime_publishes_to_its_tracked_registry() {
    let home = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-lone-spec-tracked-home",
        std::process::id()
    ));
    let out = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-lone-spec-tracked",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&home).expect("a directory");
    fs::copy(repo().join("SPEC.md"), home.join("SPEC.md")).expect("the SPEC");
    track_manifest_with(
        &out,
        PACKAGE,
        "\"publishConfig\":{\"registry\":\"https://tracked.example.test/npm/\"}",
    );
    let output = wrapper_run(&home.join("SPEC.md"), &out);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&read(&out, "package.json")).expect("a manifest");
    assert_eq!(
        manifest["publishConfig"],
        serde_json::json!({ "registry": "https://tracked.example.test/npm/", "access": "public" })
    );
    assert_eq!(
        manifest["peerDependencies"]["@brefwiz/api-bones-sdk-runtime"],
        runtime_floor()
    );
    assert!(
        manifest["devDependencies"]
            .get("@brefwiz/api-bones-sdk-runtime")
            .is_none(),
        "no in-tree runtime to link: {manifest}"
    );
    assert!(!read(&out, "package.json").contains("file:"));
    fs::remove_dir_all(&out).expect("cleaned");
    fs::remove_dir_all(&home).expect("cleaned");
}

#[test]
fn the_support_files_written_are_the_golden_ones() {
    let out = generate("files");
    for (file, golden) in [
        ("types.ts", GOLDEN_TYPES),
        ("enums.ts", GOLDEN_ENUMS),
        ("errors.ts", GOLDEN_ERRORS),
        ("index.ts", GOLDEN_INDEX),
        ("init.ts", GOLDEN_INIT),
        ("pages.ts", GOLDEN_PAGES),
    ] {
        assert_golden(
            &read(&out, &format!("src/generated/{file}")),
            &format!("wrapper-ts/{file}.golden"),
            golden,
        );
    }
    fs::remove_dir_all(&out).expect("cleaned");
}

#[test]
fn the_error_catalogs_are_lazy_chunks_behind_a_loader_table() {
    let out = generate("catalogs");
    let catalogs = read(&out, "src/generated/catalogs.ts");
    assert!(
        catalogs.contains("export async function loadErrorCatalog(locale: string)"),
        "{catalogs}"
    );
    assert!(
        catalogs.contains("export function formatError(error: BonesError"),
        "{catalogs}"
    );
    assert!(!catalogs.contains("registerErrorCatalog"), "{catalogs}");
    assert!(
        catalogs.contains("await import(\"./error-catalogs/loaders.generated.js\")"),
        "{catalogs}"
    );
    assert!(
        !catalogs.contains("from \"./error-catalogs/"),
        "the loader table is no eager import: {catalogs}"
    );
    let loaders = read(&out, "src/generated/error-catalogs/loaders.generated.ts");
    assert!(
        loaders.contains("() => import(\"./bones/fr.generated.js\")"),
        "{loaders}"
    );
    assert!(
        !loaders.contains("\"en\""),
        "English is never a chunk: {loaders}"
    );
    let chunk = read(&out, "src/generated/error-catalogs/bones/fr.generated.ts");
    assert!(chunk.contains("export default \""), "{chunk}");
    assert!(!read(&out, "src/generated/init.ts").contains("catalogs"));
    assert!(
        !out.join("src/generated/error-catalogs/bones/en.generated.ts")
            .exists()
    );
    fs::remove_dir_all(&out).expect("cleaned");
}

#[test]
fn the_generated_version_is_the_placeholder_never_the_crate_version() {
    let out = generate("version");
    let manifest: serde_json::Value =
        serde_json::from_str(&read(&out, "package.json")).expect("a manifest");
    assert_eq!(manifest["version"], "0.0.0");
    assert!(read(&out, "src/generated/init.ts").contains("version: \"0.0.0\""));
    fs::remove_dir_all(&out).expect("cleaned");
}

fn refusal(name: &str, spec: &Path, package: Option<&str>, tracked: bool) -> String {
    let out = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out);
    if let Some(package) = package {
        track_manifest(&out, package);
        if !tracked {
            let status = Command::new("git")
                .arg("-C")
                .arg(&out)
                .args(["rm", "-q", "--cached", "package.json"])
                .status()
                .expect("git runs");
            assert!(status.success());
        }
    }
    let output = wrapper_run(spec, &out);
    assert!(!output.status.success());
    let _ = fs::remove_dir_all(&out);
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_package_json_that_is_missing_or_untracked_fails_the_command() {
    let spec = repo().join("SPEC.md");
    let missing = refusal("no-manifest", &spec, None, true);
    assert!(
        missing
            .contains("package.json: the wrapper package is the name in the tracked package.json"),
        "{missing}"
    );
    let untracked = refusal("untracked-manifest", &spec, Some(PACKAGE), false);
    assert!(
        untracked.contains(
            "package.json is not tracked by git: the wrapper package is the name in the tracked package.json"
        ),
        "{untracked}"
    );
}

#[test]
fn a_package_the_spec_lists_for_no_surface_fails_the_command() {
    let stderr = refusal(
        "unlisted-package",
        &repo().join("SPEC.md"),
        Some("@brefwiz/other"),
        true,
    );
    assert!(
        stderr.contains(
            "no sdk_surfaces entry lists `@brefwiz/other` as a typescript target package"
        ),
        "{stderr}"
    );
}

/// The in-tree runtime package beside a copied SPEC: a published wrapper takes
/// its registry from it, so a SPEC without it would be refused before the
/// listing checks run.
fn link_runtime(home: &Path) {
    let runtime = home.join("api-bones-sdk-runtime-ts");
    fs::create_dir_all(&runtime).expect("a directory");
    fs::copy(
        repo().join("api-bones-sdk-runtime-ts/package.json"),
        runtime.join("package.json"),
    )
    .expect("the runtime manifest");
}

#[test]
fn an_export_of_a_surface_the_spec_does_not_list_fails_the_command() {
    let spec = fs::read_to_string(repo().join("SPEC.md")).expect("the SPEC");
    let home = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-one-surface-home",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).expect("a directory");
    // The exports of sdk-call name a surface the SPEC no longer declares.
    let altered = spec.replacen("\n  sdk-call:\n", "\n  other-surface:\n", 1);
    assert_ne!(altered, spec, "the sdk-call surface is renamed");
    fs::write(home.join("SPEC.md"), altered).expect("the SPEC");
    link_runtime(&home);
    let stderr = refusal("one-surface", &home.join("SPEC.md"), Some(PACKAGE), true);
    assert!(
        stderr.contains("names surface `sdk-call`, which `sdk_surfaces` does not list"),
        "{stderr}"
    );
    fs::remove_dir_all(&home).expect("cleaned");
}

#[test]
fn a_listing_surface_with_an_endpoint_the_crate_does_not_serve_fails_the_command() {
    let spec = fs::read_to_string(repo().join("SPEC.md")).expect("the SPEC");
    let home = std::env::temp_dir().join(format!(
        "api-bones-sdk-gen-wrapper-{}-uncovered-home",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).expect("a directory");
    let altered = spec.replacen(
        "  sdk-call:\n    contract: tests/sdk-call/features/sdk_call.feature\n    l2_methods:\n",
        "  sdk-call:\n    contract: tests/sdk-call/features/sdk_call.feature\n    l2_methods:\n      contract.v1.NumbersService/Unserved:\n        rust: [unserved]\n        typescript: [unserved]\n",
        1,
    );
    assert_ne!(altered, spec, "the sdk-call endpoints are extended");
    fs::write(home.join("SPEC.md"), altered).expect("the SPEC");
    link_runtime(&home);
    let stderr = refusal("uncovered", &home.join("SPEC.md"), Some(PACKAGE), true);
    assert!(
        stderr.contains(
            "surface `sdk-call` lists package `@brefwiz/api-bones-test-service-sdk` and names endpoint `contract.v1.NumbersService/Unserved`, which no export of `api-bones-test-service-l2` serves"
        ),
        "{stderr}"
    );
    fs::remove_dir_all(&home).expect("cleaned");
}

#[test]
fn size_reports_the_schema_and_the_byte_count() {
    let dir = std::env::temp_dir().join(format!("api-bones-sdk-gen-size-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ts")).expect("a directory");
    fs::write(dir.join("m.wasm"), [0u8; 12]).expect("a module");
    fs::write(dir.join("glue.js"), "export {};\n").expect("a glue");
    fs::write(dir.join("ts/client.ts"), "export {};\n").expect("a source");
    let output = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-gen"))
        .args(["wrapper", "size", "--crate-name", "numbers", "--wasm"])
        .arg(dir.join("m.wasm"))
        .arg("--glue")
        .arg(dir.join("glue.js"))
        .arg("--typescript")
        .arg(dir.join("ts"))
        .output()
        .expect("the generator runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let recorded = Command::new(env!("CARGO_BIN_EXE_api-bones-sdk-gen"))
        .args(["wrapper", "size", "--crate-name", "numbers", "--wasm"])
        .arg(dir.join("m.wasm"))
        .arg("--glue")
        .arg(dir.join("glue.js"))
        .arg("--typescript")
        .arg(dir.join("ts"))
        .arg("--record")
        .arg(&dir)
        .output()
        .expect("the generator runs");
    assert!(
        recorded.status.success(),
        "{}",
        String::from_utf8_lossy(&recorded.stderr)
    );
    assert!(recorded.stdout.is_empty());
    assert_eq!(
        fs::read(dir.join("sdk-size.json")).expect("a record"),
        output.stdout
    );
    fs::remove_dir_all(&dir).expect("cleaned");
    let document: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("a JSON document");
    assert_eq!(document["schema"], "api-bones.sdk-size/v1");
    assert_eq!(document["crate"], "numbers");
    assert_eq!(document["wasm"]["raw"], 12);
    assert_eq!(document["glue"]["raw"], 11);
    assert_eq!(document["typescript"]["raw"], 11);
}

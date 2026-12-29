// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `features/sdk_wrapper_package.feature`.
//!
//! The wrapper generator is build tooling no SDK call reaches (SPEC.md
//! `internal_behavior_owners`); each scenario writes a service of Layer 2
//! crates to a scratch directory and runs the generator over it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cucumber::gherkin::Step;
use cucumber::{World, given, then, when};

#[path = "common/generator.rs"]
mod generator;
#[path = "common/scratch.rs"]
mod scratch;

use generator::generator_command;
use scratch::Scratch;

#[derive(Default, World)]
struct WrapperWorld {
    /// A scratch directory holding one service: its SPEC, its crates and the
    /// output directory of each crate's wrapper.
    service: Option<Scratch>,
    /// The package a published-only build writes.
    published_only: Option<Scratch>,
    /// Each crate with the package its tracked manifest names.
    crates: BTreeMap<String, String>,
    /// The packages the SPEC lists, when it lists fewer than the crates name.
    spec_packages: Option<Vec<String>>,
    /// The surfaces whose TypeScript target is another package than the
    /// crate's own, by surface id.
    retargeted: BTreeMap<String, String>,
    /// Endpoints a surface names that its crate does not serve.
    unserved: BTreeMap<String, String>,
    /// Async exports of a crate: (Type, surface, Rust method), by crate.
    exports: BTreeMap<String, Vec<(String, String, String)>>,
    /// The (Type, Rust method) of the exports that are sync instead.
    sync_exports: BTreeSet<(String, String)>,
    /// The (Type, Rust method) of the exports that take an optional argument;
    /// a sync one answers nothing.
    optional_exports: BTreeSet<(String, String)>,
    /// The generator command over the written service.
    generator: Option<tokio::process::Command>,
    /// The crate `generator` generates the wrapper of.
    generator_crate: String,
    /// Endpoints a surface serves: (endpoint, Rust method), by surface.
    served: BTreeMap<String, Vec<(String, String)>>,
    outcomes: BTreeMap<String, Output>,
    /// The proto of the options message of the client of a crate, by crate.
    options: BTreeMap<String, String>,
    /// The directory a TypeScript generation is told to bind, when one is.
    bindings: Option<String>,
    /// The language and package of each surface of a native-language SPEC.
    native_packages: Vec<(String, String)>,
    /// Per crate, the static export that takes the eight-field message whole:
    /// (Rust method, message).
    whole: BTreeMap<String, (String, String)>,
    /// Per crate, the fields of the whole message from the first through the
    /// second that are members of the oneof named third.
    whole_oneof: BTreeMap<String, (String, String, String)>,
    /// Per crate, the oneof of the arguments message of the host interface
    /// method.
    host_oneof: BTreeMap<String, String>,
    /// Per crate, the error type the host interface method answers with.
    host_error: BTreeMap<String, String>,
    /// The crates whose export retains a host interface that declares no
    /// supertrait.
    host_retained: BTreeSet<String>,
    /// Peer SDK crates the SPEC lists, each with its TypeScript packages.
    peer_listed: BTreeMap<String, Vec<String>>,
    /// Messages a crate's contract declares beyond what other steps write.
    declared: BTreeMap<String, String>,
}

/// The fields of the eight-field message.
const EIGHT_FIELDS: [(&str, &str); 8] = [
    ("string", "name"),
    ("uint32", "quantity"),
    ("bool", "active"),
    ("double", "ratio"),
    ("int64", "offset"),
    ("string", "note"),
    ("int32", "limit"),
    ("uint64", "serial"),
];

impl std::fmt::Debug for WrapperWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WrapperWorld").finish()
    }
}

impl WrapperWorld {
    fn root(&mut self) -> PathBuf {
        self.service
            .get_or_insert_with(|| Scratch::new("api-bones-sdk-wrapper-package"))
            .path()
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    /// The SPEC: one surface per crate, whose TypeScript target is the
    /// crate's package unless a step moved it.
    fn write_spec(&mut self) {
        let mut spec = String::from("---\nservice: acme\nsdk_surfaces:\n");
        for (name, package) in &self.crates {
            let surface = format!("s-{name}");
            let target = self.retargeted.get(&surface).unwrap_or(package);
            if self
                .spec_packages
                .as_ref()
                .is_some_and(|listed| !listed.contains(target))
            {
                continue;
            }
            spec.push_str(&self.surface_entry(&surface, target));
        }
        // A surface an export names beyond the crate's own default.
        let mut extra: Vec<(String, String)> = Vec::new();
        for (name, list) in &self.exports {
            for (_, surface, _) in list {
                if !self
                    .crates
                    .keys()
                    .any(|krate| format!("s-{krate}") == *surface)
                {
                    extra.push((surface.clone(), self.crates[name].clone()));
                }
            }
        }
        let mut seen = Vec::new();
        for (surface, package) in extra {
            if !seen.contains(&surface) {
                spec.push_str(&self.surface_entry(&surface, &package));
                seen.push(surface);
            }
        }
        // A surface that does not export keeps the crate's own package listed.
        for (name, package) in &self.crates {
            if self.retargeted.contains_key(&format!("s-{name}")) {
                spec.push_str(&format!(
                    "  other-{name}:\n    targets:\n      typescript:\n        packages: [\"{package}\"]\n"
                ));
            }
        }
        for (krate, packages) in &self.peer_listed {
            let packages = packages.join("\", \"");
            spec.push_str(&format!(
                "  s-{krate}:\n    targets:\n      rust:\n        packages: [\"{krate}\"]\n      typescript:\n        packages: [\"{packages}\"]\n"
            ));
        }
        spec.push_str("---\n");
        let root = self.root();
        fs::write(root.join("SPEC.md"), spec).expect("a SPEC");
    }

    fn surface_entry(&self, surface: &str, target: &str) -> String {
        let mut entry = format!("  {surface}:\n");
        let served = self.served.get(surface);
        if self.unserved.contains_key(surface) || served.is_some() {
            entry.push_str("    l2_methods:\n");
            if let Some(endpoint) = self.unserved.get(surface) {
                entry.push_str(&format!(
                    "      {endpoint}:\n        rust: [unserved]\n        typescript: [unserved]\n"
                ));
            }
            for (endpoint, method) in served.into_iter().flatten() {
                entry.push_str(&format!(
                    "      {endpoint}:\n        rust: [{method}]\n        typescript: [{method}]\n"
                ));
            }
        }
        entry.push_str(&format!(
            "    targets:\n      typescript:\n        packages: [\"{target}\"]\n"
        ));
        entry
    }

    fn write_exports(&mut self, name: &str) {
        let Some(list) = self.exports.get(name).cloned() else {
            return;
        };
        let source: String = list
            .iter()
            .map(|(ty, surface, method)| {
                let key = (ty.clone(), method.clone());
                let (sync, optional) = (
                    self.sync_exports.contains(&key),
                    self.optional_exports.contains(&key),
                );
                let export = if sync && optional {
                    format!(
                        "#[export(sync, args = generated::acme::v1::OptionalArgs)]\n    pub fn {method}(&self, label: Option<String>) {{ body() }}"
                    )
                } else if sync {
                    format!("#[export(sync)]\n    pub fn {method}(&self) -> String {{ body() }}")
                } else if optional {
                    format!(
                        "#[export(args = generated::acme::v1::OptionalArgs)]\n    pub async fn {method}(&self, label: Option<String>) -> Result<generated::acme::v1::Empty, Error> {{ body() }}"
                    )
                } else {
                    format!(
                        "#[export]\n    pub async fn {method}(&self) -> Result<generated::acme::v1::Empty, Error> {{ body() }}"
                    )
                };
                format!("#[client(surface = \"{surface}\")]\nimpl {ty} {{\n    {export}\n}}\n")
            })
            .collect();
        let path = self.root().join("crates").join(name).join("src/lib.rs");
        fs::write(path, source).expect("a source");
    }

    fn write_crate(&mut self, name: &str, wasm_of: Option<&str>) {
        let dir = self.root().join("crates").join(name);
        fs::create_dir_all(dir.join("src")).expect("a crate");
        let (features, dependencies) = match wasm_of {
            Some(other) => (
                format!("[features]\nwasm = [\"{other}/wasm\"]\n"),
                format!("[dependencies]\n{other} = {{ path = \"../{other}\", optional = true }}\n"),
            ),
            None => ("[features]\nwasm = []\n".to_owned(), String::new()),
        };
        fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\nlicense = \"MIT\"\npublish = false\n\n{features}\n{dependencies}"
            ),
        )
        .expect("a manifest");
        let client = format!("{}Client", name.to_uppercase());
        fs::write(
            dir.join("src/lib.rs"),
            format!(
                "#[client(surface = \"s-{name}\")]\nimpl {client} {{\n    #[export(sync)]\n    pub fn label(&self) -> String {{ body() }}\n}}\n"
            ),
        )
        .expect("a source");
        lock(&dir);
    }

    fn out(&mut self, name: &str) -> PathBuf {
        self.root().join(format!("{name}-sdk"))
    }

    /// A `from_host` taking the options message the crate declares.
    fn write_options_constructor(&mut self, name: &str) {
        if !self.options.contains_key(name) {
            return;
        }
        let path = self.root().join("crates").join(name).join("src/lib.rs");
        let source = fs::read_to_string(&path).expect("a source");
        let source = source.replace(
            "{\n    #[export(sync)]",
            "{\n    pub fn from_host(base_url: String, host: JsValue, options: generated::acme::v1::ClientOptions) -> Result<Self, Error> { body() }\n    #[export(sync)]",
        );
        fs::write(path, source).expect("a source");
    }

    /// The crate's one client declares only the static export that takes its
    /// arguments message whole.
    fn write_whole(&mut self, name: &str) {
        let Some((method, message)) = self.whole.get(name).cloned() else {
            return;
        };
        let client = format!("{}Client", name.to_uppercase());
        let path = self.root().join("crates").join(name).join("src/lib.rs");
        fs::write(
            path,
            format!(
                "#[client(surface = \"s-{name}\")]\nimpl {client} {{\n    #[export(sync, args = generated::acme::v1::{message})]\n    pub fn {method}(request: generated::acme::v1::{message}) -> generated::acme::v1::{message} {{ request }}\n}}\n"
            ),
        )
        .expect("a source");
    }

    /// Rewrites the crate's client to export a method over a host interface
    /// whose method arguments declare a oneof, or whose method answers an
    /// error type.
    fn write_host(&mut self, name: &str) {
        let error = self.host_error.get(name);
        let retained = self.host_retained.contains(name);
        if error.is_none() && !retained && !self.host_oneof.contains_key(name) {
            return;
        }
        let answer = error.map_or_else(
            || "bool".to_owned(),
            |error| format!("Result<bool, {error}>"),
        );
        let client = format!("{}Client", name.to_uppercase());
        let taken = if retained {
            "std::sync::Arc<dyn Claims>"
        } else {
            "&dyn Claims"
        };
        let path = self.root().join("crates").join(name).join("src/lib.rs");
        fs::write(
            path,
            format!(
                "#[client(host, proto = generated::acme::v1)]\npub trait Claims {{\n    #[export(sync, args = generated::acme::v1::ClaimArgs)]\n    fn claim_it(&self, id: &str, tag: Vec<u8>) -> {answer};\n}}\n#[client(surface = \"s-{name}\", proto = generated::acme::v1)]\nimpl {client} {{\n    #[export(sync, args = generated::acme::v1::TakeArgs)]\n    pub fn take(&self, claims: {taken}, id: String) -> bool {{ body() }}\n}}\n"
            ),
        )
        .expect("a source");
    }

    /// The messages the crate's exports take, beyond its options.
    fn messages(&self, name: &str) -> String {
        let mut text = self.declared.get(name).cloned().unwrap_or_default();
        if !self.optional_exports.is_empty() {
            text.push_str("message OptionalArgs {\n  optional string label = 1;\n}\n");
        }
        if let Some((_, message)) = self.whole.get(name) {
            text.push_str(&format!("message {message} {{\n"));
            let wrapped = self.whole_oneof.get(name);
            for (number, (ty, field)) in (1..).zip(EIGHT_FIELDS) {
                if let Some((first, _, oneof)) = wrapped
                    && first == field
                {
                    text.push_str(&format!("  oneof {oneof} {{\n"));
                }
                text.push_str(&format!("  {ty} {field} = {number};\n"));
                if wrapped.is_some_and(|(_, last, _)| last == field) {
                    text.push_str("  }\n");
                }
            }
            text.push_str("}\n");
        }
        if let Some(oneof) = self.host_oneof.get(name) {
            text.push_str(&format!(
                "message ClaimArgs {{\n  string id = 1;\n  oneof {oneof} {{\n    bytes tag = 2;\n  }}\n}}\nmessage TakeArgs {{\n  string id = 1;\n}}\n"
            ));
        }
        text
    }

    fn generate(&mut self, name: &str) {
        let output = self.command(name).output().expect("the generator runs");
        self.outcomes.insert(name.to_owned(), output);
    }

    /// The endpoints the snapshot of the crate `name` lists for `method` on
    /// the Type `ty`.
    fn endpoints(&mut self, name: &str, method: &str, ty: &str) -> serde_json::Value {
        let path = self.out(name).join("l2-methods.json");
        let snapshot: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).expect("a snapshot")).expect("json");
        snapshot["methods"]
            .as_array()
            .expect("methods")
            .iter()
            .find(|m| m["type"] == ty && m["rust"] == method)
            .unwrap_or_else(|| panic!("no `{method}` on `{ty}`: {snapshot}"))["endpoints"]
            .clone()
    }

    /// Writes the service and answers the command that generates the wrapper of
    /// the crate `name`.
    fn command(&mut self, name: &str) -> Command {
        self.write_exports(name);
        self.write_whole(name);
        self.write_options_constructor(name);
        self.write_host(name);
        self.write_spec();
        let root = self.root();
        let descriptor = root.join("contract.fds");
        let protos = root.join("proto");
        fs::create_dir_all(protos.join("acme/v1")).expect("a proto directory");
        let messages = self.messages(name);
        let vocabulary = if messages.contains("(bones.v1.") {
            "import \"bones/v1/annotations.proto\";\n"
        } else {
            ""
        };
        let boundary = if messages.contains("bones.sdk.v1.") {
            "import \"bones/sdk/v1/boundary.proto\";\n"
        } else {
            ""
        };
        fs::write(
            protos.join("acme/v1/acme.proto"),
            format!(
                "syntax = \"proto3\";\npackage acme.v1;\nimport \"google/protobuf/empty.proto\";\nimport \"google/protobuf/wrappers.proto\";\n{vocabulary}{boundary}message Empty {{}}\n{}{messages}",
                self.options.get(name).map_or("", String::as_str),
            ),
        )
        .expect("a proto");
        let shipped = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../api-bones-protos/proto"
        ));
        let mut compiler =
            protox::Compiler::new([protos.as_path(), shipped]).expect("include paths");
        compiler.include_imports(true);
        compiler
            .open_file("acme/v1/acme.proto")
            .expect("a valid proto");
        fs::write(&descriptor, compiler.encode_file_descriptor_set()).expect("a descriptor set");
        let mut command = generator_command();
        command
            .args(["wrapper", "typescript", "--crate"])
            .arg(root.join("crates").join(name))
            .arg("--spec")
            .arg(root.join("SPEC.md"))
            .args([
                "--wasm-sha256",
                "abababababababababababababababababababababababababababababababab",
                "--descriptor",
            ])
            .arg(&descriptor)
            .arg("--out")
            .arg(self.out(name))
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        if let Some(bindings) = &self.bindings {
            command.args(["--bindings", bindings]);
        }
        command
    }
}

#[given(expr = "a service with the crate {string} published as {string}")]
#[given(expr = "the crate {string} published as {string}")]
fn given_crate(world: &mut WrapperWorld, name: String, package: String) {
    world.write_crate(&name, None);
    let out = world.out(&name);
    fs::create_dir_all(&out).expect("an output directory");
    fs::write(
        out.join("package.json"),
        format!("{{\"name\":\"{package}\"}}"),
    )
    .expect("a manifest");
    WrapperWorld::git(&out, &["init", "-q"]);
    WrapperWorld::git(&out, &["add", "package.json"]);
    world.crates.insert(name, package);
}

/// Writes `text` at `relative` in the output of the crate `name` and tracks it.
fn track_in_output(world: &mut WrapperWorld, name: &str, relative: &str, text: &str) {
    let out = world.out(name);
    let target = out.join(relative);
    fs::create_dir_all(target.parent().expect("a parent")).expect("a directory");
    fs::write(&target, text).expect("a file");
    WrapperWorld::git(&out, &["add", relative]);
}

/// The docstring of `step`, as written in the feature.
fn docstring(step: &Step) -> &str {
    step.docstring.as_deref().expect("a docstring")
}

#[given(expr = "the crate {string} has the source")]
fn given_source(world: &mut WrapperWorld, name: String, step: &Step) {
    let path = world.root().join("crates").join(name).join("src/lib.rs");
    fs::write(path, docstring(step)).expect("a source");
}

#[given(expr = "the contract of the crate {string} also declares")]
fn given_declared(world: &mut WrapperWorld, name: String, step: &Step) {
    let text = format!("{}\n", docstring(step).trim());
    world.declared.entry(name).or_default().push_str(&text);
}

#[given(expr = "the workspace of the crate {string} holds the peer crate {string}")]
fn given_peer_crate(world: &mut WrapperWorld, name: String, peer: String) {
    let dir = world.root().join("crates").join(name);
    let member = dir.join(&peer);
    fs::create_dir_all(member.join("src")).expect("a peer crate");
    fs::write(
        member.join("Cargo.toml"),
        format!("[package]\nname = \"{peer}\"\nversion = \"1.2.3\"\nedition = \"2024\"\n"),
    )
    .expect("a peer manifest");
    fs::write(member.join("src/lib.rs"), "").expect("a peer source");
    let cargo = dir.join("Cargo.toml");
    let mut text = fs::read_to_string(&cargo).expect("a crate manifest");
    if !text.contains("[dependencies]") {
        text.push_str("[dependencies]\n");
    }
    text.push_str(&format!("{peer} = {{ path = \"{peer}\" }}\n"));
    // A path dependency is a workspace member only under a `[workspace]`.
    if !text.contains("[workspace]") {
        text = format!("[workspace]\n{text}");
    }
    fs::write(&cargo, text).expect("a crate manifest");
    lock(&dir);
}

#[given(expr = "the SPEC lists the peer crate {string} for the TypeScript package {string}")]
fn given_peer_listed(world: &mut WrapperWorld, peer: String, package: String) {
    world.peer_listed.entry(peer).or_default().push(package);
}

#[given("the service directory is a git repository")]
fn given_service_repository(world: &mut WrapperWorld) {
    let root = world.root();
    WrapperWorld::git(&root, &["init", "-q"]);
}

#[given(expr = "the service repository tracks the package.json of the peer {string} at {string}")]
fn given_peer_manifest(world: &mut WrapperWorld, package: String, directory: String) {
    let root = world.root();
    fs::create_dir_all(root.join(&directory)).expect("a peer directory");
    let manifest = format!("{directory}/package.json");
    fs::write(root.join(&manifest), format!("{{\"name\":\"{package}\"}}")).expect("a manifest");
    WrapperWorld::git(&root, &["add", &manifest]);
}

#[when(expr = "the {string} wrapper of the crate {string} is generated over its bindings")]
fn when_native(world: &mut WrapperWorld, language: String, name: String) {
    let (file, text, package) = match language.as_str() {
        "kotlin" => (
            "acme.kt",
            "package uniffi.acme\n\nclass FfiHandle\n",
            "com.acme.alpha",
        ),
        "swift" => ("acme.swift", "public class FfiHandle {}\n", "AcmeAlpha"),
        other => panic!("no native wrapper `{other}`"),
    };
    generate_native(world, &language, &name, file, text, package);
}

#[given(expr = "the output of the crate {string} tracks the hand-written file {string}")]
fn given_hand_written(world: &mut WrapperWorld, name: String, relative: String) {
    track_in_output(world, &name, &relative, "export const written = 1;\n");
}

#[given(expr = "the output of the crate {string} tracks the generated file {string}")]
fn given_generated(world: &mut WrapperWorld, name: String, relative: String) {
    track_in_output(
        world,
        &name,
        &relative,
        "// SPDX-License-Identifier: MIT\n// Generated by api-bones-sdk-gen; do not edit.\nexport {};\n",
    );
}

#[given(expr = "the crate {string} is licensed {string} and publishes to a registry")]
fn given_published(world: &mut WrapperWorld, name: String, license: String) {
    let root = world.root();
    let cargo = root.join("crates").join(&name).join("Cargo.toml");
    let text = fs::read_to_string(&cargo).expect("a crate manifest");
    let text = text
        .replace("license = \"MIT\"", &format!("license = \"{license}\""))
        .replace("publish = false\n", "");
    fs::write(&cargo, text).expect("a crate manifest");
    let runtime = root.join("api-bones-sdk-runtime-ts");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    fs::write(
        runtime.join("package.json"),
        "{\"name\":\"@brefwiz/api-bones-sdk-runtime\",\"publishConfig\":{\"registry\":\"https://registry.acme.test/npm/\"}}",
    )
    .expect("a runtime manifest");
}

#[given(expr = "the client options of the crate {string} declare the field {string}")]
fn given_options_field(world: &mut WrapperWorld, name: String, field: String) {
    world.options.insert(
        name,
        format!("message ClientOptions {{\n  string {field} = 1;\n}}\n"),
    );
}

#[given(expr = "the client options of the crate {string} nest a message with the field {string}")]
fn given_options_nested(world: &mut WrapperWorld, name: String, field: String) {
    world.options.insert(
        name,
        format!(
            "message Extras {{\n  string {field} = 1;\n}}\nmessage ClientOptions {{\n  Extras extras = 1;\n}}\n"
        ),
    );
}

#[given(expr = "the client options of the crate {string} declare the oneof {string}")]
fn given_options_oneof(world: &mut WrapperWorld, name: String, oneof: String) {
    world.options.insert(
        name,
        format!("message ClientOptions {{\n  oneof {oneof} {{\n    string tenant = 1;\n  }}\n}}\n"),
    );
}

#[given(
    expr = "the message the crate {string} takes whole declares the fields {string} through {string} as the oneof {string}"
)]
fn given_whole_oneof(
    world: &mut WrapperWorld,
    name: String,
    first: String,
    last: String,
    oneof: String,
) {
    world.whole_oneof.insert(name, (first, last, oneof));
}

#[given(
    expr = "the crate {string} takes a host interface whose method arguments declare the oneof {string}"
)]
fn given_host_oneof(world: &mut WrapperWorld, name: String, oneof: String) {
    world.host_oneof.insert(name, oneof);
}

#[given(expr = "the crate {string} takes a host interface whose method answers the error {string}")]
fn given_host_error(world: &mut WrapperWorld, name: String, error: String) {
    world.host_error.insert(name, error);
}

#[given(expr = "the crate {string} retains a host interface without MaybeSend and MaybeSync")]
fn given_host_retained(world: &mut WrapperWorld, name: String) {
    world.host_retained.insert(name);
}

#[given(expr = "the generator is given the bindings directory {string}")]
fn given_bindings(world: &mut WrapperWorld, directory: String) {
    world.bindings = Some(directory);
}

#[given(expr = "a SPEC listing the Kotlin package {string}")]
#[given(expr = "the SPEC also lists the Kotlin package {string}")]
fn given_native_package(world: &mut WrapperWorld, package: String) {
    world.native_packages.push(("kotlin".to_owned(), package));
}

#[given(expr = "the SPEC lists only the package {string}")]
fn given_spec_lists_only(world: &mut WrapperWorld, package: String) {
    world.spec_packages = Some(vec![package]);
}

#[given(expr = "the package.json of the crate {string} is not tracked by git")]
fn given_untracked(world: &mut WrapperWorld, name: String) {
    let out = world.out(&name);
    WrapperWorld::git(&out, &["rm", "-q", "--cached", "package.json"]);
}

#[given(expr = "the crate {string} has no package.json")]
fn given_no_manifest(world: &mut WrapperWorld, name: String) {
    let out = world.out(&name);
    fs::remove_file(out.join("package.json")).expect("a manifest to remove");
}

#[given(expr = "the SPEC moves the surface {string} to the package {string}")]
fn given_surface_retargeted(world: &mut WrapperWorld, surface: String, package: String) {
    world.retargeted.insert(surface, package);
}

#[given(expr = "the surface {string} names the endpoint {string}")]
fn given_unserved(world: &mut WrapperWorld, surface: String, endpoint: String) {
    world.unserved.insert(surface, endpoint);
}

#[given(expr = "the crate {string} enables the wasm feature of the crate {string}")]
fn given_foreign_wasm(world: &mut WrapperWorld, name: String, other: String) {
    world.write_crate(&other, None);
    world.write_crate(&name, Some(&other));
}

#[given(expr = "the crate {string} exports {string} on the Type {string} of the surface {string}")]
fn given_export(
    world: &mut WrapperWorld,
    name: String,
    method: String,
    ty: String,
    surface: String,
) {
    world
        .exports
        .entry(name)
        .or_default()
        .push((ty, surface, method));
}

#[given(
    expr = "the crate {string} exports {string} with an optional argument on the Type {string} of the surface {string}"
)]
fn given_optional_export(
    world: &mut WrapperWorld,
    name: String,
    method: String,
    ty: String,
    surface: String,
) {
    world.optional_exports.insert((ty.clone(), method.clone()));
    given_export(world, name, method, ty, surface);
}

#[given(
    expr = "the crate {string} exports the sync {string} on the Type {string} of the surface {string}"
)]
fn given_sync_export(
    world: &mut WrapperWorld,
    name: String,
    method: String,
    ty: String,
    surface: String,
) {
    world.sync_exports.insert((ty.clone(), method.clone()));
    given_export(world, name, method, ty, surface);
}

#[given(
    expr = "the crate {string} exports the sync {string} with an optional argument on the Type {string} of the surface {string}"
)]
fn given_sync_optional_export(
    world: &mut WrapperWorld,
    name: String,
    method: String,
    ty: String,
    surface: String,
) {
    world.optional_exports.insert((ty.clone(), method.clone()));
    given_sync_export(world, name, method, ty, surface);
}

fn add_export(world: &mut WrapperWorld, name: &str, method: &str, attributes: &str) {
    let path = world.root().join("crates").join(name).join("src/lib.rs");
    let source = fs::read_to_string(&path).expect("a source");
    let body = source.trim_end().strip_suffix('}').expect("a client");
    fs::write(
        path,
        format!("{body}    {attributes}\n    pub fn {method}(&self) -> String {{ body() }}\n}}\n"),
    )
    .expect("a source");
}

#[given(expr = "the crate {string} exports {string} under the condition {string}")]
fn given_conditional_export(world: &mut WrapperWorld, name: String, method: String, cfg: String) {
    add_export(
        world,
        &name,
        &method,
        &format!("#[cfg({cfg})]\n    #[export(sync)]"),
    );
}

#[given(expr = "the crate {string} has the test_only export {string}")]
fn given_test_only_export(world: &mut WrapperWorld, name: String, method: String) {
    let attributes = "#[cfg(feature = \"seed\")]\n    #[export(sync, test_only)]";
    add_export(world, &name, &method, attributes);
}

#[when(expr = "the {string} wrapper of the crate {string} is generated over leaked bindings")]
fn when_leaked(world: &mut WrapperWorld, language: String, name: String) {
    let (file, text, package) = match language.as_str() {
        "kotlin" => (
            "leaked.kt",
            include_str!("../../../api-bones-sdk-gen/tests/fixtures/release-leak/leaked.kt"),
            "com.acme.alpha",
        ),
        "swift" => (
            "leaked.swift",
            include_str!("../../../api-bones-sdk-gen/tests/fixtures/release-leak/leaked.swift"),
            "AcmeAlpha",
        ),
        other => panic!("no native wrapper `{other}`"),
    };
    generate_native(world, &language, &name, file, text, package);
}

/// Generates the `language` wrapper of the crate `name`, listed as `package`,
/// over one bindings file.
fn generate_native(
    world: &mut WrapperWorld,
    language: &str,
    name: &str,
    file: &str,
    text: &str,
    package: &str,
) {
    let root = world.root();
    let bindings = root.join("bindings");
    fs::create_dir_all(&bindings).expect("a bindings directory");
    fs::write(bindings.join(file), text).expect("bindings");
    let spec = root.join("SPEC.md");
    fs::write(
        &spec,
        format!(
            "---\nservice: acme\nsdk_surfaces:\n  s-{name}:\n    targets:\n      {language}:\n        packages: [\"{package}\"]\n---\n"
        ),
    )
    .expect("a SPEC");
    // Each refusal comes before the descriptor set is held to the exports.
    let protos = root.join("leak-proto");
    fs::create_dir_all(&protos).expect("a proto directory");
    fs::write(
        protos.join("leak.proto"),
        "syntax = \"proto3\";\npackage acme.v1;\n",
    )
    .expect("a proto");
    let mut compiler = protox::Compiler::new([&protos]).expect("include paths");
    compiler.open_file("leak.proto").expect("a valid proto");
    let descriptor = root.join("leak.binpb");
    fs::write(&descriptor, compiler.encode_file_descriptor_set()).expect("a descriptor set");
    let output = generator_command()
        .args(["wrapper", language, "--crate"])
        .arg(root.join("crates").join(name))
        .arg("--spec")
        .arg(&spec)
        .arg("--descriptor")
        .arg(&descriptor)
        .arg("--bindings")
        .arg(&bindings)
        .arg("--out")
        .arg(root.join("native-out"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .output()
        .expect("the generator runs");
    world.outcomes.insert(name.to_owned(), output);
}

/// Every file at or under `path`.
fn files_under(path: &Path) -> Vec<PathBuf> {
    if !path.is_dir() {
        return vec![path.to_owned()];
    }
    fs::read_dir(path)
        .expect("a directory")
        .flat_map(|entry| files_under(&entry.expect("an entry").path()))
        .collect()
}

/// Every file the manifest at `out` lists in `files`, and the manifest.
fn published(out: &Path) -> Vec<PathBuf> {
    let manifest = fs::read_to_string(out.join("package.json")).expect("a manifest");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).expect("JSON");
    let mut files = vec![out.join("package.json")];
    for entry in manifest["files"].as_array().expect("a files list") {
        let path = out.join(entry.as_str().expect("a path"));
        // A generation that is not compiled yet has no `dist`.
        if path.exists() {
            files.extend(files_under(&path));
        }
    }
    files
}

fn assert_unnamed(files: &[PathBuf], word: &str) {
    for file in files {
        let bytes = fs::read(file).expect("a published file");
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(word), "{} names `{word}`", file.display());
    }
}

#[then(expr = "no published source of the crate {string} names {string}")]
fn then_unnamed(world: &mut WrapperWorld, name: String, word: String) {
    let out = world.out(&name);
    let mut files = published(&out);
    files.extend(files_under(&out.join("src")));
    files.extend([out.join("api-surface.d.ts"), out.join("l2-methods.json")]);
    assert_unnamed(&files, &word);
}

const TEST_SERVICE_PACKAGE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../api-bones-test-service-sdk-ts"
);

#[given("the built wrapper of the test service")]
fn given_built(_world: &mut WrapperWorld) {
    assert!(
        Path::new(TEST_SERVICE_PACKAGE).join("dist").is_dir(),
        "the test-service wrapper is not built: build it with `wrapper build-ts` first"
    );
}

/// The repository root, which the build of the test service runs in.
const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The package `tracked` of the test service as a fresh checkout holds it: its tracked
/// manifest, lockfile and size record. It is a direct child of the repository,
/// so the runtime link the lockfile records resolves from it.
fn empty_package(world: &mut WrapperWorld, tracked: &str) -> PathBuf {
    let package = Scratch::within(Path::new(REPOSITORY), ".published-only");
    let out = package.path();
    world.published_only = Some(package);
    for file in ["package.json", "package-lock.json", "sdk-size.json"] {
        fs::copy(Path::new(tracked).join(file), out.join(file)).expect(file);
    }
    WrapperWorld::git(&out, &["init", "-q"]);
    WrapperWorld::git(&out, &["add", "package.json"]);
    out
}

#[when(expr = "the test service wrapper is built with {string} into an empty package")]
fn when_built_with(world: &mut WrapperWorld, flag: String) {
    let out = empty_package(world, TEST_SERVICE_PACKAGE);
    let output = generator_command()
        .args(["wrapper", "build-ts", "--crate", "tests/l2", "--descriptor"])
        .arg("api-bones-test-service-ts/dist/contract.binpb")
        .arg("--out")
        .arg(&out)
        .arg(&flag)
        .current_dir(REPOSITORY)
        .output()
        .expect("the generator runs");
    world.outcomes.insert("published-only".to_owned(), output);
}

#[given(expr = "the test service crate {string}, whose manifest declares no crate-type")]
fn given_no_crate_type(_world: &mut WrapperWorld, krate: String) {
    let manifest = Path::new(REPOSITORY).join(krate).join("Cargo.toml");
    let text = fs::read_to_string(&manifest).expect("the manifest");
    assert!(
        !text.contains("crate-type"),
        "{} declares a crate-type",
        manifest.display()
    );
}

#[when(expr = "the wrapper of {string} is built into an empty copy of {string}")]
fn when_built_into_copy(world: &mut WrapperWorld, krate: String, tracked: String) {
    let out = empty_package(world, &format!("{REPOSITORY}/{tracked}"));
    let output = generator_command()
        .args(["wrapper", "build-ts", "--crate", &krate, "--descriptor"])
        .arg("api-bones-test-service-ts/dist/contract.binpb")
        .arg("--out")
        .arg(&out)
        .current_dir(REPOSITORY)
        .output()
        .expect("the generator runs");
    world.outcomes.insert(krate, output);
}

#[then(expr = "that package holds the built module {string}")]
fn then_holds_module(world: &mut WrapperWorld, module: String) {
    let out = world.published_only.as_ref().expect("a build").path();
    let path = out.join("dist/generated-l2").join(module);
    assert!(path.is_file(), "{} is not built", path.display());
}

#[then("that package is built and holds no test-only entry")]
fn then_no_test_only(world: &mut WrapperWorld) {
    let out = world
        .published_only
        .as_ref()
        .expect("a published-only build")
        .path();
    assert!(out.join("dist").is_dir(), "the package is not built");
    assert!(
        !out.join("test-only").exists(),
        "a test-only entry was written"
    );
}

#[then(expr = "no file the package publishes names {string}")]
fn then_built_unnamed(_world: &mut WrapperWorld, word: String) {
    let files = published(Path::new(TEST_SERVICE_PACKAGE));
    assert!(files.len() > 1, "the package publishes nothing");
    assert_unnamed(&files, &word);
}

#[then(expr = "the test-only entry of the package names {string}")]
fn then_test_only_names(_world: &mut WrapperWorld, word: String) {
    let entry = Path::new(TEST_SERVICE_PACKAGE).join("test-only/dist");
    assert!(
        files_under(&entry).iter().any(|file| {
            String::from_utf8_lossy(&fs::read(file).expect("a file")).contains(&word)
        }),
        "no file of {} names `{word}`",
        entry.display()
    );
}

#[then("the npm tarball of the package holds no test-only file")]
fn then_tarball(_world: &mut WrapperWorld) {
    let output = std::process::Command::new("npm")
        .args(["pack", "--dry-run", "--json", "--ignore-scripts"])
        .current_dir(TEST_SERVICE_PACKAGE)
        .output()
        .expect("npm runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listing: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    let files = listing[0]["files"].as_array().expect("a file list");
    assert!(!files.is_empty(), "the tarball is empty");
    for file in files {
        let path = file["path"].as_str().expect("a path");
        assert!(!path.starts_with("test-only/"), "the tarball holds {path}");
    }
}

#[given(expr = "the generator is prepared for the crate {string}")]
fn given_prepared(world: &mut WrapperWorld, name: String) {
    world.generator = Some(tokio::process::Command::from(world.command(&name)));
    world.generator_crate = name;
}

#[given(expr = "the crate {string} exports {string} taking the eight-field message {string} whole")]
fn given_whole(world: &mut WrapperWorld, name: String, method: String, message: String) {
    world.whole.insert(name, (method, message));
}

#[given(expr = "the surface {string} serves the endpoint {string} through {string}")]
fn given_served(world: &mut WrapperWorld, surface: String, endpoint: String, method: String) {
    world
        .served
        .entry(surface)
        .or_default()
        .push((endpoint, method));
}

/// A complete snapshot document, as a JSON value, for the crate `name`.
fn snapshot(world: &WrapperWorld, name: &str, schema: &str) -> serde_json::Value {
    serde_json::json!({
        "schema": schema,
        "service": "acme",
        "crate": name,
        "package": world.crates[name],
        "methods": [{
            "export": "acme__Device__authorize",
            "type": "Device",
            "rust": "authorize",
            "typescript": "authorize",
            "surface": "s-device",
            "kind": "unary",
            "endpoints": ["acme.v1.Device/Authorize"]
        }]
    })
}

#[given(expr = "the crate {string} tracks an l2-methods.json of the schema {string}")]
fn given_snapshot_schema(world: &mut WrapperWorld, name: String, schema: String) {
    let text = snapshot(world, &name, &schema).to_string();
    fs::write(world.out(&name).join("l2-methods.json"), text).expect("a snapshot");
}

#[given(expr = "the crate {string} tracks an l2-methods.json without the field {string}")]
fn given_snapshot_without(world: &mut WrapperWorld, name: String, field: String) {
    let mut value = snapshot(world, &name, "api-bones.l2-methods/v1");
    value["methods"][0]
        .as_object_mut()
        .expect("an object")
        .remove(&field);
    fs::write(world.out(&name).join("l2-methods.json"), value.to_string()).expect("a snapshot");
}

#[when("the wrapper is generated for every crate")]
fn when_every(world: &mut WrapperWorld) {
    let names: Vec<String> = world.crates.keys().cloned().collect();
    for name in names {
        world.generate(&name);
    }
}

#[when(expr = "the wrapper is generated for the crate {string}")]
fn when_one(world: &mut WrapperWorld, name: String) {
    world.generate(&name);
}

#[when("the prepared generator runs")]
async fn when_prepared(world: &mut WrapperWorld) {
    let generator = world.generator.as_mut().expect("a prepared generator");
    let output = generator.output().await.expect("the generator runs");
    world.outcomes.insert(world.generator_crate.clone(), output);
}

#[when(expr = "the package of the language {string} is printed")]
fn when_package_printed(world: &mut WrapperWorld, language: String) {
    let mut spec = String::from("---\nservice: acme\nsdk_surfaces:\n");
    for (index, (lang, package)) in world.native_packages.iter().enumerate() {
        spec.push_str(&format!(
            "  s-{index}:\n    targets:\n      {lang}:\n        packages: [\"{package}\"]\n"
        ));
    }
    spec.push_str("---\n");
    let path = world.root().join("SPEC.md");
    fs::write(&path, spec).expect("a SPEC");
    let output = generator_command()
        .args(["wrapper", "package", "--spec"])
        .arg(&path)
        .args(["--language", &language])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .output()
        .expect("the generator runs");
    world.outcomes.insert("package".to_owned(), output);
}

#[then(expr = "the package printed is {string}")]
fn then_package_printed(world: &mut WrapperWorld, package: String) {
    let output = world.outcomes.get("package").expect("a package was asked");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), package);
}

#[then("every generation succeeded")]
fn then_succeeded(world: &mut WrapperWorld) {
    for (name, output) in &world.outcomes {
        assert!(output.status.success(), "{name}: {}", failure_of(output));
    }
}

/// `text` without the terminal color sequences cargo writes under
/// `CARGO_TERM_COLOR=always`.
fn uncolored(text: &str) -> String {
    let mut rest = text.chars();
    let mut kept = String::with_capacity(text.len());
    while let Some(next) = rest.next() {
        if next == '\u{1b}' {
            rest.by_ref().find(char::is_ascii_alphabetic);
        } else {
            kept.push(next);
        }
    }
    kept
}

/// The exit status and errors of a failed generation on one line, ahead of the
/// rest of its stderr without build progress lines: a kept log holds only the
/// first lines of a failed step.
fn failure_of(output: &Output) -> String {
    let stderr = uncolored(&String::from_utf8_lossy(&output.stderr));
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            ![
                "Compiling ",
                "Checking ",
                "Downloading ",
                "Downloaded ",
                "sccache-wrapper: compile ",
            ]
            .iter()
            .any(|progress| line.starts_with(progress))
        })
        .collect();
    let errors: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| line.to_ascii_lowercase().contains("err"))
        .take(12)
        .collect();
    format!(
        "{}; errors: {}\n{}",
        output.status,
        errors.join(" | "),
        lines.join("\n")
    )
}

#[then(expr = "the wrapper of the crate {string} is the package {string}")]
fn then_package(world: &mut WrapperWorld, name: String, package: String) {
    let out = world.out(&name);
    let methods: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out.join("l2-methods.json")).expect("a snapshot"))
            .expect("json");
    assert_eq!(methods["package"], package.as_str());
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out.join("package.json")).expect("a manifest"))
            .expect("json");
    assert_eq!(manifest["name"], package.as_str());
}

#[then(
    expr = "the snapshot of the crate {string} has {string} on the Type {string} serving only {string}"
)]
fn then_serving(
    world: &mut WrapperWorld,
    name: String,
    method: String,
    ty: String,
    endpoint: String,
) {
    let found = world.endpoints(&name, &method, &ty);
    assert_eq!(found, serde_json::json!([endpoint]));
}

#[then(
    expr = "the snapshot of the crate {string} has {string} on the Type {string} serving no endpoint"
)]
fn then_serving_none(world: &mut WrapperWorld, name: String, method: String, ty: String) {
    let found = world.endpoints(&name, &method, &ty);
    assert_eq!(found, serde_json::json!([]));
}

#[then(expr = "the snapshot of the crate {string} has no method of the surface {string}")]
fn then_no_surface(world: &mut WrapperWorld, name: String, surface: String) {
    let out = world.out(&name);
    let snapshot: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out.join("l2-methods.json")).expect("a snapshot"))
            .expect("json");
    let left: Vec<_> = snapshot["methods"]
        .as_array()
        .expect("methods")
        .iter()
        .filter(|m| m["surface"] == surface.as_str())
        .collect();
    assert!(left.is_empty(), "methods of `{surface}` remain: {left:?}");
}

#[then(expr = "the TypeScript client of the crate {string} declares {string}")]
fn then_declares(world: &mut WrapperWorld, name: String, signature: String) {
    let client =
        fs::read_to_string(world.out(&name).join("src/generated/client.ts")).expect("a client");
    assert!(client.contains(&signature), "{client}");
}

fn written_manifest(world: &mut WrapperWorld, name: &str) -> serde_json::Value {
    let text = fs::read_to_string(world.out(name).join("package.json")).expect("a manifest");
    serde_json::from_str(&text).expect("json")
}

#[then(expr = "the package of the crate {string} runs the bin {string}")]
fn then_runs_bin(world: &mut WrapperWorld, name: String, bin: String) {
    let script = format!("./dist/generated-l2/bin/{bin}.js");
    assert_eq!(written_manifest(world, &name)["bin"][&bin], script.as_str());
    let source = world.out(&name).join(format!("src/generated/bin/{bin}.ts"));
    assert!(source.is_file(), "no {}", source.display());
}

#[then(expr = "neither the entry nor the surface of the crate {string} names {string}")]
fn then_no_public_name(world: &mut WrapperWorld, name: String, word: String) {
    let out = world.out(&name);
    let files = [
        out.join("src/generated/index.ts"),
        out.join("api-surface.d.ts"),
    ];
    assert_unnamed(&files, &word);
}

#[then(expr = "the manifest of the crate {string} publishes with the access {string}")]
fn then_access(world: &mut WrapperWorld, name: String, access: String) {
    let manifest = written_manifest(world, &name);
    assert_eq!(manifest["publishConfig"]["access"], access.as_str());
    assert_eq!(
        manifest["publishConfig"]["registry"],
        "https://registry.acme.test/npm/"
    );
}

#[then(expr = "the manifest of the crate {string} ships exactly {string}")]
fn then_files(world: &mut WrapperWorld, name: String, directory: String) {
    let manifest = written_manifest(world, &name);
    assert_eq!(manifest["files"], serde_json::json!([directory]));
}

#[then(
    expr = "the manifest of the crate {string} declares the optional peer {string} with the range its runtime declares"
)]
fn then_optional_peer(world: &mut WrapperWorld, name: String, peer: String) {
    let manifest = written_manifest(world, &name);
    let runtime: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../api-bones-sdk-runtime-ts/package.json"
        ))
        .expect("the runtime manifest"),
    )
    .expect("json");
    let range = &runtime["peerDependencies"][&peer];
    assert!(range.is_string(), "{runtime}");
    assert_eq!(&manifest["peerDependencies"][&peer], range);
    assert_eq!(manifest["peerDependenciesMeta"][&peer]["optional"], true);
    assert!(manifest["dependencies"][&peer].is_null(), "{manifest}");
}

#[then(expr = "the manifest of the crate {string} names no peer {string}")]
fn then_no_peer(world: &mut WrapperWorld, name: String, peer: String) {
    let manifest = written_manifest(world, &name);
    for section in ["dependencies", "peerDependencies", "peerDependenciesMeta"] {
        assert!(manifest[section][&peer].is_null(), "{manifest}");
    }
}

#[then(expr = "the generation is refused with {string}")]
fn then_refused(world: &mut WrapperWorld, message: String) {
    let output = world.outcomes.values().next().expect("a generation ran");
    assert!(!output.status.success(), "the generation succeeded");
    let stderr = String::from_utf8_lossy(&output.stderr);
    // The backtrace would push the other failures out of the kept log tail.
    let error = stderr.split("Stack backtrace:").next().unwrap_or_default();
    assert!(stderr.contains(&message), "{error}");
}

#[then(expr = "the refusal names {string}")]
fn then_names(world: &mut WrapperWorld, path: String) {
    let output = world.outcomes.values().next().expect("a generation ran");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&path), "{stderr}");
}

#[then(expr = "the refusal does not name {string}")]
fn then_does_not_name(world: &mut WrapperWorld, path: String) {
    let output = world.outcomes.values().next().expect("a generation ran");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains(&path), "{stderr}");
}

/// Has cargo write the `Cargo.lock` of the crate at `dir`.
fn lock(dir: &Path) {
    let status = std::process::Command::new(env!("CARGO"))
        .args(["generate-lockfile", "--offline", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .status()
        .expect("cargo runs");
    assert!(status.success(), "cargo locks {}", dir.display());
}

fn checkout_macros_version() -> &'static str {
    include_str!("../../../api-bones-sdk-macros/Cargo.toml")
        .lines()
        .find_map(|line| line.strip_prefix("version = \""))
        .expect("the macros version")
        .trim_end_matches('"')
}

/// A Layer 2 crate with a current feature block that reaches the macros at
/// `version` through `api-bones-sdk`. It has no lockfile yet.
fn layer2_with_macros(world: &mut WrapperWorld, version: &str) -> PathBuf {
    let service = Scratch::new("sdk-gen-macros");
    let root = service.path();
    let write = |path: &str, text: String| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        fs::write(path, text).expect("a file");
    };
    write(
        "layer2/Cargo.toml",
        "[package]\nname = \"layer2\"\nversion = \"0.0.0\"\n\n[dependencies]\n\
         api-bones-sdk = { path = \"../sdk\" }\n\n[features]\n\
         # api-bones-sdk-gen features: begin\nsdk-all = []\n\
         wasm = [\"api-bones-sdk/wasm\"]\n# api-bones-sdk-gen features: end\n\n\
         [workspace]\n"
            .to_owned(),
    );
    write("layer2/src/lib.rs", String::new());
    write(
        "sdk/Cargo.toml",
        "[package]\nname = \"api-bones-sdk\"\nversion = \"0.0.0\"\n\n[dependencies]\n\
         api-bones-sdk-macros = { path = \"../macros\" }\n\n[features]\nwasm = []\n"
            .to_owned(),
    );
    write("sdk/src/lib.rs", String::new());
    write(
        "macros/Cargo.toml",
        format!("[package]\nname = \"api-bones-sdk-macros\"\nversion = \"{version}\"\n"),
    );
    write("macros/src/lib.rs", String::new());
    let krate = root.join("layer2");
    world.service = Some(service);
    krate
}

#[given(expr = "a Layer 2 crate that locks api-bones-sdk-macros {string}")]
fn given_locked_macros(world: &mut WrapperWorld, version: String) {
    lock(&layer2_with_macros(world, &version));
}

#[given("a Layer 2 crate that locks the supported api-bones-sdk-macros through a dependency")]
fn given_supported_macros(world: &mut WrapperWorld) {
    lock(&layer2_with_macros(world, checkout_macros_version()));
}

#[given("a Layer 2 crate that has no Cargo.lock")]
fn given_unlocked_crate(world: &mut WrapperWorld) {
    layer2_with_macros(world, checkout_macros_version());
}

#[when("the features of that crate are checked")]
fn when_features_checked(world: &mut WrapperWorld) {
    let krate = world
        .service
        .as_ref()
        .expect("a crate")
        .path()
        .join("layer2");
    let output = generator_command()
        .args(["features", "--check", "--crate"])
        .arg(krate)
        .output()
        .expect("the generator starts");
    world.outcomes.insert("layer2".to_owned(), output);
}

#[then("the refusal names the macros range of this checkout")]
fn then_names_range(world: &mut WrapperWorld) {
    let mut parts = checkout_macros_version().split('.');
    let major: u64 = parts.next().expect("a major").parse().expect("a number");
    let minor: u64 = parts.next().expect("a minor").parse().expect("a number");
    let range = if major == 0 {
        format!(">=0.{minor}.0, <0.{}.0", minor + 1)
    } else {
        format!(">={major}.0.0, <{}.0.0", major + 1)
    };
    then_names(world, range);
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/features/sdk_wrapper_package.feature"
    );
    WrapperWorld::run(features).await;
}

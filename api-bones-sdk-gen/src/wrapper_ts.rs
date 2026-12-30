// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `wrapper typescript`: the TypeScript package that fronts the wasm build of
//! a Layer 2 crate.
//!
//! Every file is generated from the crate's `#[error]` and `#[client]` items,
//! the SPEC's `l2_methods` and the descriptor set that declares the messages
//! the exports cross as; nothing in the package is written by hand. The package
//! holds no decision logic: a method builds the protobuf message of its
//! arguments, calls the wasm export with the bytes and decodes the bytes it
//! answers, and the list, stream and batch shapes come from the runtime
//! package.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, anyhow, bail, ensure};
use api_bones_protos::error_args::ErrorArgKind;
use api_bones_sdk_model::{
    Bin, Client, Constructor, Export, HandleKind, HostAnswer, HostArg, HostInterface, HostMethod,
    Input, L2Methods, Model, ObjectField, Param, Return, Shape, SpecL2Methods, Wire, Wrapper,
    credential_class_name, export_name, l2_methods, typescript_name,
};
use prost_reflect::{FieldDescriptor, Kind, MessageDescriptor};

use crate::wrapper_common::{
    Binding, Contract, Oneof, bound_fields, declared_oneof, header, host_params, lower_first,
    merge_option, object_params, object_type, option_fields, pascal, service_pascal,
};
use crate::wrapper_errors::{Code, ErrorCodes, error_codes};
use crate::wrapper_files::File;
use crate::wrapper_redaction;

/// The version every generated wrapper carries in its `package.json`,
/// provenance and `sdkBuildInfo`. It is constant so a crate release never
/// changes the generated output; the package lane stamps the tag version into
/// `package.json` at pack time.
pub const WRAPPER_PLACEHOLDER_VERSION: &str = "0.0.0";

/// The directory of the generated sources inside the package; the manifest's
/// entry fields point at its `dist` twin.
pub(crate) const SOURCE_DIR: &str = "src/generated";

/// The declaration surface of the generated clients: the one source file the
/// package tracks, at the package root.
pub(crate) const SURFACE_FILE: &str = "api-surface.d.ts";

/// What the generator is told about the package it writes.
pub(crate) struct Package {
    /// The SPEC `service`.
    pub(crate) service: String,
    /// The Layer 2 crate, which names the wasm file.
    pub(crate) crate_name: String,
    /// The npm package name.
    pub(crate) name: String,
    /// The Layer 2 crate's SPDX license, published with the package.
    pub(crate) license: String,
    /// Private when the Layer 2 crate does not publish.
    pub(crate) private: bool,
    /// The runtime spec: a `file:` link when built inside the api-bones tree (the
    /// manifest keeps it as a dev dependency), the floor release otherwise (the
    /// manifest's peer range).
    pub(crate) runtime: String,
    /// The registry a published wrapper publishes to: its runtime's, else its
    /// tracked manifest's.
    pub(crate) registry: Option<String>,
    /// The `sdk_surfaces` the exports name, and each endpoint's Rust methods.
    pub(crate) spec: SpecL2Methods,
    /// The surfaces whose typescript targets list the package, each with the
    /// endpoints its `l2_methods` names.
    pub(crate) listed: BTreeMap<String, Vec<String>>,
    /// The SHA-256 of the optimised wasm module, which `init.ts` states: the
    /// build stamps it, so a wrapper written without a module carries none.
    pub(crate) wasm_sha256: String,
    /// The error catalogs the package ships as lazy chunks.
    pub(crate) catalogs: Catalogs,
    /// The peer SDK packages the `opens` exports name, by Rust crate
    /// identifier.
    pub(crate) peers: BTreeMap<String, Peer>,
    /// The Layer 2 crate opens Postgres through the Node host, so the package
    /// declares the optional `pg` peer.
    pub(crate) host_sql: bool,
}

/// A peer SDK package whose entry an `opens` export answers.
pub(crate) struct Peer {
    /// The npm package name.
    pub(crate) name: String,
    /// The version of the peer crate: the floor of the peer range.
    pub(crate) version: String,
    /// The `file:` link to the peer's package directory, the dev dependency.
    pub(crate) link: String,
}

/// The `(locale, json)` error catalogs a package ships as lazy chunks, one per
/// non-English platform locale of each emitter.
#[derive(Default)]
pub(crate) struct Catalogs {
    /// The platform's own `bones` catalogs.
    pub(crate) platform: Vec<(String, String)>,
    /// The Layer 2 crate's own catalogs, one file per locale in its
    /// `catalogs/errors` directory; each key names its emitter.
    pub(crate) service: Vec<(String, String)>,
}

impl Catalogs {
    /// The platform catalogs and those in `<krate>/catalogs/errors`, when it
    /// has them.
    ///
    /// # Errors
    ///
    /// A catalog file that cannot be read.
    pub(crate) fn of(krate: &Path) -> anyhow::Result<Self> {
        let platform = api_bones_i18n::platform_catalogs()
            .iter()
            .map(|(locale, json)| ((*locale).to_owned(), (*json).to_owned()))
            .collect();
        let mut service = Vec::new();
        let dir = krate.join("catalogs").join("errors");
        if dir.is_dir() {
            for entry in std::fs::read_dir(&dir)
                .with_context(|| format!("cannot read the catalogs in {}", dir.display()))?
            {
                let path = entry?.path();
                let locale = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_suffix(".json"))
                    .filter(|stem| !stem.is_empty() && !stem.contains('.'));
                if let Some(locale) = locale {
                    let json = std::fs::read_to_string(&path)
                        .with_context(|| format!("cannot read {}", path.display()))?;
                    service.push((locale.to_owned(), json));
                }
            }
        }
        service.sort();
        Ok(Self { platform, service })
    }
}

/// Every file of the package, in path order. An export of a surface that does
/// not list the package, and a client left with no other export, are not part
/// of it.
///
/// # Errors
///
/// A name that cannot be spelled, an export no `l2_methods` entry lists, or a
/// message the descriptor set lacks or declares other than the export's
/// parameters.
pub(crate) fn generate(
    model: &Model,
    package: &Package,
    contract: &Contract,
) -> anyhow::Result<Vec<File>> {
    let files = render(&package.spec.scope(model), package, contract)?;
    refuse_leak(
        model,
        &package.service,
        files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str())),
    )?;
    Ok(files)
}

/// The directory of the test-only entry inside a package. No `files` or
/// `exports` entry of the manifest reaches it.
pub(crate) const TEST_ONLY_DIR: &str = "test-only";

/// The compiled entry of a package, relative to the package and, for the
/// test-only entry, to [`TEST_ONLY_DIR`].
const COMPILED_ENTRY: &str = "dist/generated-l2/index.js";

/// The test-only entry of a built package as a URL relative to the published
/// one. No `exports` entry reaches it, so no package specifier names it.
#[must_use]
pub fn test_only_entry() -> String {
    format!("../../{TEST_ONLY_DIR}/{COMPILED_ENTRY}")
}

/// The sources of the test-only entry, relative to [`TEST_ONLY_DIR`]: those of
/// the package with the gated exports kept.
pub(crate) fn generate_test_only(
    model: &Model,
    package: &Package,
    contract: &Contract,
) -> anyhow::Result<Vec<File>> {
    let mut files = render(&package.spec.scope_test_only(model), package, contract)?;
    files.retain(|(path, _)| path == "tsconfig.json" || path.starts_with("src/"));
    Ok(files)
}

/// Refuses a published artefact, given as `(path, text)`, that names the wasm
/// export of a gated export of `model`.
pub(crate) fn refuse_leak<'a>(
    model: &Model,
    service: &str,
    published: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> anyhow::Result<()> {
    let mut gated = BTreeMap::new();
    for client in &model.clients {
        for export in &client.exports {
            if let Some(gate) = &export.gate {
                gated.insert(export_name(service, &client.ty, &export.method)?, gate);
            }
        }
    }
    for (path, text) in published {
        let leaked = text
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .find_map(|word| gated.get_key_value(word));
        if let Some((symbol, gate)) = leaked {
            return Err(anyhow!(
                "the published `{path}` carries `{symbol}`, an export gated by the feature \
                 `{gate}`: the published build must not enable it"
            ));
        }
    }
    Ok(())
}

/// The script that puts the wasm module, its glue and the glue's declarations
/// beside the compiled sources of the entry at `root`, empty or ending in `/`.
/// `tsc` emits no copy of a `.d.ts` input, and the compiled declarations name
/// the glue's.
pub(crate) fn copy_module_script(root: &str, glue: &str) -> String {
    format!(
        "const fs=require('fs');for (const f of ['{glue}.js','{glue}.d.ts','{glue}_bg.wasm']) fs.copyFileSync('{root}{SOURCE_DIR}/'+f,'{root}dist/generated-l2/'+f);const s='{root}{SOURCE_DIR}/snippets';if(fs.existsSync(s))fs.cpSync(s,'{root}dist/generated-l2/snippets',{{recursive:true}})"
    )
}

/// The module, beside the other sources, that states the version of the package
/// being compiled. The pre-scripts of the manifest write it from
/// `package.json`, and it is not tracked.
const VERSION_MODULE: &str = "sdk-package-version.generated";

/// The constant [`VERSION_MODULE`] exports.
const VERSION_CONST: &str = "SDK_PACKAGE_VERSION";

/// The script that writes [`VERSION_MODULE`] into the sources of the entry at
/// `root`, empty or ending in `/`, from the `version` of the manifest.
pub(crate) fn package_version_script(root: &str) -> String {
    format!(
        "const fs=require('fs');const {{version}}=JSON.parse(fs.readFileSync('package.json','utf8'));fs.mkdirSync('{root}{SOURCE_DIR}',{{recursive:true}});fs.writeFileSync('{root}{SOURCE_DIR}/{VERSION_MODULE}.ts','export const {VERSION_CONST}: string = '+JSON.stringify(version)+';\\n')"
    )
}

/// The files of one entry over the already scoped `model`.
fn render(model: &Model, package: &Package, contract: &Contract) -> anyhow::Result<Vec<File>> {
    let document = l2_methods(
        model,
        &package.spec,
        &package.service,
        &package.crate_name,
        &package.name,
    )?;
    let glue = package.crate_name.replace('-', "_");
    let rendered = client_ts(model, package, &document, contract, &glue)?;
    let chunks = chunks_of(&package.catalogs)?;
    let namespaces = namespaces(contract, &package.service)?;
    let errors = errors_ts(
        &error_codes(model, contract, &package.service)?,
        &package.license,
    );
    let enums = enums_ts(&rendered.imports, &package.license);
    let index = index_ts(
        model,
        &rendered,
        &namespaces,
        &errors,
        enums.as_deref(),
        &package.license,
    )?;
    let mut files = vec![
        (
            "package.json".to_owned(),
            manifest(package, model, &glue, &package.runtime),
        ),
        (
            "tsconfig.json".to_owned(),
            tsconfig(model.clients.iter().any(|client| client.object)),
        ),
        ("l2-methods.json".to_owned(), document.to_json()),
        (
            format!("{SOURCE_DIR}/.gitignore"),
            format!("{VERSION_MODULE}.ts\n"),
        ),
        (format!("{SOURCE_DIR}/types.ts"), types_ts(&package.license)),
        (format!("{SOURCE_DIR}/errors.ts"), errors),
        (format!("{SOURCE_DIR}/init.ts"), init_ts(package, &glue)),
        (
            format!("{SOURCE_DIR}/catalogs.ts"),
            catalogs_ts(package, &glue),
        ),
        (
            format!("{SOURCE_DIR}/{CATALOG_DIR}/loaders.generated.ts"),
            loaders_ts(package, &chunks)?,
        ),
        (format!("{SOURCE_DIR}/pages.ts"), pages_ts(&package.license)),
        (format!("{SOURCE_DIR}/client.ts"), rendered.client.clone()),
        (format!("{SOURCE_DIR}/index.ts"), index),
        (
            SURFACE_FILE.to_owned(),
            surface_dts(&rendered, &namespaces, &package.license),
        ),
    ];
    files.extend(enums.map(|text| (format!("{SOURCE_DIR}/enums.ts"), text)));
    for namespace in namespaces.values() {
        if let Namespace::Package {
            package: proto,
            files: protos,
        } = namespace
        {
            files.push((
                format!("{SOURCE_DIR}/{NAMESPACE_DIR}/{}.ts", barrel_stem(proto)),
                barrel_ts(protos, &package.license),
            ));
        }
    }
    for chunk in &chunks {
        files.push((
            format!(
                "{SOURCE_DIR}/{CATALOG_DIR}/{}/{}.generated.ts",
                chunk.emitter, chunk.locale
            ),
            chunk_ts(package, chunk)?,
        ));
    }
    files.sort();
    files.extend(model.bins.iter().map(|bin| {
        (
            format!("{SOURCE_DIR}/bin/{}.ts", bin.name),
            bin_ts(bin, &package.license),
        )
    }));
    Ok(files)
}

/// The npm name of the runtime package every wrapper imports.
pub(crate) const RUNTIME_PACKAGE: &str = "@brefwiz/api-bones-sdk-runtime";

/// The lowest runtime release the emitted code runs against: the release the
/// floor contract lane compiles and bundles the generated wrapper against, read
/// from that lane's manifest.
pub(crate) const RUNTIME_FLOOR: &str = env!("API_BONES_SDK_RUNTIME_FLOOR");

/// The `pg` releases the runtime's Node host connects with, read from the
/// runtime package's own peer range.
pub(crate) const PG_RANGE: &str = env!("API_BONES_SDK_PG_RANGE");

/// The runtime dependency of the package written to `out`: a `file:` link to
/// the runtime package next to the SPEC when `spec_dir` holds it, the floor
/// release otherwise. The second value is the `publishConfig.registry` of that
/// in-tree runtime package, when it names one.
pub(crate) fn runtime_dependency(
    spec_dir: &Path,
    out: &Path,
) -> anyhow::Result<(String, Option<String>)> {
    let home = spec_dir.join("api-bones-sdk-runtime-ts");
    let in_tree = std::fs::read_to_string(home.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|manifest| manifest["name"] == RUNTIME_PACKAGE);
    let Some(in_tree) = in_tree else {
        return Ok((format!(">={RUNTIME_FLOOR}"), None));
    };
    let registry = in_tree["publishConfig"]["registry"]
        .as_str()
        .map(str::to_owned);
    Ok((file_link(out, &home)?, registry))
}

/// The `file:` dependency from the package written to `out` to the package in
/// `home`.
pub(crate) fn file_link(out: &Path, home: &Path) -> anyhow::Result<String> {
    let link = relative(&resolved(out)?, &resolved(home)?);
    let spelled: Vec<_> = link
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    Ok(format!("file:{}", spelled.join("/")))
}

/// `path` made absolute with its longest existing ancestor canonical; the part
/// that does not exist yet is kept as written.
fn resolved(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute =
        std::path::absolute(path).with_context(|| format!("cannot resolve {}", path.display()))?;
    let (existing, base) = absolute
        .ancestors()
        .find_map(|ancestor| Some((ancestor, ancestor.canonicalize().ok()?)))
        .ok_or_else(|| anyhow!("cannot resolve {}", path.display()))?;
    Ok(base.join(absolute.strip_prefix(existing)?))
}

/// The path from directory `from` to `to`, both absolute.
fn relative(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<Component> = from.components().collect();
    let to: Vec<Component> = to.components().collect();
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut link = PathBuf::new();
    for _ in shared..from.len() {
        link.push("..");
    }
    for part in &to[shared..] {
        link.push(part);
    }
    link
}

/// The protobuf-es runtime the generated messages and the codec run on.
pub(crate) const PROTOBUF_ES_RANGE: &str = "^2.2.0";

/// The build tools every wrapper compiles with, as `(package, range)`. This is
/// the one table of toolchain ranges; it is versioned with the runtime package,
/// so a range moves only when the emitted code needs a newer tool. A
/// `@brefwiz/*` entry would use the single-minimum `>=X.Y.Z` form.
const TOOLCHAIN: [(&str, &str); 4] = [
    ("@bufbuild/buf", "^1.50.0"),
    ("@bufbuild/protoc-gen-es", "^2.16.0"),
    ("@types/node", "^22.20.1"),
    ("typescript", "^5.0.0"),
];

/// The third-party packages the emitted code imports at run time, as
/// `(package, range)`. Versioned with the runtime package like [`TOOLCHAIN`].
const RUNTIME_DEPENDENCIES: [(&str, &str); 2] = [
    ("@bufbuild/protobuf", PROTOBUF_ES_RANGE),
    ("@opentelemetry/api", ">=1.9.0 <1.10.0"),
];

/// The SPDX identifiers of the OSI-approved licenses a package may be
/// published openly under.
const OPEN_LICENSES: [&str; 7] = [
    "Apache-2.0",
    "MIT",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "MPL-2.0",
    "0BSD",
];

/// The registry access of a published package: `public` exactly when every
/// identifier of the SPDX `license` expression is OSI-approved, `restricted`
/// for anything else (ELv2, proprietary, unknown). The access is the package's
/// own declaration; the registry's visibility still governs who can read it.
fn access(license: &str) -> &'static str {
    let mut identifiers = license
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter(|word| !word.is_empty() && !matches!(*word, "OR" | "AND"))
        .peekable();
    let open = identifiers.peek().is_some() && identifiers.all(|id| OPEN_LICENSES.contains(&id));
    if open { "public" } else { "restricted" }
}

/// The `files` of the package: the top-level directory of every path the
/// `exports` point at, which is everything the build emits.
fn published_files(exports: &serde_json::Value) -> Vec<String> {
    fn leaves(value: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
        match value {
            serde_json::Value::String(path) => {
                if let Some(top) = path.trim_start_matches("./").split('/').next() {
                    out.insert(top.to_owned());
                }
            }
            serde_json::Value::Object(map) => map.values().for_each(|v| leaves(v, out)),
            serde_json::Value::Array(items) => items.iter().for_each(|v| leaves(v, out)),
            _ => {}
        }
    }
    let mut out = std::collections::BTreeSet::new();
    leaves(exports, &mut out);
    debug_assert!(
        out.iter().all(|entry| !entry.starts_with('.')),
        "a files entry cannot start with a dot: {out:?}"
    );
    out.into_iter().collect()
}

/// The modules of a built package a bundler must keep when nothing is imported
/// from them: the wasm-bindgen glue, the loader, the error catalog chunks and
/// the glue's JS snippets. Every other module is free to be dropped.
fn side_effects(glue: &str) -> [String; 4] {
    let root = "./dist/generated-l2";
    [
        format!("{root}/{glue}.js"),
        format!("{root}/init.js"),
        format!("{root}/{CATALOG_DIR}/*"),
        format!("{root}/snippets/**"),
    ]
}

/// The scripts of the manifest. Every script that compiles the sources writes
/// [`VERSION_MODULE`] first, so it carries the version the package has then.
fn scripts(glue: &str) -> serde_json::Value {
    let version = format!("node -e \"{}\"", package_version_script(""));
    let build = format!(
        "tsc -p tsconfig.json && node -e \"{}\"",
        copy_module_script("", glue)
    );
    serde_json::json!({
        "prebuild": version,
        "pretest": version,
        "pretypecheck": version,
        "build": build
    })
}

/// The manifest of the package. The runtime is a peer dependency, so the app
/// and the wrapper share one runtime instance. Built inside the api-bones tree
/// (`runtime` is a `file:` link) the link is a dev dependency and the peer range
/// is the floor release. Private exactly when the Layer 2 crate does not
/// publish; a published package publishes to the registry its runtime's, else
/// its tracked manifest's, names, with the access its license allows (see
/// `access`).
fn manifest(package: &Package, model: &Model, glue: &str, runtime: &str) -> String {
    let in_tree = runtime.starts_with("file:").then_some(runtime);
    let mut dev = serde_json::Map::new();
    if let Some(link) = in_tree {
        dev.insert(RUNTIME_PACKAGE.to_owned(), link.into());
    }
    for (tool, range) in TOOLCHAIN {
        dev.insert(tool.to_owned(), range.into());
    }
    let dependencies: serde_json::Map<String, serde_json::Value> = RUNTIME_DEPENDENCIES
        .iter()
        .map(|(name, range)| ((*name).to_owned(), (*range).into()))
        .collect();
    let peer = if in_tree.is_some() {
        format!(">={RUNTIME_FLOOR}")
    } else {
        runtime.to_owned()
    };
    let mut peers = serde_json::Map::new();
    peers.insert(RUNTIME_PACKAGE.to_owned(), peer.into());
    for opener in &model.openers {
        if let Some(sdk) = package.peers.get(&opener.peer_crate) {
            peers.insert(sdk.name.clone(), format!(">={}", sdk.version).into());
            dev.insert(sdk.name.clone(), sdk.link.clone().into());
        }
    }
    if package.host_sql {
        peers.insert("pg".to_owned(), PG_RANGE.into());
    }
    let entry = format!("./{COMPILED_ENTRY}");
    let types = "./dist/generated-l2/index.d.ts";
    let exports = serde_json::json!({ ".": { "types": types, "import": entry, "require": entry } });
    let mut document = serde_json::json!({
        "name": package.name,
        "version": WRAPPER_PLACEHOLDER_VERSION,
        "license": package.license,
        "type": "module",
        "main": entry,
        "types": types,
        "files": published_files(&exports),
        "exports": exports,
        "sideEffects": side_effects(glue),
        "scripts": scripts(glue),
        "dependencies": dependencies,
        "peerDependencies": peers,
        "devDependencies": dev
    });
    if package.host_sql {
        document["peerDependenciesMeta"] = serde_json::json!({ "pg": { "optional": true } });
    }
    if !model.bins.is_empty() {
        document["bin"] = model
            .bins
            .iter()
            .map(|bin| {
                let script = format!("./dist/generated-l2/bin/{}.js", bin.name);
                (bin.name.clone(), serde_json::Value::from(script))
            })
            .collect::<serde_json::Map<_, _>>()
            .into();
    }
    if package.private {
        document["private"] = serde_json::Value::Bool(true);
    } else if let Some(registry) = &package.registry {
        document["publishConfig"] =
            serde_json::json!({ "registry": registry, "access": access(&package.license) });
    }
    let mut text = serde_json::to_string_pretty(&document).expect("json serialises");
    text.push('\n');
    text
}

fn tsconfig(objects: bool) -> String {
    // `Symbol.dispose` of an object class is typed by the disposable library.
    let lib = if objects {
        "    \"lib\": [\"ES2022\", \"DOM\", \"ESNext.Disposable\"],\n"
    } else {
        ""
    };
    format!(
        "{{\n  \"compilerOptions\": {{\n    \"target\": \"ES2022\",\n{lib}    \"module\": \"ES2022\",\n    \"moduleResolution\": \"bundler\",\n    \"strict\": true,\n    \"declaration\": true,\n    \"skipLibCheck\": true,\n    \"rootDir\": \"{SOURCE_DIR}\",\n    \"outDir\": \"dist/generated-l2\",\n    \"types\": [\"node\"]\n  }},\n  \"include\": [\"{SOURCE_DIR}/**/*.ts\"]\n}}\n"
    )
}

/// The `bones.sdk.v1` boundary version this generator's output speaks. The
/// core refuses a wrapper stamped for another one; a test pins it to the core's
/// `BOUNDARY`.
pub(crate) const WRAPPER_BOUNDARY: u32 = 3;

/// The directory of the protobuf-es output inside [`SOURCE_DIR`]; the imports
/// of every message point into it.
pub(crate) const PROTO_DIR: &str = "proto";

/// Names a call option may not take: they are the per-call context every
/// method already carries, or a local the generated body owns.
const RESERVED: [&str; 9] = [
    "signal",
    "prefetch",
    "cache",
    "traceparent",
    "tracestate",
    "baggage",
    "opts",
    "ctx",
    "request",
];

/// Names the TypeScript global scope owns; a message called so is imported
/// under its package-qualified name.
const GLOBALS: [&str; 13] = [
    "Number", "String", "Boolean", "Date", "Error", "Map", "Set", "Object", "Array", "Symbol",
    "Promise", "Function", "BigInt",
];

/// The name the package's entry exports the protobuf-es schema of the message
/// `full_name` under: the message's own name, or its package-qualified name
/// when the own name is one of the TypeScript globals. Two messages of
/// different packages that share an own name are not told apart here; the
/// package generator imports the second under its qualified name, and
/// [`namespaced_schemas`] spells each of them apart.
#[must_use]
pub fn schema_name(full_name: &str) -> String {
    let (package, own) = full_name.rsplit_once('.').unwrap_or(("", full_name));
    if GLOBALS.contains(&own) {
        format!("{}_{own}Schema", package.replace('.', "_"))
    } else {
        format!("{own}Schema")
    }
}

/// What one TypeScript module imports from protobuf-es output.
#[derive(Default)]
struct Imports {
    /// Each message or enum by full name: its file, its protobuf-es name and
    /// the name it is imported as.
    named: BTreeMap<String, Imported>,
    /// The descriptor of each enum of `named`, by full name.
    enums: BTreeMap<String, prost_reflect::EnumDescriptor>,
    /// The names taken, and by which full name.
    taken: BTreeMap<String, String>,
    /// The messages whose fields were walked for enums.
    walked: BTreeSet<String>,
    /// A name two different types would both be exported or imported as.
    ambiguous: Vec<String>,
    /// The answered messages that hold a redacted field, by full name.
    redacted: BTreeMap<String, MessageDescriptor>,
    /// The host interfaces a call passes through their encoding adapter.
    encoded: BTreeSet<String>,
    /// The object classes, whose names no message may share.
    classes: BTreeSet<String>,
}

struct Imported {
    file: String,
    es: String,
    alias: String,
    is_message: bool,
    /// A signature names it, so the client imports it. An enum only reached
    /// through the fields of a message is re-exported alone.
    in_signature: bool,
}

impl Imports {
    fn add(
        &mut self,
        full: &str,
        package: &str,
        file: &str,
        is_message: bool,
        in_signature: bool,
    ) -> String {
        if let Some(seen) = self.named.get_mut(full) {
            seen.in_signature |= in_signature;
            return seen.alias.clone();
        }
        let local = full.strip_prefix(package).unwrap_or(full);
        let es = local.trim_start_matches('.').replace('.', "_");
        let qualified = || format!("{}_{es}", package.replace('.', "_"));
        if is_message && self.classes.contains(&es) {
            self.ambiguous.push(format!(
                "`{full}` and the exported object `{es}` are both named `{es}`"
            ));
        }
        let alias = if GLOBALS.contains(&es.as_str()) || self.taken.contains_key(&es) {
            qualified()
        } else {
            es.clone()
        };
        if let Some(other) = self.taken.insert(alias.clone(), full.to_owned()) {
            self.ambiguous
                .push(format!("`{full}` and `{other}` are both named `{alias}`"));
        }
        self.named.insert(
            full.to_owned(),
            Imported {
                file: file.to_owned(),
                es,
                alias: alias.clone(),
                is_message,
                in_signature,
            },
        );
        alias
    }

    /// The name `message` is imported as. The enums its fields reach, however
    /// deep, are re-exported with it, so a caller can set and read them.
    fn message(&mut self, message: &MessageDescriptor) -> String {
        let alias = self.add(
            message.full_name(),
            message.package_name(),
            message.parent_file().name(),
            true,
            true,
        );
        self.reach(message);
        alias
    }

    fn enumeration(&mut self, value: &prost_reflect::EnumDescriptor) -> String {
        self.enums
            .insert(value.full_name().to_owned(), value.clone());
        self.add(
            value.full_name(),
            value.package_name(),
            value.parent_file().name(),
            false,
            true,
        )
    }

    /// Whether the answered `message` holds a redacted field; one that does is
    /// recorded for the redaction table.
    fn answered(&mut self, message: &MessageDescriptor) -> bool {
        let holds = wrapper_redaction::holds_redacted(message);
        if holds {
            self.redacted
                .insert(message.full_name().to_owned(), message.clone());
        }
        holds
    }

    /// Records every enum the fields of `message` reach: directly, through a
    /// repeated or map field, or through a message field. The well-known
    /// messages are not walked.
    fn reach(&mut self, message: &MessageDescriptor) {
        if message.parent_file().name().starts_with("google/protobuf/")
            || !self.walked.insert(message.full_name().to_owned())
        {
            return;
        }
        for field in message.fields() {
            match field.kind() {
                Kind::Enum(value) => {
                    self.enums
                        .insert(value.full_name().to_owned(), value.clone());
                    self.add(
                        value.full_name(),
                        value.package_name(),
                        value.parent_file().name(),
                        false,
                        false,
                    );
                }
                Kind::Message(inner) => self.reach(&inner),
                _ => {}
            }
        }
    }

    /// Two types under one name are refused.
    fn unambiguous(&self) -> anyhow::Result<()> {
        ensure!(
            self.ambiguous.is_empty(),
            "the signatures name types that would share a name: {}",
            self.ambiguous.join("; ")
        );
        Ok(())
    }

    /// The import lines: one per file, in file order. `base` is the directory
    /// the generated sources are written in, relative to the importing
    /// module; a `type_only` import is for a declaration file.
    fn lines(&self, base: &str, type_only: bool) -> String {
        let mut files: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for imported in self.named.values().filter(|i| i.in_signature) {
            let entry = files.entry(imported.file.as_str()).or_default();
            let prefix = if type_only { "" } else { "type " };
            entry.push(format!("{prefix}{}", spell(&imported.es, &imported.alias)));
            if imported.is_message {
                entry.push(spell(
                    &format!("{}Schema", imported.es),
                    &format!("{}Schema", imported.alias),
                ));
            }
        }
        let keyword = if type_only { "import type" } else { "import" };
        let mut out = String::new();
        for (file, mut names) in files {
            names.sort();
            let _ = writeln!(
                out,
                "{keyword} {{ {} }} from \"{}\";",
                names.join(", "),
                proto_specifier(file, base)
            );
        }
        out
    }

    /// What the package re-exports so a caller can spell and build the values
    /// of its signatures, per file: each message as a type and its schema as
    /// a value (`create` needs it), each enum as a value, which is also its
    /// type.
    fn reexports(&self) -> String {
        let mut files: BTreeMap<&str, (Vec<String>, Vec<String>)> = BTreeMap::new();
        for imported in self.named.values() {
            let (types, values) = files.entry(imported.file.as_str()).or_default();
            if imported.is_message {
                types.push(spell(&imported.es, &imported.alias));
                values.push(spell(
                    &format!("{}Schema", imported.es),
                    &format!("{}Schema", imported.alias),
                ));
            } else {
                values.push(spell(&imported.es, &imported.alias));
            }
        }
        let mut out = String::new();
        for (file, (mut types, mut values)) in files {
            let specifier = proto_specifier(file, "./");
            let lines = [("export type", &mut types), ("export", &mut values)];
            for (keyword, names) in lines.into_iter().filter(|(_, names)| !names.is_empty()) {
                names.sort();
                let _ = writeln!(
                    out,
                    "{keyword} {{ {} }} from \"{specifier}\";",
                    names.join(", ")
                );
            }
        }
        out
    }
}

/// `enums.ts`: the proto value names of every enum a signature reaches, as a
/// string union with the lookups to and from the numeric enum. It imports the
/// protobuf-es output for types alone, so a view that imports it loads no
/// descriptor. `None` when no signature reaches an enum.
fn enums_ts(imports: &Imports, license: &str) -> Option<String> {
    if imports.enums.is_empty() {
        return None;
    }
    let mut files: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut body = String::new();
    for (full, descriptor) in &imports.enums {
        let imported = &imports.named[full];
        let alias = &imported.alias;
        files
            .entry(imported.file.as_str())
            .or_default()
            .push(spell(&imported.es, alias));
        body.push_str(&enum_names_ts(alias, descriptor));
    }
    let mut out = header(license);
    for (file, mut names) in files {
        names.sort();
        let specifier = proto_specifier(file, "./");
        let _ = writeln!(
            out,
            "import type {{ {} }} from \"{specifier}\";",
            names.join(", ")
        );
    }
    out.push_str(&body);
    Some(out)
}

/// The union and the two lookups of the enum imported as `alias`. A number two
/// values share is named by the first declared, as prost's `as_str_name` does.
fn enum_names_ts(alias: &str, descriptor: &prost_reflect::EnumDescriptor) -> String {
    let proto = descriptor.enum_descriptor_proto();
    let values: Vec<(&str, i32)> = proto
        .value
        .iter()
        .map(|value| (value.name(), value.number()))
        .collect();
    let mut chars = alias.chars();
    let lower = chars.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_ascii_lowercase(), chars.as_str())
    });
    let union: Vec<String> = values
        .iter()
        .map(|(name, _)| format!("\"{name}\""))
        .collect();
    let mut seen = BTreeSet::new();
    let by_number: Vec<String> = values
        .iter()
        .filter(|(_, number)| seen.insert(*number))
        .map(|(name, number)| format!("  [{number}, \"{name}\"],\n"))
        .collect();
    let by_name: Vec<String> = values
        .iter()
        .map(|(name, number)| format!("  {name}: {number},\n"))
        .collect();
    format!(
        "\n/** The proto names of the values of `{alias}`. */\nexport type {alias}Name = {};\n\nconst NAMES_{alias}: ReadonlyMap<number, {alias}Name> = new Map<number, {alias}Name>([\n{}]);\n\nconst VALUES_{alias}: Readonly<Record<{alias}Name, {alias}>> = {{\n{}}};\n\n/** The proto name of `v`; `undefined` for a number this SDK does not know. */\nexport function {lower}Name(v: {alias}): {alias}Name | undefined {{\n  return NAMES_{alias}.get(v);\n}}\n\n/** The value named `n`. */\nexport function {lower}Value(n: {alias}Name): {alias} {{\n  return VALUES_{alias}[n];\n}}\n",
        union.join(" | "),
        by_number.concat(),
        by_name.concat(),
    )
}

/// `name`, or `name as alias` when the two differ.
fn spell(name: &str, alias: &str) -> String {
    if name == alias {
        name.to_owned()
    } else {
        format!("{name} as {alias}")
    }
}

/// The proto files whose protobuf-es output the runtime package publishes,
/// each at its own path under the package name. A wrapper imports these from
/// the runtime, so an application bundles one copy of them.
pub(crate) const RUNTIME_PROTOS: [&str; 4] = [
    "bones/v1/annotations.proto",
    "bones/v1/errors.proto",
    "bones/v1/pagination.proto",
    "bones/v1/plan_requirement.proto",
];

/// The module specifier of the protobuf-es output of the proto file `file`:
/// the well-known types live in the protobuf-es package, the files of
/// [`RUNTIME_PROTOS`] in the runtime package, every other file under
/// [`PROTO_DIR`] of `base`.
fn proto_specifier(file: &str, base: &str) -> String {
    if file.starts_with("google/protobuf/") {
        "@bufbuild/protobuf/wkt".to_owned()
    } else if RUNTIME_PROTOS.contains(&file) {
        format!(
            "{RUNTIME_PACKAGE}/{}_pb.js",
            file.strip_suffix(".proto").unwrap_or(file)
        )
    } else {
        format!(
            "{base}{PROTO_DIR}/{}_pb.js",
            file.strip_suffix(".proto").unwrap_or(file)
        )
    }
}

/// The directory of the per-package barrels inside [`SOURCE_DIR`].
const NAMESPACE_DIR: &str = "ns";

/// What one value namespace of the package's entry is backed by.
#[derive(Debug, PartialEq, Eq)]
enum Namespace {
    /// One proto file of the service's own packages.
    File(String),
    /// Every file of one other proto package, behind a generated barrel.
    Package { package: String, files: Vec<String> },
}

impl Namespace {
    /// The module the namespace re-exports, relative to the generated sources.
    fn specifier(&self) -> String {
        match self {
            Self::File(file) => proto_specifier(file, "./"),
            Self::Package { package, .. } => {
                format!("./{NAMESPACE_DIR}/{}.js", barrel_stem(package))
            }
        }
    }

    /// What a refusal calls the namespace's source.
    fn source(&self) -> String {
        match self {
            Self::File(file) => format!("`{file}`"),
            Self::Package { package, .. } => format!("package `{package}`"),
        }
    }
}

fn barrel_stem(package: &str) -> String {
    package.replace('.', "_")
}

/// The barrel of one proto package: every file's exports. A package declares
/// each name once, so no two files of it export the same one.
fn barrel_ts(files: &[String], license: &str) -> String {
    let mut out = header(license);
    for file in files {
        let _ = writeln!(out, "export * from \"{}\";", proto_specifier(file, "../"));
    }
    out
}

/// `segments`, each of them split at `_`, joined as one lowerCamel name.
fn lower_camel<'a>(segments: impl Iterator<Item = &'a str>) -> String {
    let joined: String = segments
        .flat_map(|segment| segment.split('_'))
        .map(pascal)
        .collect();
    lower_first(&joined)
}

/// The value namespaces of the package's entry, by name. A file of a package
/// whose leading segment is the service is a namespace of its own, named by
/// the rest of its package and its stem; every other package is one namespace.
/// Packages under Google's `google` root (the well-known types and
/// googleapis' common protos) take none.
///
/// # Errors
///
/// A file whose package carries no `vN` segment, and two sources that would
/// share one name.
fn namespaces(contract: &Contract, service: &str) -> anyhow::Result<BTreeMap<String, Namespace>> {
    let own = service.replace('-', "_");
    let mut files: Vec<(String, String)> = contract
        .pool()
        .files()
        .map(|file| (file.name().to_owned(), file.package_name().to_owned()))
        .filter(|(_, package)| package.split('.').next() != Some("google"))
        .collect();
    files.sort();
    let mut out: BTreeMap<String, Namespace> = BTreeMap::new();
    for (file, package) in files {
        let mut segments: Vec<&str> = package.split('.').collect();
        let at = segments
            .iter()
            .rposition(|segment| {
                segment
                    .strip_prefix('v')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .ok_or_else(|| {
                anyhow!("`{file}` declares package `{package}`, which has no `vN` segment")
            })?;
        let version = pascal(segments.remove(at));
        let is_own = package.split('.').next() == Some(own.as_str());
        let (name, namespace) = if is_own {
            let rest = &segments[1.min(segments.len())..];
            let stem = file.rsplit('/').next().unwrap_or(&file);
            let stem = stem.strip_suffix(".proto").unwrap_or(stem);
            let stem = (rest.last() != Some(&stem)).then_some(stem);
            let name = lower_camel(rest.iter().copied().chain(stem));
            (format!("{name}{version}"), Namespace::File(file.clone()))
        } else {
            let name = format!("{}{version}", lower_camel(segments.iter().copied()));
            if let Some(Namespace::Package {
                package: seen,
                files,
            }) = out.get_mut(&name)
                && *seen == package
            {
                files.push(file);
                continue;
            }
            let namespace = Namespace::Package {
                package: package.clone(),
                files: vec![file.clone()],
            };
            (name, namespace)
        };
        let source = namespace.source();
        if let Some(other) = out.insert(name.clone(), namespace) {
            return Err(anyhow!(
                "{} and {source} would both be the namespace `{name}`",
                other.source()
            ));
        }
    }
    Ok(out)
}

/// Where the entry of the wrapper of `service` exports the schema of each
/// message of the descriptor set that a value namespace holds, by the
/// message's full name: `<namespace>.<Name>Schema`, a nested message being
/// named `Outer_Inner`. A message of Google's `google` root is in none.
///
/// # Errors
///
/// A file whose package carries no `vN` segment, and two sources that would
/// share one namespace name.
pub fn namespaced_schemas(
    contract: &Contract,
    service: &str,
) -> anyhow::Result<BTreeMap<String, String>> {
    let mut held = BTreeMap::new();
    for (name, namespace) in namespaces(contract, service)? {
        let files = match namespace {
            Namespace::File(file) => vec![file],
            Namespace::Package { files, .. } => files,
        };
        held.extend(files.into_iter().map(|file| (file, name.clone())));
    }
    Ok(contract
        .pool()
        .all_messages()
        .filter_map(|message| {
            let namespace = held.get(message.parent_file().name())?;
            let local = message
                .full_name()
                .strip_prefix(message.package_name())?
                .trim_start_matches('.')
                .replace('.', "_");
            Some((
                message.full_name().to_owned(),
                format!("{namespace}.{local}Schema"),
            ))
        })
        .collect())
}

/// One `export * as` line per namespace, in name order. `base` is the
/// directory of the generated sources relative to the writing module.
fn namespace_lines(namespaces: &BTreeMap<String, Namespace>, base: &str) -> String {
    let mut out = String::new();
    for (name, namespace) in namespaces {
        let specifier = namespace.specifier().replacen("./", base, 1);
        let _ = writeln!(out, "export * as {name} from \"{specifier}\";");
    }
    out
}

/// The names a generated module exports by its `export { .. }` lists, each
/// under the name it leaves as, and its `export type Name` aliases.
fn exported_names(module: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in module.lines() {
        let Some(rest) = line.strip_prefix("export ") else {
            continue;
        };
        let rest = ["type ", "function ", "interface "]
            .iter()
            .find_map(|keyword| rest.strip_prefix(keyword))
            .unwrap_or(rest);
        if let Some(list) = rest.strip_prefix('{') {
            let list = list.split('}').next().unwrap_or(list);
            names.extend(
                list.split(',')
                    .filter_map(|member| member.split_whitespace().last())
                    .map(str::to_owned),
            );
        } else if !rest.starts_with('*') {
            names.extend(
                rest.split(|c: char| c.is_whitespace() || c == '(')
                    .next()
                    .map(str::to_owned),
            );
        }
    }
    names
}

/// The TypeScript type a caller passes for `field`.
fn field_ts(imports: &mut Imports, field: &FieldDescriptor) -> String {
    if let (true, Kind::Message(entry)) = (field.is_map(), field.kind()) {
        let value = entry.map_entry_value_field();
        return format!(
            "Readonly<Record<string, {}>>",
            kind_ts(imports, &value.kind())
        );
    }
    let ty = kind_ts(imports, &field.kind());
    if field.is_list() {
        format!("readonly ({ty})[]")
    } else {
        ty
    }
}

fn kind_ts(imports: &mut Imports, kind: &Kind) -> String {
    match kind {
        Kind::Bool => "boolean".to_owned(),
        Kind::Int32
        | Kind::Uint32
        | Kind::Sint32
        | Kind::Fixed32
        | Kind::Sfixed32
        | Kind::Float
        | Kind::Double => "number".to_owned(),
        Kind::Int64 | Kind::Uint64 | Kind::Sint64 | Kind::Fixed64 | Kind::Sfixed64 => {
            "bigint".to_owned()
        }
        Kind::String => "string".to_owned(),
        Kind::Bytes => "Uint8Array".to_owned(),
        Kind::Message(message) => {
            format!(
                "MessageInitShape<typeof {}Schema>",
                imports.message(message)
            )
        }
        Kind::Enum(value) => imports.enumeration(value),
    }
}

/// One parameter of a method, bound to the field of the args message it
/// travels in.
struct Arg {
    /// The TypeScript name: the field's or the oneof's camel case name.
    name: String,
    /// The identifier of the positional parameter: `name`, respelled when it
    /// is a reserved word.
    param: String,
    /// The name of the field parameter whose position it takes: its own, or a
    /// oneof's first member's.
    slot: String,
    ty: String,
    /// A field declared `optional` in proto: it goes in the trailing options.
    optional: bool,
    /// A `repeated` field: the parameter is read-only, the message init's
    /// array is not, so the request copies it.
    list: bool,
}

/// The parameters of `export` bound to the fields of the message its args
/// cross as, in parameter order.
///
/// # Errors
///
/// An args message the descriptor set lacks, one whose field names are not
/// exactly the parameter names, a zero-parameter export whose args are not
/// `google.protobuf.Empty`, or a parameter that cannot be spelled safely.
fn args_of(
    contract: &Contract,
    imports: &mut Imports,
    export: &Export,
) -> anyhow::Result<Vec<Arg>> {
    let (_, bound) = bound_fields(contract, export, &RESERVED)?;
    bound
        .iter()
        .map(|binding| {
            Ok(match binding {
                Binding::Field(field) => Arg {
                    ty: field_ts(imports, field),
                    list: field.is_list(),
                    optional: field
                        .field_descriptor_proto()
                        .proto3_optional
                        .unwrap_or(false),
                    name: field.json_name().to_owned(),
                    param: param_identifier(field.json_name()),
                    slot: field.json_name().to_owned(),
                },
                Binding::Oneof(oneof) => Arg {
                    ty: oneof_ts(imports, oneof)?,
                    list: false,
                    optional: false,
                    name: oneof.name.clone(),
                    param: param_identifier(&oneof.name),
                    slot: oneof.slot.clone(),
                },
            })
        })
        .collect()
}

/// `name` as a parameter spells it: a reserved word is suffixed with `_`,
/// which no camel case name carries.
fn param_identifier(name: &str) -> String {
    if RESERVED_WORDS.contains(&name) {
        format!("{name}_")
    } else {
        name.to_owned()
    }
}

/// The names protobuf-es respells when a message declares them.
const RESPELLED: [&str; 3] = ["constructor", "toString", "valueOf"];

/// The TypeScript type of the parameter of `oneof`, in the shape protobuf-es
/// gives a set oneof: the member's name as `case` and its value.
///
/// # Errors
///
/// A oneof or member name protobuf-es respells.
fn oneof_ts(imports: &mut Imports, oneof: &Oneof) -> anyhow::Result<String> {
    let cases = oneof
        .members
        .iter()
        .map(|member| {
            let case = member.json_name();
            for name in [case, oneof.name.as_str()] {
                ensure!(
                    !RESPELLED.contains(&name),
                    "oneof `{}`: protobuf-es respells the name `{name}`",
                    oneof.full_name
                );
            }
            Ok(format!(
                "{{ readonly case: \"{case}\"; readonly value: {} }}",
                field_ts(imports, member)
            ))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(cases.join(" | "))
}

/// The parameters of `export` as the wrapper takes them, by the name they
/// have in TypeScript, in parameter order, each with whether it is an optional
/// field that travels in the trailing options. An export that takes its args
/// message whole is spelled by the message's fields and oneofs, as `args_of`
/// binds them.
///
/// # Errors
///
/// An args message the descriptor set lacks, one whose field names are not
/// exactly the parameter names, a zero-parameter export whose args are not
/// `google.protobuf.Empty`, or a parameter named as a reserved name.
pub fn bound_params(contract: &Contract, export: &Export) -> anyhow::Result<Vec<(String, bool)>> {
    let (_, bound) = bound_fields(contract, export, &RESERVED)?;
    Ok(bound
        .iter()
        .map(|binding| match binding {
            Binding::Field(field) => (
                field.json_name().to_owned(),
                field
                    .field_descriptor_proto()
                    .proto3_optional
                    .unwrap_or(false),
            ),
            Binding::Oneof(oneof) => (oneof.name.clone(), false),
        })
        .collect())
}

/// One oneof parameter of an export.
pub struct OneofParam {
    /// The parameter's name.
    pub name: String,
    /// The member at whose position the parameter stands.
    pub slot: String,
    /// The members, by the name of their field parameter.
    pub members: Vec<String>,
}

/// The oneof parameters of `export`.
///
/// # Errors
///
/// As [`bound_params`].
pub fn oneof_params(contract: &Contract, export: &Export) -> anyhow::Result<Vec<OneofParam>> {
    let (_, bound) = bound_fields(contract, export, &RESERVED)?;
    Ok(bound
        .into_iter()
        .filter_map(|binding| match binding {
            Binding::Oneof(oneof) => Some(OneofParam {
                members: oneof
                    .members
                    .iter()
                    .map(|member| member.json_name().to_owned())
                    .collect(),
                name: oneof.name,
                slot: oneof.slot,
            }),
            Binding::Field(_) => None,
        })
        .collect())
}

/// The full proto name of the message `export`'s arguments cross as.
fn args_name(export: &Export) -> &str {
    export.args.full_name()
}

/// The full proto name of the options message of `client`, when it has one.
fn options_name(client: &Client) -> Option<&str> {
    client
        .options
        .as_ref()
        .map(|options| options.full_name.as_str())
}

/// How a TypeScript value is read out of the message bytes `bytes` of `wire`:
/// its type and the expression. A scalar wrapper is unwrapped to its value;
/// `Timestamp` and `Duration` stay the protobuf-es well-known messages, and
/// `Empty` is no value.
fn decoded(
    contract: &Contract,
    imports: &mut Imports,
    wire: &Wire,
    bytes: &str,
) -> anyhow::Result<Option<(String, String)>> {
    if matches!(wire, Wire::Empty) {
        return Ok(None);
    }
    let message = contract.message(wire.full_name())?;
    let name = imports.message(&message);
    let mut read = format!("fromBinary({name}Schema, {bytes})");
    if imports.answered(&message) {
        read = format!("sealRedacted(REDACTIONS, {read})");
    }
    Ok(Some(match wire {
        Wire::Wrapper(wrapper) => match wrapper {
            Wrapper::Bool => ("boolean".to_owned(), format!("{read}.value")),
            Wrapper::Int32 | Wrapper::UInt32 | Wrapper::Double => {
                ("number".to_owned(), format!("{read}.value"))
            }
            Wrapper::Int64 | Wrapper::UInt64 => ("bigint".to_owned(), format!("{read}.value")),
            Wrapper::String => ("string".to_owned(), format!("{read}.value")),
            Wrapper::Bytes => ("Uint8Array".to_owned(), format!("{read}.value")),
            Wrapper::Timestamp | Wrapper::Duration => (name, read),
        },
        _ => (name, read),
    }))
}

/// The message `item` of a list or batch: those handles decode through the
/// item's schema, so the item is a generated message.
fn item_of(
    contract: &Contract,
    imports: &mut Imports,
    item: &Wire,
    at: &str,
) -> anyhow::Result<(String, bool)> {
    ensure!(
        matches!(item, Wire::Message(_)),
        "{at}: a list or batch yields a generated message, not `{}`",
        item.full_name()
    );
    let message = contract.message(item.full_name())?;
    let name = imports.message(&message);
    let sealed = imports.answered(&message);
    Ok((name, sealed))
}

/// The TypeScript type of the options `export` takes: its call options
/// (list options for a list) and the optional fields of its args. The second
/// value is the declaration of a named options type, when there are optional
/// fields to name. `owner` is the client Type the name starts with when it is
/// one of [`shared_options`], else empty.
fn options_type(
    export: &Export,
    args: &[Arg],
    owner: &str,
    takes_env: bool,
) -> (String, Option<String>) {
    let list = is_list(export);
    let base = if list { "ListOptions" } else { "CallOptions" };
    let mut own: Vec<(&str, &str)> = args
        .iter()
        .filter(|arg| arg.optional && !(list && arg.name == "pageSize"))
        .map(|arg| (arg.name.as_str(), arg.ty.as_str()))
        .collect();
    if takes_env {
        own.push(("cookieJar", "SdkCookieJar"));
    }
    if own.is_empty() {
        return (base.to_owned(), None);
    }
    let name = format!("{owner}{}Options", pascal(&export.typescript_name()));
    let mut text = format!("export type {name} = {base} & {{\n");
    for (member, ty) in own {
        let _ = writeln!(text, "  readonly {member}?: {ty};");
    }
    text.push_str("};\n");
    (name, Some(text))
}

fn is_list(export: &Export) -> bool {
    matches!(
        export.ret,
        Return::Handle {
            kind: HandleKind::List,
            ..
        }
    )
}

/// Whether `arg` of `export` travels in the trailing options rather than
/// positionally: an optional field, or the page size of a list, which
/// `ListOptions` carries.
fn in_options(export: &Export, arg: &Arg) -> bool {
    arg.optional || (is_list(export) && arg.name == "pageSize")
}

/// The `request` bytes of a call: the args message, built from the
/// parameters and the optional fields of the options.
fn request_ts(export: &Export, schema: &str, args: &[Arg]) -> String {
    let members: Vec<String> = args
        .iter()
        .map(|arg| {
            if in_options(export, arg) {
                format!("{0}: opts?.{0}", arg.name)
            } else if arg.list {
                format!("{}: [...{}]", arg.name, arg.param)
            } else if arg.param != arg.name {
                format!("{}: {}", arg.name, arg.param)
            } else {
                arg.name.clone()
            }
        })
        .collect();
    let init = if members.is_empty() {
        String::new()
    } else {
        format!(", {{ {} }}", members.join(", "))
    };
    format!("toBinary({schema}, create({schema}{init}))")
}

/// One method of a generated client.
struct Method {
    /// The class member.
    text: String,
    /// The name and declaration of the options type the method names, when
    /// it declares one.
    options: Option<(String, String)>,
    /// The signature, as the surface declares it.
    signature: String,
}

/// The type a parameter of a host interface method has in TypeScript; `None`
/// when `field` is repeated, optional or of another kind than the parameter.
fn host_arg_ts(param: &Param, field: &FieldDescriptor) -> Option<&'static str> {
    let optional = field
        .field_descriptor_proto()
        .proto3_optional
        .unwrap_or(false);
    if field.is_list() || optional {
        return None;
    }
    match (HostArg::of(&param.ty), field.kind()) {
        (Some(HostArg::String), Kind::String) => Some("string"),
        (Some(HostArg::Int64), Kind::Int64) => Some("bigint"),
        (Some(HostArg::Bool), Kind::Bool) => Some("boolean"),
        (Some(HostArg::Bytes), Kind::Bytes) => Some("Uint8Array"),
        _ => None,
    }
}

/// The signature of `method` of a host interface: its parameters in signature
/// order, which is the order the core passes them in and so the order its
/// arguments message declares them in.
///
/// # Errors
///
/// An arguments message the descriptor set lacks, one whose fields are not the
/// parameters in parameter order, and a field that is not a singular field of
/// the parameter's kind.
fn host_method_ts(
    contract: &Contract,
    imports: &mut Imports,
    interface: &str,
    method: &HostMethod,
) -> anyhow::Result<String> {
    let args = method.args.full_name.as_str();
    let at = format!(
        "host interface method `{interface}::{}` (args `{args}`)",
        method.name
    );
    let fields: Vec<FieldDescriptor> = contract.message(args)?.fields().collect();
    let wanted: Vec<String> = method.params.iter().map(Param::json_name).collect();
    let declared: Vec<&str> = fields.iter().map(FieldDescriptor::json_name).collect();
    ensure!(
        wanted == declared,
        "{at}: the message declares fields {declared:?} but the parameters are {wanted:?}, in order"
    );
    if let Some(oneof) = fields.iter().find_map(declared_oneof) {
        return Err(anyhow!(
            "{at}: the message declares the oneof `{}`, which a host interface cannot spell",
            oneof.name()
        ));
    }
    let mut params = method
        .params
        .iter()
        .zip(&fields)
        .map(|(param, field)| {
            let name = param.json_name();
            let ty = host_arg_ts(param, field).ok_or_else(|| {
                anyhow!(
                    "{at}: field `{name}` is not a singular field of the kind of `{}`",
                    param.ty
                )
            })?;
            Ok(format!("{}: {ty}", param_identifier(&name)))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let (doc, answer) = match &method.answer {
        HostAnswer::Bool => ("", "boolean".to_owned()),
        HostAnswer::Fallible => (
            "  /** Throw, or return a promise that rejects, when you cannot answer; the export then fails `SERVICE_UNAVAILABLE` with none of it. */\n",
            "boolean | Promise<never>".to_owned(),
        ),
        HostAnswer::Bytes => {
            params.push("signal: AbortSignal".to_owned());
            (
                "  /** Answer the bytes or a promise of them; throw or reject when you cannot answer: the export then fails `SERVICE_UNAVAILABLE` with none of it. `signal` aborts when the SDK stops waiting. */\n",
                "Uint8Array | Promise<Uint8Array>".to_owned(),
            )
        }
        HostAnswer::Message(message) => {
            params.push("signal: AbortSignal".to_owned());
            let name = imports.message(&contract.message(&message.full_name)?);
            let shape = format!("MessageInitShape<typeof {name}Schema>");
            (
                "  /** Answer the message or a promise of it; throw or reject when you cannot answer: the export then fails `SERVICE_UNAVAILABLE` with none of it. `signal` aborts when the SDK stops waiting. */\n",
                format!("{shape} | Promise<{shape}>"),
            )
        }
    };
    Ok(format!(
        "{doc}  {}({}): {answer};\n",
        typescript_name(&method.name),
        params.join(", ")
    ))
}

/// The interface a caller implements for `host`, as `client.ts` and the
/// surface declare it.
///
/// # Errors
///
/// As [`host_method_ts`].
fn host_interface_ts(
    contract: &Contract,
    imports: &mut Imports,
    host: &HostInterface,
) -> anyhow::Result<String> {
    let mut members = String::new();
    for method in &host.methods {
        members.push_str(&host_method_ts(contract, imports, &host.name, method)?);
    }
    let later =
        |method: &&HostMethod| matches!(method.answer, HostAnswer::Bytes | HostAnswer::Message(_));
    let asked = match host.methods.iter().filter(later).count() {
        0 => " It is asked synchronously, and only the boolean `true` is a yes.",
        answering if answering == host.methods.len() => "",
        _ => " A boolean method is asked synchronously, and only the boolean `true` is a yes.",
    };
    Ok(format!(
        "/** Implemented by the caller.{asked} */\nexport interface {} {{\n{members}}}\n",
        host.name
    ))
}

/// Whether a method of `host` answers a message.
fn answers_message(host: &HostInterface) -> bool {
    host.methods
        .iter()
        .any(|method| matches!(method.answer, HostAnswer::Message(_)))
}

/// What `client.ts` passes the core for a `host` that answers messages: every
/// message answer as its bytes, every other method as the caller wrote it. An
/// answer that is not an object is refused, never read as an empty message.
///
/// # Errors
///
/// An answer message the descriptor set lacks.
fn host_encoder_ts(
    contract: &Contract,
    imports: &mut Imports,
    host: &HostInterface,
) -> anyhow::Result<String> {
    let ty = &host.name;
    let mut members = String::new();
    for method in &host.methods {
        let name = typescript_name(&method.name);
        let args = format!("...args: Parameters<{ty}[\"{name}\"]>");
        if let HostAnswer::Message(message) = &method.answer {
            let schema = format!(
                "{}Schema",
                imports.message(&contract.message(&message.full_name)?)
            );
            let _ = write!(
                members,
                "    {name}: async ({args}): Promise<Uint8Array> => {{\n      const answer = await host.{name}(...args);\n      if (typeof answer !== \"object\" || answer === null || Array.isArray(answer)) {{\n        throw new TypeError(\"the answer is not a message\");\n      }}\n      return toBinary({schema}, create({schema}, answer));\n    }},\n"
            );
        } else {
            let _ = writeln!(members, "    {name}: ({args}) => host.{name}(...args),");
        }
    }
    Ok(format!(
        "function encoding{ty}(host: {ty}): object {{\n  return {{\n{members}  }};\n}}\n\n"
    ))
}

/// How a generated method calls its wasm export.
#[derive(Clone, Copy)]
struct Calling<'a> {
    receiver: &'a str,
    lead: &'a str,
    wasm_name: &'a str,
    owner: &'a str,
    takes_env: bool,
}

/// The TypeScript method for `export`, indented as a class member. `receiver`
/// is what the wasm export is read off: `this.#wasm` for a method, the glue
/// class for a static export or an object's method. `lead` is what that call
/// passes before the request: the handle of the object whose method it is.
/// `owner` is as in [`options_type`].
///
/// # Errors
///
/// As [`args_of`], and a list or batch item that is not a generated message.
fn method_ts(
    contract: &Contract,
    imports: &mut Imports,
    export: &Export,
    calling: Calling<'_>,
) -> anyhow::Result<Method> {
    let Calling {
        receiver,
        lead,
        wasm_name,
        owner,
        takes_env,
    } = calling;
    let name = export.typescript_name();
    let args = args_of(contract, imports, export)?;
    let objects = object_params(export);
    let hosts = host_params(export);
    for own in objects.iter().chain(&hosts).map(|param| param.json_name()) {
        ensure!(
            !RESERVED.contains(&own.as_str()),
            "`{}`: parameter `{own}` takes a name the generated body owns ({})",
            export.method,
            RESERVED.join(", ")
        );
    }
    ensure!(
        objects.is_empty()
            || !matches!(
                export.ret,
                Return::Handle {
                    kind: HandleKind::List | HandleKind::Batch,
                    ..
                }
            ),
        "`{}` takes an object and returns a list or a batch: only a message, a scalar, an object or a stream answers a call that takes an object",
        export.method
    );
    // What follows the request: the handle of each object, then each host
    // value, through its encoding adapter when it answers a message.
    let trail: String = objects
        .iter()
        .map(|object| format!(", handleOf({})", param_identifier(&object.json_name())))
        .chain(hosts.iter().map(|host| {
            let value = param_identifier(&host.json_name());
            match host.host_name() {
                Some(ty) if imports.encoded.contains(&ty) => format!(", encoding{ty}({value})"),
                _ => format!(", {value}"),
            }
        }))
        .collect();
    let (opts_ty, declaration) = options_type(export, &args, owner, takes_env);
    let schema = format!(
        "{}Schema",
        imports.message(&contract.message(args_name(export))?)
    );
    let request = request_ts(export, &schema, &args);
    let data = |arg: &Arg| format!("{}: {}", arg.param, arg.ty);
    let mut params: Vec<String> = match &export.input {
        Input::Fields(all) => all
            .iter()
            .filter_map(|param| {
                let name = param_identifier(&param.json_name());
                if param.object {
                    return Some(format!("{name}: {}", object_type(param)));
                }
                if let Some(host) = param.host_name() {
                    return Some(format!("{name}: {host}"));
                }
                args.iter()
                    .find(|arg| arg.slot == param.json_name() && !in_options(export, arg))
                    .map(data)
            })
            .collect(),
        Input::Message(_) => args
            .iter()
            .filter(|arg| !in_options(export, arg))
            .map(data)
            .collect(),
    };
    if !export.sync || declaration.is_some() {
        params.push(format!("opts?: {opts_ty}"));
    }
    let params = params.join(", ");
    let at = format!("`{}`", export.method);
    let call = format!("{receiver}.{wasm_name}");
    let ctx = "const ctx = callCtx(opts?.signal);\n    ";
    let env = if takes_env {
        ", hostOf({ ...browserBffSession(), ...(opts?.cookieJar && { cookieJar: opts.cookieJar }) }, sink, SDK_PACKAGE_VERSION)"
    } else {
        ""
    };
    let tail = format!(
        "{lead}request, ctx.traceparent, ctx.tracestate, ctx.baggage, ctx.signal{trail}{env}"
    );
    let sync_args = format!("{lead}request{trail}{env}");
    let guard = "    } catch (rejection) {\n      throw mapError(rejection);\n    }\n  }\n";
    let (ret, text) = match &export.ret {
        Return::Handle { kind, item } => {
            let (item_ty, sealed) = item_of(contract, imports, item, &at)?;
            let mut page = format!("decodePage(delivered, {item_ty}Schema)");
            let mut one = format!("fromBinary({item_ty}Schema, bytes)");
            let mut chunk = format!("decodeBatchChunk(bytes, {item_ty}Schema)");
            if sealed {
                page = format!(
                    "{{\n        const page = {page};\n        page.items.forEach((item) => sealRedacted(REDACTIONS, item));\n        return page;\n      }}"
                );
                one = format!("sealRedacted(REDACTIONS, {one})");
                chunk = format!(
                    "{chunk}.map((outcome) => (\"ok\" in outcome ? {{ ok: sealRedacted(REDACTIONS, outcome.ok) }} : outcome))"
                );
            }
            match kind {
                HandleKind::List => (
                    format!("ListCall<{item_ty}>"),
                    format!(
                        "  {name}({params}): ListCall<{item_ty}> {{\n    {ctx}const request = {request};\n    return listCall<{item_ty}>({{\n      walk: {call}({tail}),\n      prefetch: opts?.prefetch,\n      decodePage: (delivered) => {page},\n      mapError,\n      sink,\n    }});\n  }}\n"
                    ),
                ),
                HandleKind::Stream => (
                    format!("AsyncIterable<{item_ty}>"),
                    format!(
                        "  {name}({params}): AsyncIterable<{item_ty}> {{\n    {ctx}const request = {request};\n    return iterableOf<{item_ty}>(\n      () => {call}({tail}),\n      (bytes) => {one},\n      mapError,\n    );\n  }}\n"
                    ),
                ),
                HandleKind::Batch => (
                    format!("AsyncIterable<BatchItem<{item_ty}>[]>"),
                    format!(
                        "  {name}({params}): AsyncIterable<BatchItem<{item_ty}>[]> {{\n    {ctx}const request = {request};\n    return iterableOf<BatchItem<{item_ty}>[]>(\n      () => {call}({tail}),\n      (bytes) => {chunk},\n      mapError,\n    );\n  }}\n"
                    ),
                ),
            }
        }
        Return::Object { name: object, .. } if export.sync => (
            object.clone(),
            format!(
                "  {name}({params}): {object} {{\n    const request = {request};\n    try {{\n      const bytes = {call}({sync_args});\n      return new {object}(bytes);\n{guard}"
            ),
        ),
        Return::Object { name: object, .. } => (
            format!("Promise<{object}>"),
            format!(
                "  async {name}({params}): Promise<{object}> {{\n    {ctx}const request = {request};\n    try {{\n      const bytes = await {call}({tail});\n      return new {object}(bytes);\n{guard}"
            ),
        ),
        Return::Result { ok, .. } if !export.sync => {
            let (ty, body) = match decoded(contract, imports, ok, "bytes")? {
                Some((ty, expr)) => (
                    ty,
                    format!("const bytes = await {call}({tail});\n      return {expr};"),
                ),
                None => ("void".to_owned(), format!("await {call}({tail});")),
            };
            (
                format!("Promise<{ty}>"),
                format!(
                    "  async {name}({params}): Promise<{ty}> {{\n    {ctx}const request = {request};\n    try {{\n      {body}\n{guard}"
                ),
            )
        }
        Return::Optional(wire) => {
            let Some((ty, expr)) = decoded(contract, imports, wire, "bytes.subarray(1)")? else {
                bail!("{at}: an optional return is of a scalar");
            };
            (
                format!("{ty} | null"),
                format!(
                    "  {name}({params}): {ty} | null {{\n    const request = {request};\n    try {{\n      const bytes = {call}({sync_args});\n      return bytes.length === 0 ? null : {expr};\n{guard}"
                ),
            )
        }
        Return::Value(wire) | Return::Result { ok: wire, .. } => {
            let (ty, body) = match decoded(contract, imports, wire, "bytes")? {
                Some((ty, expr)) => (
                    ty,
                    format!("const bytes = {call}({sync_args});\n      return {expr};"),
                ),
                None => ("void".to_owned(), format!("{call}({sync_args});")),
            };
            (
                ty.clone(),
                format!(
                    "  {name}({params}): {ty} {{\n    const request = {request};\n    try {{\n      {body}\n{guard}"
                ),
            )
        }
        Return::Unit => (
            "void".to_owned(),
            format!(
                "  {name}({params}): void {{\n    const request = {request};\n    try {{\n      {call}({sync_args});\n{guard}"
            ),
        ),
    };
    Ok(Method {
        text,
        options: declaration.map(|text| (opts_ty, text)),
        signature: format!("  {name}({params}): {ret};\n"),
    })
}

/// The top-level functions of one static export: the member `method_ts` wrote,
/// dedented and declared as a function, and its line in the surface.
///
/// The wasm module is not loaded when `client.ts` is evaluated, so a constant
/// is a function that takes nothing, and every static export reads the module
/// behind `loaded()`, which refuses a caller that has not awaited `init()`.
fn free_function(method: &Method) -> (String, String) {
    let body: String = method
        .text
        .lines()
        .map(|line| format!("{}\n", line.strip_prefix("  ").unwrap_or(line)))
        .collect();
    let (asyncness, body) = match body.strip_prefix("async ") {
        Some(rest) => ("async ", rest),
        None => ("", body.as_str()),
    };
    let text = format!("\n/** {STATIC_DOC} */\nexport {asyncness}function {body}");
    let signature = format!(
        "\n/** {STATIC_DOC} */\nexport declare function {};\n",
        method.signature.trim().trim_end_matches(';')
    );
    (text, signature)
}

/// A member `method_ts` wrote, declared on the class itself.
fn static_member(member: &str) -> String {
    format!("  static {}", member.strip_prefix("  ").unwrap_or(member))
}

/// The sentence every static export documents.
const STATIC_DOC: &str =
    "Callable once `init()` has resolved; throws `SdkNotInitializedError` before.";

/// The identifiers `client.ts` and the entry of the package already use, which
/// a static export cannot take.
const TAKEN: [&str; 36] = [
    VERSION_CONST,
    "sealRedacted",
    "Redactions",
    "REDACTIONS",
    "init",
    "sdkBuildInfo",
    "loaded",
    "SdkNotInitializedError",
    "sink",
    "mapError",
    "create",
    "fromBinary",
    "toBinary",
    "callCtx",
    "decodeBatchChunk",
    "decodePage",
    "hostOf",
    "browserBffSession",
    "cookieJar",
    "iterableOf",
    "JsSpanSink",
    "listCall",
    "mapCallError",
    "pageOrigin",
    "RUNTIME_BOUNDARY",
    "WRAPPER_BOUNDARY",
    "CallOptions",
    "ListOptions",
    "SdkSession",
    "SdkCookieJar",
    "handleOf",
    "OBJECT_HANDLES",
    "STATIC_MINTS",
    "staticObject",
    "WASM_OF",
    "shareOf",
];

/// The words TypeScript refuses as the name of a function or parameter.
const RESERVED_WORDS: [&str; 48] = [
    "arguments",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "eval",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];

/// What `client.ts` is made of, and the other generated files refer to.
struct Rendered {
    /// `client.ts`.
    client: String,
    /// The messages and enums the signatures name.
    imports: Imports,
    /// The names `client.ts` declares for callers: the method options types,
    /// the options of the entry and its result.
    declared: Vec<String>,
    /// The declarations of the surface, after its imports.
    surface: String,
    /// The entry function's name.
    entry: Option<String>,
    /// The names of the top-level functions of the static exports.
    functions: Vec<String>,
}

/// The options the clients' options messages declare, as one list in order of
/// first appearance.
///
/// # Errors
///
/// An options message the descriptor set lacks, an option that takes the name
/// of the entry's base address, one name with two types, or an option that
/// carries transport trust (see [`crate::option_guard::check_options`]).
fn client_options(
    contract: &Contract,
    imports: &mut Imports,
    model: &Model,
) -> anyhow::Result<Vec<(String, String)>> {
    let mut union: Vec<(String, String)> = Vec::new();
    for (client, field) in option_fields(contract, model)? {
        let ty = field_ts(imports, &field);
        merge_option(&mut union, field.json_name().to_owned(), ty, &client.ty)?;
    }
    Ok(union)
}

/// The wasm class of `client`: the glue's name for it.
fn wasm_class(package: &Package, client: &Client) -> anyhow::Result<String> {
    let constructor = export_name(&package.service, &client.ty, "new")?;
    Ok(constructor.trim_end_matches("__new").to_owned())
}

/// The computed member name of a credential object's class.
const CREDENTIAL_KEY: &str = "[credentialAnswer](";

/// The import of the symbols that name a credential object's members.
const CREDENTIAL_IMPORT: &str =
    "import { credentialAnswer, credentialPeers } from \"@brefwiz/api-bones-sdk-runtime\";\n";

/// The handle table every object class shares: the handle bytes the core
/// answered, by object. The class holds nothing else and checks nothing; the
/// core refuses a released, foreign or never-issued handle. The table is
/// shared by every module instance of the package in the realm, so an object
/// of one instance reaches another instance's core with the handle it was
/// issued, and that core refuses it as foreign; a table of its own per
/// instance would send an empty handle, which the core reads as released.
const OBJECT_HANDLES_TS: &str = r#"
const OBJECT_HANDLES = ((globalThis as unknown as Record<symbol, WeakMap<object, Uint8Array>>)[Symbol.for("@brefwiz/api-bones-sdk/object-handles")] ??= new WeakMap<object, Uint8Array>());

function handleOf(object: object): Uint8Array {
  return OBJECT_HANDLES.get(object) ?? new Uint8Array(0);
}
"#;

/// The handle table of a package with static objects: a static's handle is
/// minted on its first use. A static is built without its constructor, so no
/// finalizer holds it, and releasing it does nothing.
const STATIC_HANDLES_TS: &str = r#"
const OBJECT_HANDLES = ((globalThis as unknown as Record<symbol, WeakMap<object, Uint8Array>>)[Symbol.for("@brefwiz/api-bones-sdk/object-handles")] ??= new WeakMap<object, Uint8Array>());
const STATIC_MINTS = ((globalThis as unknown as Record<symbol, WeakMap<object, () => Uint8Array>>)[Symbol.for("@brefwiz/api-bones-sdk/static-mints")] ??= new WeakMap<object, () => Uint8Array>());

function handleOf(object: object): Uint8Array {
  let handle = OBJECT_HANDLES.get(object);
  const mint = STATIC_MINTS.get(object);
  if (handle === undefined && mint !== undefined) {
    handle = mint();
    OBJECT_HANDLES.set(object, handle);
  }
  return handle ?? new Uint8Array(0);
}

function staticObject<T extends object>(type: { readonly prototype: T }, mint: () => Uint8Array): T {
  const object = Object.create(type.prototype, { free: { value: () => {} } }) as T;
  STATIC_MINTS.set(object, mint);
  return object;
}
"#;

/// The table of the clients a constructor opens another client over: the glue
/// object of each `shared` client, written only by the constructor of a
/// `shared` class and read only by the static of a constructor. The module's
/// own, never a global symbol, so no other package reaches it; `shareOf` asks
/// the glue object for its handle and raises the typed `HANDLE_FOREIGN` the
/// core raises for a handle of another module instance, before any wasm call,
/// for an argument the table does not hold.
const WASM_OF_TS: &str = r#"
const WASM_OF = /*#__PURE__*/ new WeakMap<object, unknown>();

function shareOf(arg: object): Uint8Array {
  const wasm = WASM_OF.get(arg) as { __api_bones_sdk_share(): Uint8Array } | undefined;
  if (wasm === undefined) {
    throw new BonesError({ code: "HANDLE_FOREIGN", emitter: "bones", platform: "CONFLICT", connectCode: "failed_precondition", message: "this object handle belongs to another module instance" });
  }
  return wasm.__api_bones_sdk_share();
}
"#;

/// The static of the constructor `constructor` of the client class `ty`, whose
/// glue class is `class`, and its signature: `ty` opened over the client
/// `constructor.arg` shares. The argument is named as a type only; the handle
/// the core refuses (an argument that is none of the package's, a released or a
/// foreign one) is a typed error through `mapError`.
fn constructor_static(
    service: &str,
    constructor: &Constructor,
    class: &str,
) -> anyhow::Result<(String, String)> {
    let name = constructor.typescript_name();
    let arg = lower_first(&constructor.arg);
    let glue = export_name(service, &constructor.target, &constructor.method)?;
    let signature = format!(
        "static {name}({arg}: {}): {}",
        constructor.arg, constructor.target
    );
    let text = format!(
        "\n  /** This client opened over `{arg}`: it shares the connection and the state of `{arg}` and keeps working when `{arg}` is dropped. {STATIC_DOC} */\n  {signature} {{\n    try {{\n      return new {}((loaded(), {class}).{glue}(shareOf({arg})));\n    }} catch (rejection) {{\n      throw mapError(rejection);\n    }}\n  }}\n",
        constructor.target
    );
    Ok((text, format!("  {signature};\n")))
}

/// The members through which the runtime asks a credential object for its
/// answer and its peers, and their signatures in the surface: the bytes of a
/// `bones.sdk.v1.CredentialAnswer` and of a `bones.sdk.v1.CredentialPeers` the
/// core computes with the glue class `class`. The symbols are the runtime's, so
/// no name of the package is taken.
fn credential_member(class: &str) -> (String, &'static str) {
    let text = format!(
        "\n  [credentialAnswer](refresh: boolean, signal: AbortSignal): Promise<Uint8Array> {{\n    return ((loaded(), {class}).answer(handleOf(this), refresh, signal) as Promise<Uint8Array>).catch((rejection: unknown) => {{\n      throw mapError(rejection);\n    }});\n  }}\n\n  [credentialPeers](): Uint8Array {{\n    try {{\n      return (loaded(), {class}).peers(handleOf(this)) as Uint8Array;\n    }} catch (rejection) {{\n      throw mapError(rejection);\n    }}\n  }}\n"
    );
    (
        text,
        "  [credentialAnswer](refresh: boolean, signal: AbortSignal): Promise<Uint8Array>;\n  [credentialPeers](): Uint8Array;\n",
    )
}

/// The property of an object's `pub` field: the table that keeps the object it
/// answered, the getter that mints it through `glue` on first read, and the
/// surface's declaration.
fn field_property(field: &ObjectField, glue: &str) -> (String, String, String) {
    let ObjectField { ty, of, name } = field;
    let property = lower_camel(std::iter::once(name.as_str()));
    let table = format!("{ty}_{name}");
    (
        format!("\nconst {table} = new WeakMap<object, {of}>();\n"),
        format!(
            "\n  get {property}(): {of} {{\n    let held = {table}.get(this);\n    if (held === undefined) {{\n      try {{\n        held = new {of}((loaded(), {glue})(handleOf(this)) as Uint8Array);\n      }} catch (rejection) {{\n        throw mapError(rejection);\n      }}\n      {table}.set(this, held);\n    }}\n    return held;\n  }}\n"
        ),
        format!("  readonly {property}: {of};\n"),
    )
}

/// The class of an object type `ty` whose glue class is `class`: its
/// finalizer, `free`, `[Symbol.dispose]` and its `members`, and the same in
/// the surface.
///
/// The class has no public constructor: the export that returns it builds it
/// from the handle the core answered. The finalizer frees the handle of an
/// object nobody released, and holds the handle, never the object.
///
/// A `credential` object declares members keyed by the runtime's symbols, and a
/// bundler keeps a class declaration with such a key whether or not it is used.
/// Its class is therefore the value of a call marked pure, with the type of the
/// same name declared beside it.
fn object_class(
    ty: &str,
    class: &str,
    credential: bool,
    members: &str,
    surface_members: &str,
) -> (String, String) {
    let free = format!("(loaded(), {class}).__api_bones_sdk_free");
    let (opens, closes) = if credential {
        (
            format!("export const {ty} = /*#__PURE__*/ (() =>\n  class {ty}"),
            format!(")();\nexport type {ty} = InstanceType<typeof {ty}>;"),
        )
    } else {
        (format!("export class {ty}"), String::new())
    };
    let text = format!(
        "\nconst {ty}Finalizer = /*#__PURE__*/ new FinalizationRegistry<Uint8Array>((handle) => {{\n  try {{\n    {free}(handle);\n  }} catch {{\n    // A finalizer has no caller to tell.\n  }}\n}});\n\n{opens} {{\n  /** Built by the export that returns it; not for callers. */\n  constructor(handle: Uint8Array) {{\n    OBJECT_HANDLES.set(this, handle);\n    {ty}Finalizer.register(this, handle, this);\n  }}\n\n  /** Releases the object; releasing twice is harmless and a later call on it throws `HANDLE_RELEASED`. */\n  free(): void {{\n    {ty}Finalizer.unregister(this);\n    try {{\n      {free}(handleOf(this));\n    }} catch (rejection) {{\n      throw mapError(rejection);\n    }}\n  }}\n\n  [Symbol.dispose](): void {{\n    this.free();\n  }}\n{members}}}{closes}\n"
    );
    let signature = format!(
        "\nexport declare class {ty} {{\n  private constructor();\n  free(): void;\n  [Symbol.dispose](): void;\n{surface_members}}}\n"
    );
    (text, signature)
}

/// The TypeScript methods that name an options type on two or more client
/// Types. The options types are declared side by side in one module, so each of
/// these is named with its client Type.
///
/// # Errors
///
/// As [`args_of`].
fn shared_options(contract: &Contract, model: &Model) -> anyhow::Result<BTreeSet<String>> {
    let mut named = BTreeSet::new();
    let mut shared = BTreeSet::new();
    for (client, export) in model
        .clients
        .iter()
        .flat_map(|client| client.exports.iter().map(move |export| (client, export)))
    {
        let args = args_of(contract, &mut Imports::default(), export)?;
        let env = takes_env(model, &client.ty, &export.method);
        if options_type(export, &args, "", env).1.is_some() {
            let name = export.typescript_name();
            if !named.insert(name.clone()) {
                shared.insert(name);
            }
        }
    }
    Ok(shared)
}

/// Whether the export `method` of the client type `ty` ends in a `CallEnv`.
fn takes_env(model: &Model, ty: &str, method: &str) -> bool {
    model
        .env_exports
        .iter()
        .any(|(client, export)| client == ty && export == method)
}

/// The one peer SDK the `opens` exports of `model` open.
///
/// # Errors
///
/// A peer crate the package did not resolve, and two peers: their entries
/// would share one name.
fn peer_of<'a>(model: &Model, package: &'a Package) -> anyhow::Result<Option<&'a Peer>> {
    let crates: BTreeSet<&str> = model
        .openers
        .iter()
        .map(|opener| opener.peer_crate.as_str())
        .collect();
    ensure!(
        crates.len() < 2,
        "`opens` names more than one peer SDK: {}",
        crates.iter().copied().collect::<Vec<_>>().join(", ")
    );
    crates
        .first()
        .map(|ident| {
            package
                .peers
                .get(*ident)
                .ok_or_else(|| anyhow!("`opens = {ident}`: no peer package was resolved"))
        })
        .transpose()
}

/// `method`, which answers the credential object `object`, made to open the
/// peer's `entry` on it and answer the peer's `sdk`.
fn opened(method: Method, object: &str, entry: &str, sdk: &str) -> Method {
    let answer = format!("Promise<{object}>");
    let opened = format!("Promise<{sdk}>");
    Method {
        text: method.text.replace(&answer, &opened).replacen(
            &format!("return new {object}(bytes);"),
            &format!(
                "const c = new {object}(bytes);\n      return await {entry}({{ credential: c }}, {{ baseUrl: c.baseUrl() }});"
            ),
            1,
        ),
        signature: method.signature.replace(&answer, &opened),
        options: method.options,
    }
}

/// The static `open` of the client class `ty` and its signature: that client
/// alone, constructed by `built` as the entry constructs it. It is
/// synchronous, so it runs on the loaded module and refuses before `init()`.
fn client_opener(ty: &str, options_ty: &str, built: &str) -> (String, String) {
    let signature = format!("static open(session: SdkSession, opts?: {options_ty}): {ty}");
    let text = format!(
        "\n  /** This client alone, opened as `session` says; the base address is the page's own origin when omitted. {STATIC_DOC} */\n  {signature} {{\n    loaded();\n    const baseUrl = opts?.baseUrl ?? pageOrigin();\n    try {{\n      const host = hostOf(session, sink, SDK_PACKAGE_VERSION);\n      return {built};\n    }} catch (rejection) {{\n      throw mapError(rejection);\n    }}\n  }}\n"
    );
    (text, format!("  {signature};\n"))
}

/// `client.ts`, with what the other generated files need of it.
///
/// # Errors
///
/// As [`method_ts`] and [`client_options`], an async export `l2-methods` does
/// not list, and two protobuf types that would share an import name.
fn client_ts(
    model: &Model,
    package: &Package,
    document: &L2Methods,
    contract: &Contract,
    glue: &str,
) -> anyhow::Result<Rendered> {
    let listed: BTreeSet<&str> = document.methods.iter().map(|m| m.export.as_str()).collect();
    let mut imports = Imports {
        classes: model
            .clients
            .iter()
            .filter(|client| client.object)
            .map(|client| client.ty.clone())
            .collect(),
        ..Imports::default()
    };
    let union = client_options(contract, &mut imports, model)?;
    let service = service_pascal(&package.service);
    let entry = format!("{}Sdk", lower_first(&service));
    let sdk = format!("{service}Sdk");
    let options_ty = format!("{sdk}Options");
    let mut classes = String::new();
    let mut surface_classes = String::new();
    let mut declarations = String::new();
    let mut declared = Vec::new();
    let mut fields = String::new();
    let mut construct = String::new();
    // The `root` modules' members of the entry's result, and their names
    // beside the client fields.
    let mut root_members = String::new();
    let mut root_signatures = String::new();
    let mut root_names: BTreeSet<String> = model
        .clients
        .iter()
        .filter(|client| !client.module && !client.object)
        .map(|client| lower_first(&client.ty))
        .collect();
    // What `client.ts` takes from the glue, each by name, so a bundler keeps
    // the glue of the exports a page imports.
    let mut glue_imports: BTreeSet<String> = BTreeSet::new();
    let mut free = String::new();
    let mut surface_free = String::new();
    let mut functions: Vec<String> = Vec::new();
    let mut objects: Vec<String> = Vec::new();
    let mut taken: BTreeSet<String> = TAKEN.iter().map(|name| (*name).to_owned()).collect();
    // The entry opens instances: a crate with none has no entry.
    let has_entry = model
        .clients
        .iter()
        .any(|client| !client.module && !client.object);
    if has_entry {
        taken.insert(entry.clone());
    }
    // An opener imports the peer's entry under the names this package's own
    // entry would take.
    let peer = peer_of(model, package)?;
    if let Some(peer) = peer {
        ensure!(
            !has_entry,
            "`opens`: the crate has an instance `#[client]`, so it has its own `{entry}` entry"
        );
        for name in [&entry, &sdk] {
            ensure!(
                taken.insert(name.clone()),
                "`opens` imports `{name}` from `{}`, which this package already declares",
                peer.name
            );
        }
    }
    taken.extend(
        model
            .clients
            .iter()
            .filter(|client| client.object)
            .map(|client| format!("{}Finalizer", client.ty)),
    );
    taken.extend(
        model
            .clients
            .iter()
            .filter(|client| !client.module)
            .map(|client| client.ty.clone()),
    );
    let mut encoders = String::new();
    imports.encoded = model
        .hosts
        .iter()
        .filter(|host| answers_message(host))
        .map(|host| host.name.clone())
        .collect();
    for host in &model.hosts {
        ensure!(
            taken.insert(host.name.clone()),
            "the host interface `{}` is a name the package already exports or `client.ts` already \
             uses",
            host.name
        );
        declarations.push_str(&host_interface_ts(contract, &mut imports, host)?);
        if answers_message(host) {
            encoders.push_str(&host_encoder_ts(contract, &mut imports, host)?);
        }
        declarations.push('\n');
        declared.push(host.name.clone());
    }
    ensure!(
        has_entry || model.roots.is_empty(),
        "`root`: the crate has no instance `#[client]`, so no entry"
    );
    let shared = shared_options(contract, model)?;
    let constructed = !model.constructors.is_empty();
    for client in &model.clients {
        let rooted = model.roots.contains(&client.ty);
        let ty = &client.ty;
        let class = wasm_class(package, client)?;
        let mut members = String::new();
        let mut surface_members = String::new();
        let mut member_names = BTreeSet::new();
        for export in &client.exports {
            let wasm_name = export_name(&package.service, ty, &export.method)?;
            // A bin's function is in `client.ts` for its script alone: no
            // entry, surface or snapshot names it.
            let runs_as_bin = model.is_bin(ty, &export.method);
            if !export.sync && !runs_as_bin && !listed.contains(wasm_name.as_str()) {
                return Err(anyhow!("`{wasm_name}` is not in l2-methods"));
            }
            let is_static = export.shape != Shape::Method;
            let class_static = client.object && is_static;
            let lead = if client.object && !is_static {
                "handleOf(this), "
            } else {
                ""
            };
            let name = export.typescript_name();
            ensure!(
                member_names.insert(name.clone()),
                "`{}` is the TypeScript name `{name}`, which another export of `{ty}` takes",
                export.method
            );
            if export.js_name.is_some() {
                let free_function = is_static && !rooted && !client.object;
                ensure!(
                    !(free_function && RESERVED_WORDS.contains(&name.as_str())),
                    "`{}`: `js_name` `{name}` is a reserved word, which a free function cannot \
                     be named",
                    export.method
                );
                ensure!(
                    name != "constructor"
                        && !(client.object && !is_static && name == "free")
                        && !(class_static && name == "prototype"),
                    "`{}`: `js_name` `{name}` is a member the class already has",
                    export.method
                );
            }
            let receiver = if is_static || client.object {
                glue_imports.insert(class.clone());
                format!("(loaded(), {class})")
            } else {
                "this.#wasm".to_owned()
            };
            let owner = if shared.contains(&export.typescript_name()) {
                ty.as_str()
            } else {
                ""
            };
            let method = method_ts(
                contract,
                &mut imports,
                export,
                Calling {
                    receiver: &receiver,
                    lead,
                    wasm_name: &wasm_name,
                    owner,
                    takes_env: takes_env(model, ty, &export.method),
                },
            )?;
            let opens = model
                .openers
                .iter()
                .any(|opener| opener.client == *ty && opener.method == export.method);
            let method = match &export.ret {
                Return::Object { name, .. } if opens => opened(method, name, &entry, &sdk),
                _ => method,
            };
            if let Some((name, text)) = &method.options {
                declarations.push_str(text);
                declarations.push('\n');
                declared.push(name.clone());
            }
            if rooted && !runs_as_bin {
                let name = export.typescript_name();
                ensure!(
                    root_names.insert(name.clone()),
                    "the root member `{}` is `{name}`, which `{sdk}` already holds",
                    export.method
                );
                let _ = writeln!(root_members, "{},", method.text.trim_end());
                root_signatures.push_str(&method.signature);
            } else if class_static {
                members.push('\n');
                members.push_str(&static_member(&method.text));
                surface_members.push_str(&static_member(&method.signature));
            } else if is_static {
                let name = export.typescript_name();
                ensure!(
                    taken.insert(name.clone()),
                    "the static export `{}` is the TypeScript function `{name}`, which the package \
                     already exports or `client.ts` already uses",
                    export.method
                );
                let (text, signature) = free_function(&method);
                free.push_str(&text);
                if !runs_as_bin {
                    functions.push(name);
                    surface_free.push_str(&signature);
                }
            } else {
                members.push('\n');
                members.push_str(&method.text);
                surface_members.push_str(&method.signature);
            }
        }
        if client.module {
            continue;
        }
        if client.object {
            let credential = model.is_credential_object(ty);
            if credential {
                let answering = credential_class_name(&package.service, ty)?;
                let (text, signature) = credential_member(&answering);
                glue_imports.insert(answering);
                members.push_str(&text);
                surface_members.push_str(signature);
            }
            for field in model.object_fields.iter().filter(|field| field.ty == *ty) {
                let glue = export_name(&package.service, ty, &format!("field_{}", field.name))?;
                let (held, text, signature) = field_property(field, &glue);
                glue_imports.insert(glue);
                classes.push_str(&held);
                members.push_str(&text);
                surface_members.push_str(&signature);
            }
            let (text, signature) =
                object_class(ty, &class, credential, &members, &surface_members);
            glue_imports.insert(class);
            classes.push_str(&text);
            surface_classes.push_str(&signature);
            objects.push(ty.clone());
            continue;
        }
        let remembered = if constructed && model.is_shared(ty) {
            "    WASM_OF.set(this, wasm);\n"
        } else {
            ""
        };
        let _ = write!(
            classes,
            "\nexport class {ty} {{\n  readonly #wasm: {class};\n\n  /** Built by `{entry}`; not for callers. */\n  constructor(wasm: {class}) {{\n    this.#wasm = wasm;\n{remembered}  }}\n"
        );
        let _ = write!(
            surface_classes,
            "\nexport declare class {ty} {{\n  private constructor();\n"
        );
        classes.push_str(&members);
        surface_classes.push_str(&surface_members);
        let options = match options_name(client) {
            None => "new Uint8Array(0)".to_owned(),
            Some(full) => {
                let message = contract.message(full)?;
                let schema = format!("{}Schema", imports.message(&message));
                let picks: Vec<String> = message
                    .fields()
                    .map(|f| format!("{0}: opts?.{0}", f.json_name()))
                    .collect();
                format!(
                    "toBinary({schema}, create({schema}, {{ {} }}))",
                    picks.join(", ")
                )
            }
        };
        // The one construction of the client: its own `open` and the entry.
        let built = format!(
            "new {ty}({class}.{class}__new(baseUrl, host, {options}, WRAPPER_BOUNDARY, RUNTIME_BOUNDARY))"
        );
        let (opener, opener_signature) = client_opener(ty, &options_ty, &built);
        classes.push_str(&opener);
        surface_classes.push_str(&opener_signature);
        for constructor in model.constructors_of(ty) {
            let (text, signature) = constructor_static(&package.service, constructor, &class)?;
            classes.push_str(&text);
            surface_classes.push_str(&signature);
        }
        glue_imports.insert(class);
        classes.push_str("}\n");
        surface_classes.push_str("}\n");
        let _ = writeln!(fields, "  readonly {}: {ty};", lower_first(ty));
        let _ = writeln!(construct, "      {}: {built},", lower_first(ty));
    }
    let mut held_objects = String::new();
    for held in &model.statics {
        let name = lower_camel(std::iter::once(held.name.to_lowercase().as_str()));
        ensure!(
            taken.insert(name.clone()),
            "the static `{}` is the TypeScript const `{name}`, which the package already exports \
             or `client.ts` already uses",
            held.name
        );
        let ty = &held.ty;
        let mint = export_name(&package.service, ty, &format!("static_{}", held.name))?;
        glue_imports.insert(mint.clone());
        let _ = write!(
            held_objects,
            "\nexport const {name}: {ty} = /*#__PURE__*/ staticObject<{ty}>({ty}, () => (loaded(), {mint})() as Uint8Array);\n"
        );
        let _ = write!(surface_free, "\nexport declare const {name}: {ty};\n");
        functions.push(name);
    }
    let mut options_decl = format!(
        "/** What the entry takes besides the session: the server's address and the options of its clients. */\nexport interface {options_ty} {{\n  /** The server's address; the page's own origin when omitted. */\n  readonly baseUrl?: string;\n"
    );
    for (name, ty) in &union {
        let _ = writeln!(options_decl, "  readonly {name}?: {ty};");
    }
    options_decl.push_str("}\n");
    let sdk_decl = format!(
        "/** Every client of the service, opened from one session. */\nexport interface {sdk} {{\n{fields}{root_signatures}}}\n"
    );
    let entry_fn = format!(
        "\n/** Opens every client of the service as `session` says, all over one host; the base address is the page's own origin when omitted. */\nexport async function {entry}(session: SdkSession, opts?: {options_ty}): Promise<{sdk}> {{\n  const baseUrl = opts?.baseUrl ?? pageOrigin();\n  await init();\n  try {{\n    const host = hostOf(session, sink, SDK_PACKAGE_VERSION);\n    return {{\n{construct}{root_members}    }};\n  }} catch (rejection) {{\n    throw mapError(rejection);\n  }}\n}}\n"
    );
    let redactions = wrapper_redaction::table(imports.redacted.values());
    let mut client = header(&package.license);
    client.push_str(
        "import { create, fromBinary, toBinary } from \"@bufbuild/protobuf\";\nimport {\n  callCtx,\n  decodeBatchChunk,\n  decodePage,\n  hostOf,\n  iterableOf,\n  JsSpanSink,\n  mapCallError,\n  pageOrigin,\n  RUNTIME_BOUNDARY,\n  type BatchItem,\n  type ListCall,\n  type SdkSession,\n} from \"@brefwiz/api-bones-sdk-runtime\";\n",
    );
    if redactions.is_some() {
        client.push_str(
            "import { sealRedacted, type Redactions } from \"@brefwiz/api-bones-sdk-runtime\";\n",
        );
    }
    // A client's own `open` reads the module as every static export does.
    let loads = has_entry
        || !functions.is_empty()
        || !model.bins.is_empty()
        || !objects.is_empty()
        || !root_members.is_empty();
    let init_names = if !loads {
        "init, WRAPPER_BOUNDARY"
    } else {
        "init, loaded, WRAPPER_BOUNDARY"
    };
    let _ = writeln!(
        client,
        "import {{ {} }} from \"./{glue}.js\";\nimport {{ {init_names} }} from \"./init.js\";\nimport {{ listCall }} from \"./pages.js\";\nimport type {{ CallOptions, ListOptions }} from \"./types.js\";",
        glue_imports.into_iter().collect::<Vec<_>>().join(", ")
    );
    client.push_str(&imports.lines("./", false));
    let peer_import = peer.map(|peer| {
        let name = &peer.name;
        format!("import {{ {entry}, type {sdk} }} from \"{name}\";\n")
    });
    client.push_str(peer_import.as_deref().unwrap_or_default());
    if !model.env_exports.is_empty() {
        client.push_str(
            "import { browserBffSession, type SdkCookieJar } from \"@brefwiz/api-bones-sdk-runtime\";\n",
        );
    }
    if surface_classes.contains(CREDENTIAL_KEY) {
        client.push_str(CREDENTIAL_IMPORT);
    }
    if constructed {
        client.push_str("import { BonesError } from \"@brefwiz/api-bones-sdk-runtime\";\n");
    }
    client.push_str(
        "\nconst sink = new JsSpanSink();\n\nfunction mapError(rejection: unknown): unknown {\n  return mapCallError(rejection);\n}\n\n",
    );
    client.push_str(redactions.as_deref().unwrap_or_default());
    client.push_str(&declarations);
    client.push_str(&encoders);
    if has_entry {
        client.push_str(&options_decl);
        client.push('\n');
        client.push_str(&sdk_decl);
    }
    if !objects.is_empty() {
        client.push_str(if held_objects.is_empty() {
            OBJECT_HANDLES_TS
        } else {
            STATIC_HANDLES_TS
        });
    }
    if constructed {
        client.push_str(WASM_OF_TS);
    }
    client.push_str(&classes);
    client.push_str(&held_objects);
    client.push_str(&free);
    if has_entry {
        client.push_str(&entry_fn);
    }
    if client.contains("MessageInitShape<") {
        client = client.replacen(
            "import {\n  callCtx,",
            "import type { MessageInitShape } from \"@bufbuild/protobuf\";\nimport {\n  callCtx,",
            1,
        );
    }
    // Only a client that builds a host states the version of its package.
    if client.contains(VERSION_CONST) {
        client = client.replacen(
            "import type { CallOptions, ListOptions } from \"./types.js\";\n",
            &format!(
                "import type {{ CallOptions, ListOptions }} from \"./types.js\";\nimport {{ {VERSION_CONST} }} from \"./{VERSION_MODULE}.js\";\n"
            ),
            1,
        );
    }
    imports.unambiguous()?;
    let surface = if has_entry {
        declared.push(options_ty.clone());
        declared.push(sdk.clone());
        format!(
            "{declarations}{options_decl}\n{sdk_decl}{surface_classes}{surface_free}\nexport declare function {entry}(session: SdkSession, opts?: {options_ty}): Promise<{sdk}>;\n"
        )
    } else {
        let imported = peer.map(|peer| {
            let name = &peer.name;
            format!("import type {{ {sdk} }} from \"{name}\";\n")
        });
        let imported = imported.unwrap_or_default();
        format!("{imported}{declarations}{surface_classes}{surface_free}")
    };
    Ok(Rendered {
        client,
        imports,
        declared,
        surface,
        entry: has_entry.then_some(entry),
        functions,
    })
}

/// The script of one npm bin: it writes what the export answers and exits
/// with its code; a rejection is its message on stderr and exit 1.
fn bin_ts(bin: &Bin, license: &str) -> String {
    let function = typescript_name(&bin.method);
    format!(
        "#!/usr/bin/env node\n{}import {{ {function} }} from \"../client.js\";\nimport {{ init }} from \"../init.js\";\n\ntry {{\n  await init();\n  const outcome = await {function}(process.argv.slice(2));\n  process.stdout.write(outcome.stdout);\n  process.stderr.write(outcome.stderr);\n  process.exitCode = outcome.exitCode;\n}} catch (error) {{\n  process.stderr.write(`${{error instanceof Error ? error.message : String(error)}}\\n`);\n  process.exitCode = 1;\n}}\n",
        header(license)
    )
}

/// `api-surface.d.ts`: every client class with the signatures `client.ts`
/// implements, so a reader of the tracked surface sees the same parameter
/// and return types.
fn surface_dts(
    rendered: &Rendered,
    namespaces: &BTreeMap<String, Namespace>,
    license: &str,
) -> String {
    let mut out = header(license);
    out.push_str(
        "import type { BatchItem, ListCall, SdkSession } from \"@brefwiz/api-bones-sdk-runtime\";\nimport type { MessageInitShape } from \"@bufbuild/protobuf\";\n",
    );
    let _ = writeln!(
        out,
        "import type {{ CallOptions, ListOptions }} from \"./{SOURCE_DIR}/types.js\";"
    );
    out.push_str(&rendered.imports.lines(&format!("./{SOURCE_DIR}/"), true));
    if rendered.surface.contains(CREDENTIAL_KEY) {
        out.push_str(CREDENTIAL_IMPORT);
    }
    if rendered.surface.contains("SdkCookieJar") {
        out.push_str("import type { SdkCookieJar } from \"@brefwiz/api-bones-sdk-runtime\";\n");
    }
    out.push('\n');
    out.push_str(&namespace_lines(namespaces, &format!("./{SOURCE_DIR}/")));
    out.push_str(&rendered.surface);
    out
}

/// `index.ts`, the package's one entry.
///
/// # Errors
///
/// A value namespace named as another export of the entry.
fn index_ts(
    model: &Model,
    rendered: &Rendered,
    namespaces: &BTreeMap<String, Namespace>,
    errors: &str,
    enums: Option<&str>,
    license: &str,
) -> anyhow::Result<String> {
    let mut out = header(license);
    let mut names: Vec<&str> = model
        .clients
        .iter()
        .filter(|client| !client.module)
        .map(|client| client.ty.as_str())
        .collect();
    names.extend(rendered.functions.iter().map(String::as_str));
    names.extend(rendered.entry.as_deref());
    let _ = writeln!(
        out,
        "export {{ {} }} from \"./client.js\";",
        names.join(", ")
    );
    let _ = writeln!(
        out,
        "export type {{ {} }} from \"./client.js\";",
        rendered.declared.join(", ")
    );
    out.push_str(
        "export type { BatchItem, CallOptions, CredentialSource, ListOptions, SdkSession } from \"./types.js\";\n",
    );
    out.push_str(
        "export { browserBffSession, cookieJar } from \"@brefwiz/api-bones-sdk-runtime\";\n",
    );
    out.push_str(&rendered.imports.reexports());
    let mut tail = String::from(
        "export * from \"./errors.js\";\nexport { init, SdkNotInitializedError, sdkBuildInfo } from \"./init.js\";\n",
    );
    tail.push_str(
        "export { FormatErrorOptionError, formatError, loadErrorCatalog } from \"./catalogs.js\";\nexport type { FormatErrorOptions, FormattedError } from \"./catalogs.js\";\n",
    );
    let mut taken = exported_names(&out);
    taken.extend(exported_names(&tail));
    taken.extend(exported_names(errors));
    if let Some(enums) = enums {
        let declared = exported_names(enums);
        let clashes: Vec<&str> = declared.intersection(&taken).map(String::as_str).collect();
        ensure!(
            clashes.is_empty(),
            "the enum lookups would be named {}, which the package already exports",
            clashes.join(", ")
        );
        taken.extend(declared);
        tail.push_str("export * from \"./enums.js\";\n");
    }
    if let Some((name, namespace)) = namespaces.iter().find(|(name, _)| taken.contains(*name)) {
        return Err(anyhow!(
            "{} would be the namespace `{name}`, a name the package already exports",
            namespace.source()
        ));
    }
    out.push_str(&namespace_lines(namespaces, "./"));
    out.push_str(&tail);
    Ok(out)
}

fn types_ts(license: &str) -> String {
    let mut out = header(license);
    out.push_str(
        "import type { PageOptions } from \"@brefwiz/api-bones-sdk-runtime\";\n\nexport type { BatchItem, Credential, CredentialAsk, CredentialSource, SdkSession } from \"@brefwiz/api-bones-sdk-runtime\";\n\n",
    );
    out.push_str(
        "/** Per-call options. */\nexport interface CallOptions {\n  readonly signal?: AbortSignal;\n}\n\n",
    );
    out.push_str(
        "/** Per-call options of a list: the page size, how many pages it reads ahead (0 or 1) and the signal that cancels it. */\nexport type ListOptions = Pick<PageOptions, \"pageSize\" | \"prefetch\" | \"signal\">;\n",
    );
    out
}

fn errors_ts(errors: &[ErrorCodes], license: &str) -> String {
    let mut out = header(license);
    out.push_str(
        "export { BonesError, PageError, isCursorRejected, sourceRefusal } from \"@brefwiz/api-bones-sdk-runtime\";\n",
    );
    if !errors.is_empty() {
        out.push_str("import { BonesError } from \"@brefwiz/api-bones-sdk-runtime\";\n");
    }
    for error in errors {
        let codes: Vec<String> = error
            .codes
            .iter()
            .map(|code| format!("\"{}\"", code.code))
            .collect();
        let _ = write!(
            out,
            "\n/** The codes `{}` carries. */\nexport type {}Code = {};\n",
            error.name,
            error.name,
            codes.join(" | ")
        );
        code_of_ts(&mut out, &error.name, &error.emitter, &codes);
        for code in error.codes.iter().filter(|code| !code.args.is_empty()) {
            args_ts(&mut out, &error.name, &error.emitter, code);
        }
    }
    out
}

/// The function that reads which code of `owner` an error carries; `codes` are
/// the quoted codes.
fn code_of_ts(out: &mut String, owner: &str, emitter: &str, codes: &[String]) {
    let mut chars = owner.chars();
    let lower = chars.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_ascii_lowercase(), chars.as_str())
    });
    let _ = write!(
        out,
        "\n/** The code of `{owner}` that `error` carries; `undefined` for another emitter or an undeclared code. */\nexport function {lower}CodeOf(error: unknown): {owner}Code | undefined {{\n  if (!(error instanceof BonesError) || error.emitter !== \"{emitter}\") return undefined;\n  const carried = error.code;\n  return ([{}] as const).find((code) => code === carried);\n}}\n",
        codes.join(", ")
    );
}

/// The type of the arguments of `code` and the function that reads them.
pub(crate) fn args_ts(out: &mut String, owner: &str, emitter: &str, code: &Code) {
    let name = code.args_type(owner);
    let _ = write!(
        out,
        "\n/** The arguments of `{}` of `{owner}`. */\nexport interface {name} {{\n",
        code.code
    );
    let mut reads = String::new();
    let mut fields = Vec::new();
    for (at, arg) in code.args.iter().enumerate() {
        let (ty, other) = match arg.kind {
            ErrorArgKind::String => ("string", format!("typeof a{at} !== \"string\"")),
            ErrorArgKind::Int64 => ("bigint", format!("typeof a{at} !== \"bigint\"")),
            ErrorArgKind::Double => ("number", format!("typeof a{at} !== \"number\"")),
            ErrorArgKind::Timestamp => ("Date", format!("!(a{at} instanceof Date)")),
        };
        let property = arg.property();
        let _ = writeln!(out, "  readonly {property}: {ty};");
        let _ = writeln!(
            reads,
            "  const a{at} = error.args[\"{}\"];\n  if ({other}) return undefined;",
            arg.name
        );
        fields.push(format!("{property}: a{at}"));
    }
    let _ = write!(
        out,
        "}}\n\n/** The arguments `error` carries as `{}`; `undefined` for another code or emitter, or an argument missing or of another kind. */\nexport function {}(error: unknown): {name} | undefined {{\n  if (!(error instanceof BonesError) || error.code !== \"{}\" || error.emitter !== \"{emitter}\") return undefined;\n{reads}  return {{ {} }};\n}}\n",
        code.code,
        lower_first(&name),
        code.code,
        fields.join(", ")
    );
}

/// The adapters from the wasm list class to `ListCall`. One list is one walk
/// of the Rust core: every member forwards to it, and the core decides what a
/// read gives or refuses. The adapters call `leave()` when their consumer
/// leaves a walk early or a page does not decode; they do not call it after
/// `HANDLE_BUSY`, whose pending read owns the walk.
const PAGES_TS: &str = r#"import type { JsSpanSink, ListCall, Page } from "@brefwiz/api-bones-sdk-runtime";

/** The wasm class of one list: one walk of the Rust core, each page delivered as its protobuf bytes. */
export interface ListWalk {
  next(): Promise<Uint8Array | undefined>;
  firstPage(): Promise<Uint8Array>;
  setPrefetch(pages: number): void;
  resumeAt(cursor: string): void;
  cancel(): void;
  leave(): void;
  span(): string | undefined;
}

/** What a client method supplies to build a `ListCall`. */
export interface ListSource<T> {
  readonly walk: ListWalk;
  /** The `prefetch` the caller named in the list options. */
  readonly prefetch: number | undefined;
  decodePage(delivered: Uint8Array): Page<T>;
  mapError(rejection: unknown): unknown;
  /** Resolves the walk's span to the live span. */
  readonly sink: JsSpanSink;
}

function pagesOf<T>(source: ListSource<T>): AsyncIterableIterator<Page<T>> {
  const { walk } = source;
  let over = false;
  const leave = (): void => {
    if (over) return;
    over = true;
    walk.leave();
  };
  const ended: IteratorResult<Page<T>, undefined> = { done: true, value: undefined };
  return {
    async next(): Promise<IteratorResult<Page<T>, undefined>> {
      if (over) return ended;
      let delivered: Uint8Array | undefined;
      try {
        delivered = await walk.next();
      } catch (rejection) {
        const error = source.mapError(rejection);
        // A busy refusal is about the overlapping call; the pending read still owns the walk.
        if ((error as { code?: unknown } | null)?.code !== "HANDLE_BUSY") over = true;
        throw error;
      }
      if (delivered === undefined) {
        over = true;
        return ended;
      }
      try {
        return { done: false, value: source.decodePage(delivered) };
      } catch (failure) {
        leave();
        throw failure;
      }
    },
    async return(): Promise<IteratorResult<Page<T>, undefined>> {
      leave();
      return ended;
    },
    [Symbol.asyncIterator]() {
      return this;
    },
  };
}

function itemsOf<T>(pages: AsyncIterableIterator<Page<T>>): AsyncIterableIterator<T> {
  let buffered: readonly T[] = [];
  let at = 0;
  return {
    async next(): Promise<IteratorResult<T, undefined>> {
      while (at >= buffered.length) {
        const step = await pages.next();
        if (step.done) return { done: true, value: undefined };
        buffered = step.value.items;
        at = 0;
      }
      return { done: false, value: buffered[at++] };
    },
    async return(): Promise<IteratorResult<T, undefined>> {
      buffered = [];
      at = 0;
      await pages.return?.();
      return { done: true, value: undefined };
    },
    [Symbol.asyncIterator]() {
      return this;
    },
  };
}

/** The `ListCall` over one walk of the Rust core. */
export function listCall<T>(source: ListSource<T>): ListCall<T> {
  const { walk } = source;
  if (source.prefetch !== undefined) walk.setPrefetch(source.prefetch);
  const call: ListCall<T> = {
    get span(): ListCall<T>["span"] {
      const traceparent = walk.span();
      return traceparent === undefined ? undefined : source.sink.lookup(traceparent);
    },
    pages: () => pagesOf(source),
    items: () => itemsOf(pagesOf(source)),
    async collectAll(): Promise<T[]> {
      const all: T[] = [];
      for await (const item of call.items()) all.push(item);
      return all;
    },
    async firstPage(): Promise<Page<T>> {
      let delivered: Uint8Array;
      try {
        delivered = await walk.firstPage();
      } catch (rejection) {
        throw source.mapError(rejection);
      }
      return source.decodePage(delivered);
    },
    withPrefetch(pages) {
      walk.setPrefetch(pages);
      return call;
    },
    resumeAt(cursor) {
      walk.resumeAt(cursor);
      return call;
    },
    cancel(): void {
      walk.cancel();
    },
  };
  return call;
}
"#;

fn pages_ts(license: &str) -> String {
    format!("{}{PAGES_TS}", header(license))
}

/// The directory of the lazy error-catalog chunks under [`SOURCE_DIR`].
const CATALOG_DIR: &str = "error-catalogs";

/// The emitter of the platform's own catalogs.
const BONES: &str = "bones";

/// One lazy chunk: the catalog file of one emitter in one non-English platform
/// locale, as committed.
struct Chunk {
    emitter: String,
    locale: String,
    json: String,
}

/// The emitters whose keys a catalog file holds: the text before `.errors.`
/// of each key.
fn emitters_of(locale: &str, json: &str) -> anyhow::Result<BTreeSet<String>> {
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(json)
        .with_context(|| format!("the `{locale}` error catalog is not a JSON object"))?;
    Ok(entries
        .keys()
        .filter_map(|key| key.split_once(".errors."))
        .map(|(emitter, _)| emitter)
        .filter(|emitter| !emitter.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The chunks of every emitter: `bones` first, then the service emitters in
/// name order, each locale by locale.
///
/// # Errors
///
/// A catalog that is not a JSON object, an emitter name that cannot be a
/// directory name, or an emitter that has no file for a non-English platform
/// locale. A kept locale is chunked from the emitter's file, or as an empty
/// catalog when only `bones` has it.
fn chunks_of(catalogs: &Catalogs) -> anyhow::Result<Vec<Chunk>> {
    let mut found: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (locale, json) in &catalogs.platform {
        if !api_bones_i18n::UI_LOCALES.contains(&locale.as_str()) {
            continue;
        }
        emitters_of(locale, json)?;
        found
            .entry(BONES.to_owned())
            .or_default()
            .insert(locale.clone(), json.clone());
    }
    for (locale, json) in &catalogs.service {
        if !api_bones_i18n::UI_LOCALES.contains(&locale.as_str()) {
            continue;
        }
        for emitter in emitters_of(locale, json)? {
            if emitter == BONES {
                continue;
            }
            ensure!(
                emitter
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
                "the emitter `{emitter}` of the `{locale}` error catalog cannot name a directory"
            );
            found
                .entry(emitter)
                .or_default()
                .insert(locale.clone(), json.clone());
        }
    }
    let mut chunks = Vec::new();
    let order = std::iter::once(BONES.to_owned())
        .chain(found.keys().filter(|emitter| *emitter != BONES).cloned());
    for emitter in order {
        let Some(files) = found.get(&emitter) else {
            continue;
        };
        for locale in api_bones_i18n::UI_LOCALES
            .iter()
            .filter(|locale| **locale != api_bones_i18n::DEFAULT_LOCALE)
        {
            let json = match files.get(*locale) {
                Some(json) => json.clone(),
                // A kept locale an emitter has no file for gets an empty chunk
                // beside the `bones` one: the emitter counts as loaded and its
                // keys render in English.
                None if api_bones_i18n::KEPT_LOCALES.contains(locale) => {
                    if emitter == BONES
                        || !found
                            .get(BONES)
                            .is_some_and(|bones| bones.contains_key(*locale))
                    {
                        continue;
                    }
                    "{}".to_owned()
                }
                None => bail!("the `{emitter}` error catalogs have no `{locale}` file"),
            };
            chunks.push(Chunk {
                emitter: emitter.clone(),
                locale: (*locale).to_owned(),
                json,
            });
        }
    }
    Ok(chunks)
}

/// One chunk: the catalog JSON as committed, as the one default export, so it
/// is pure data.
fn chunk_ts(package: &Package, chunk: &Chunk) -> anyhow::Result<String> {
    let mut out = header(&package.license);
    let _ = writeln!(out, "export default {};", json_string(&chunk.json)?);
    Ok(out)
}

/// The loader table: for each non-English UI locale with chunks, one dynamic
/// `import()` per chunk, in the order of `chunkEmitters`.
fn loaders_ts(package: &Package, chunks: &[Chunk]) -> anyhow::Result<String> {
    let mut emitters: Vec<&str> = Vec::new();
    let mut by_locale: BTreeMap<&str, Vec<&Chunk>> = BTreeMap::new();
    for chunk in chunks {
        if !emitters.contains(&chunk.emitter.as_str()) {
            emitters.push(&chunk.emitter);
        }
        by_locale.entry(&chunk.locale).or_default().push(chunk);
    }
    let names: Vec<String> = emitters
        .iter()
        .map(|emitter| json_string(emitter))
        .collect::<anyhow::Result<_>>()?;
    let mut out = header(&package.license);
    let _ = write!(
        out,
        "\n/** The emitter of each chunk, in the order of every locale's loaders. */\nexport const chunkEmitters: readonly string[] = [{}];\n\n/** The lazy catalog chunks of each non-English platform locale. */\nexport const loaders: Record<string, Array<() => Promise<{{ default: string }}>>> = {{",
        names.join(", ")
    );
    for (locale, row) in &by_locale {
        let _ = write!(out, "\n  {}: [", json_string(locale)?);
        for chunk in row {
            let _ = write!(
                out,
                "\n    () => import(\"./{}/{}.generated.js\"),",
                chunk.emitter, chunk.locale
            );
        }
        out.push_str("\n  ],");
    }
    out.push_str(if by_locale.is_empty() {
        "};\n"
    } else {
        "\n};\n"
    });
    Ok(out)
}

/// `formatError` and `loadErrorCatalog`, bound to the package's wasm module.
/// Rust negotiates the locale, walks the key chain and checks the arguments;
/// this module formats the patterns it answers and imports the lazy chunks. It
/// holds no locale rule, key chain or catalog text.
const CATALOGS_TS: &str = r#"import { FormatErrorOptionError, makeErrorFormatter } from "@brefwiz/api-bones-sdk-runtime";
import type { BonesError, FormatErrorOptions, FormattedError, Violation } from "@brefwiz/api-bones-sdk-runtime";
import { init, loaded } from "./init.js";
import { __api_bones_load_bones_catalog, negotiate_locale, register_catalog, resolve_error } from "./@GLUE@.js";

export { FormatErrorOptionError };
export type { FormatErrorOptions, FormattedError };

const render = makeErrorFormatter({
  resolve_error: (error, locale) => (loaded(), resolve_error)(error, locale),
});

/** The text of `error`, or of one of its violations, for a person, in `locale` (default time zone `UTC`). Throws `FormatErrorOptionError` for an unknown time zone, or rule `locale_not_loaded` for a platform locale whose catalog chunks are not loaded: `await loadErrorCatalog(locale)` first. */
export function formatError(error: BonesError | Violation, locale: string, options?: FormatErrorOptions): FormattedError {
  return render(error, locale, options);
}

const imports = new Map<string, Promise<void>>();

async function importChunks(tag: string): Promise<void> {
  loaded();
  const { chunkEmitters, loaders } = await import("./error-catalogs/loaders.generated.js");
  const chunks = await Promise.all((loaders[tag] ?? []).map((load) => load()));
  chunks.forEach((chunk, at) => {
    const emitter = chunkEmitters[at];
    if (emitter === "bones") __api_bones_load_bones_catalog(tag, chunk.default);
    else register_catalog(emitter, tag, chunk.default);
  });
}

/** Makes `locale` renderable: imports the catalog chunks of the platform locale it negotiates to and hands them to the wasm module. English needs no chunk. Concurrent calls for one locale share one import; a rejected import rejects the call and the next call retries. */
export async function loadErrorCatalog(locale: string): Promise<void> {
  await init();
  const tag = negotiate_locale(locale);
  if (tag === "en") return;
  let pending = imports.get(tag);
  if (pending === undefined) {
    pending = importChunks(tag);
    imports.set(tag, pending);
    pending.catch(() => imports.delete(tag));
  }
  return pending;
}
"#;

fn catalogs_ts(package: &Package, glue: &str) -> String {
    let module = CATALOGS_TS.replace("@GLUE@", glue);
    format!("{}{module}", header(&package.license))
}

/// `text` as a string literal of the emitted TypeScript.
fn json_string(text: &str) -> anyhow::Result<String> {
    Ok(serde_json::to_string(text)?)
}

/// The module that loads the wasm once and states its digest. `@GLUE@`,
/// `@CRATE@`, `@VERSION@`, `@SHA256@` and `@BOUNDARY@` are replaced.
///
/// The digest is the one `build-ts` stamped when it built the module. The
/// loader hashes the bytes it loads only when the run collects evidence, and
/// then refuses a module that is not the stamped one; otherwise the module is
/// handed to the engine as it is, so it streams. The digest check is
/// evidence-only: hashing needs the whole module in memory before it compiles,
/// so a run that collects no evidence keeps the streaming load.
///
/// The behavior is proven in `tests/internal-bdd/tests/features/sdk_wasm_integrity.feature`.
const INIT_TS: &str = r#"import { lazyOnce, wasmInput } from "@brefwiz/api-bones-sdk-runtime";
import initGlue from "./@GLUE@.js";

/** The `bones.sdk.v1` boundary version this wrapper speaks. */
export const WRAPPER_BOUNDARY = @BOUNDARY@;

/** The SHA-256 of the wasm module, stamped when the package was built. */
const WASM_SHA256 = "@SHA256@";

type Host = { process?: { env?: Record<string, string | undefined> } };

/** The directory the run collects evidence in, when it does. */
function evidenceDirectory(): string | undefined {
  return (globalThis as Host).process?.env?.BREFWIZ_SDK_EVIDENCE || undefined;
}

/** Checks the module against the stamp and appends its provenance line. */
async function recordProvenance(directory: string, bytes: Uint8Array<ArrayBuffer>): Promise<void> {
  const hash = await globalThis.crypto.subtle.digest("SHA-256", bytes);
  const wasmSha256 = Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, "0")).join("");
  if (wasmSha256 !== WASM_SHA256) {
    throw new Error(`the wasm module is ${wasmSha256}, not the stamped ${WASM_SHA256}`);
  }
  const specifier = "node:fs/promises";
  const fs = await import(specifier);
  const line = JSON.stringify({
    schema: "api-bones.sdk-provenance/v1",
    crate: "@CRATE@",
    version: "@VERSION@",
    wasmSha256,
  });
  await fs.mkdir(directory, { recursive: true });
  await fs.appendFile(`${directory}/sdk-provenance.jsonl`, `${line}\n`);
}

let ready = false;

/** Thrown by a function that needs the wasm module before `init()` has resolved. */
export class SdkNotInitializedError extends Error {
  constructor() {
    super("the wasm module is not loaded: await init() before calling this function");
    this.name = "SdkNotInitializedError";
  }
}

/** Refuses a call into the wasm module before `init()` has resolved. */
export function loaded(): void {
  if (!ready) {
    throw new SdkNotInitializedError();
  }
}

/** Loads the wasm module once; concurrent callers share the one load. */
export const init = lazyOnce(async (): Promise<void> => {
  const input = await wasmInput(new URL("./@GLUE@_bg.wasm", import.meta.url));
  const directory = evidenceDirectory();
  if (directory === undefined) {
    await initGlue({ module_or_path: input });
    ready = true;
    return;
  }
  const bytes = input instanceof URL ? new Uint8Array(await (await globalThis.fetch(input)).arrayBuffer()) : new Uint8Array(input);
  await recordProvenance(directory, bytes);
  await initGlue({ module_or_path: bytes });
  ready = true;
});

/** The wasm module this package loads: its stamped SHA-256, crate and version. */
export async function sdkBuildInfo(): Promise<{ wasmSha256: string; crate: string; version: string }> {
  await init();
  return { wasmSha256: WASM_SHA256, crate: "@CRATE@", version: "@VERSION@" };
}
"#;

fn init_ts(package: &Package, glue: &str) -> String {
    let mut out = header(&package.license);
    out.push_str(
        &INIT_TS
            .replace("@GLUE@", glue)
            .replace("@CRATE@", &package.crate_name)
            .replace("@VERSION@", WRAPPER_PLACEHOLDER_VERSION)
            .replace("@SHA256@", &package.wasm_sha256)
            .replace("@BOUNDARY@", &WRAPPER_BOUNDARY.to_string()),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrapper_common::testkit::{
        self, REGISTRY_RUNTIME_JSON, RUNTIME_JSON, TEST_REGISTRY, runtime_at, scratch,
    };

    fn package_for(private: bool) -> Package {
        Package {
            service: "svc".to_owned(),
            crate_name: "c".to_owned(),
            name: "@x/y".to_owned(),
            license: "MIT".to_owned(),
            private,
            runtime: format!(">={RUNTIME_FLOOR}"),
            registry: Some(TEST_REGISTRY.to_owned()),
            spec: SpecL2Methods::default(),
            listed: BTreeMap::new(),
            wasm_sha256: String::new(),
            catalogs: Catalogs::default(),
            host_sql: false,
            peers: BTreeMap::new(),
        }
    }

    #[test]
    fn a_sync_export_takes_its_one_optional_argument_in_the_options() {
        let contract = testkit::compile(
            "syntax = \"proto3\";\npackage t.v1;\n\
             message ForgetArgs { optional string org_id = 1; }\n",
        );
        let mut export = testkit::export_of(
            "forget",
            &["org_id"],
            testkit::message_wire("ForgetArgs"),
            Return::Unit,
        );
        export.sync = true;
        let calling = Calling {
            receiver: "this.#wasm",
            lead: "",
            wasm_name: "svc__Things__forget",
            owner: "",
            takes_env: false,
        };
        let method =
            method_ts(&contract, &mut Imports::default(), &export, calling).expect("a method");
        assert_eq!(method.signature, "  forget(opts?: ForgetOptions): void;\n");
        assert!(
            method.text.contains("{ orgId: opts?.orgId }"),
            "{}",
            method.text
        );
    }

    #[test]
    fn a_reserved_word_parameter_is_escaped_and_bound_to_its_wire_field() {
        let contract = testkit::compile(
            "syntax = \"proto3\";\npackage t.v1;\n\
             message JoinArgs { string class = 1; repeated string new = 2; \
             optional string default = 3; }\n",
        );
        let mut export = testkit::export_of(
            "join",
            &["class", "new", "default"],
            testkit::message_wire("JoinArgs"),
            Return::Unit,
        );
        export.sync = true;
        let calling = Calling {
            receiver: "this.#wasm",
            lead: "",
            wasm_name: "svc__Things__join",
            owner: "",
            takes_env: false,
        };
        let method =
            method_ts(&contract, &mut Imports::default(), &export, calling).expect("a method");
        assert!(
            method
                .signature
                .starts_with("  join(class_: string, new_: "),
            "{}",
            method.signature
        );
        assert!(
            method
                .text
                .contains("{ class: class_, new: [...new_], default: opts?.default }"),
            "{}",
            method.text
        );
    }

    #[test]
    fn a_reserved_word_object_or_host_parameter_is_escaped() {
        let contract = testkit::compile(
            "syntax = \"proto3\";\npackage t.v1;\nmessage JoinArgs { string id = 1; }\n",
        );
        let mut export = testkit::export_of(
            "join",
            &["id", "class"],
            testkit::message_wire("JoinArgs"),
            Return::Unit,
        );
        export.sync = true;
        let Input::Fields(params) = &mut export.input else {
            panic!("parameters one by one");
        };
        params[1].object = true;
        params[1].ty = "&View".to_owned();
        let calling = Calling {
            receiver: "this.#wasm",
            lead: "",
            wasm_name: "svc__Things__join",
            owner: "",
            takes_env: false,
        };
        let method =
            method_ts(&contract, &mut Imports::default(), &export, calling).expect("a method");
        assert_eq!(
            method.signature,
            "  join(id: string, class_: View): void;\n"
        );
        assert!(method.text.contains("handleOf(class_)"), "{}", method.text);

        let source = HOSTED
            .replace("claims: &dyn Claims", "new: &dyn Claims")
            .replace("live: bool", "default: bool");
        let proto = hosted_proto(&CLAIM_ARGS.replace("bool live", "bool default"));
        let client = generated(&source, &proto)
            .expect("generated")
            .remove("src/generated/client.ts")
            .expect("client");
        for wanted in [
            "claimIt(id: string, at: bigint, default_: boolean, tag: Uint8Array): boolean;",
            "take(new_: Claims, id: string): boolean",
            "this.#wasm.svc__Widgets__take(request, new_);",
        ] {
            assert!(client.contains(wanted), "{wanted}: {client}");
        }
    }

    #[test]
    fn an_opener_answers_the_peers_sdk_opened_on_its_credential() {
        let method = Method {
            text: "  async open(): Promise<Cred> {\n      return new Cred(bytes);\n  }\n"
                .to_owned(),
            options: None,
            signature: "  open(): Promise<Cred>;\n".to_owned(),
        };
        let method = opened(method, "Cred", "svcSdk", "SvcSdk");
        assert_eq!(method.signature, "  open(): Promise<SvcSdk>;\n");
        assert!(
            method
                .text
                .contains("return await svcSdk({ credential: c }, { baseUrl: c.baseUrl() });")
        );
    }

    fn no_openers() -> Model {
        Model::from_source("").expect("an empty crate")
    }

    fn read_manifest(package: &Package, runtime: &str) -> serde_json::Value {
        serde_json::from_str(&manifest(package, &no_openers(), "c", runtime)).expect("json")
    }

    #[test]
    fn each_entry_is_built_with_its_glue_declarations() {
        for root in ["", "test-only/"] {
            let script = copy_module_script(root, "c");
            assert!(
                script.starts_with(
                    "const fs=require('fs');for (const f of ['c.js','c.d.ts','c_bg.wasm']) "
                ),
                "{script}"
            );
        }
    }

    #[test]
    fn every_side_effect_the_manifest_lists_is_part_of_the_built_package() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let manifest: serde_json::Value =
            serde_json::from_str(&files["package.json"]).expect("json");
        let listed = manifest["sideEffects"].as_array().expect("a list");
        assert_eq!(listed.len(), 4);
        let build = manifest["scripts"]["build"].as_str().expect("a script");
        for path in listed.iter().map(|path| path.as_str().expect("a path")) {
            let built = path
                .strip_prefix("./dist/generated-l2/")
                .expect("under the compiled entry");
            let exists = match built {
                // wasm-bindgen writes the glue and its snippets beside the
                // sources; the build script copies both into `dist`.
                "c.js" => files["src/generated/init.ts"].contains("./c.js"),
                "snippets/**" => build.contains("dist/generated-l2/snippets"),
                "error-catalogs/*" => files
                    .keys()
                    .any(|file| file.starts_with("src/generated/error-catalogs/")),
                module => {
                    let source = module.replace(".js", ".ts");
                    files.contains_key(&format!("src/generated/{source}"))
                }
            };
            assert!(exists, "`{path}` names nothing the package holds");
        }
    }

    #[test]
    fn the_manifest_is_private_exactly_when_the_crate_does_not_publish() {
        for runtime in [">=0.2.0", "file:../rt"] {
            let private = read_manifest(&package_for(true), runtime);
            assert_eq!(private["private"], true, "{runtime}");
            assert!(private.get("publishConfig").is_none(), "{runtime}");
            let published = read_manifest(&package_for(false), runtime);
            assert!(published.get("private").is_none(), "{runtime}");
            assert_eq!(
                published["publishConfig"],
                serde_json::json!({ "registry": TEST_REGISTRY, "access": "public" }),
                "{runtime}"
            );
            assert_eq!(published["version"], WRAPPER_PLACEHOLDER_VERSION);
        }
    }

    #[test]
    fn access_is_public_only_for_osi_licenses() {
        for open in ["Apache-2.0", "MIT", "MIT OR Apache-2.0", "(MIT AND ISC)"] {
            assert_eq!(access(open), "public", "{open}");
        }
        for closed in [
            "Elastic-2.0",
            "LicenseRef-Proprietary",
            "MIT AND Elastic-2.0",
            "",
            "UNLICENSED",
        ] {
            assert_eq!(access(closed), "restricted", "{closed}");
        }
    }

    #[test]
    fn an_apache_package_publishes_public_with_dist_files() {
        let mut package = package_for(false);
        package.license = "Apache-2.0".to_owned();
        let document = read_manifest(&package, ">=0.2.0");
        assert_eq!(document["publishConfig"]["access"], "public");
        assert_eq!(document["files"], serde_json::json!(["dist"]));
    }

    /// The pre-script the manifest writes the version module with, spelled out.
    const VERSION_PRE_SCRIPT: &str = "node -e \"const fs=require('fs');const {version}=JSON.parse(fs.readFileSync('package.json','utf8'));fs.mkdirSync('src/generated',{recursive:true});fs.writeFileSync('src/generated/sdk-package-version.generated.ts','export const SDK_PACKAGE_VERSION: string = '+JSON.stringify(version)+';\\n')\"";

    /// The manifest the engine writes for `license` and `registry`, spelled out.
    fn expected_manifest(license: &str, access: &str) -> serde_json::Value {
        serde_json::json!({
            "name": "@x/y",
            "version": WRAPPER_PLACEHOLDER_VERSION,
            "license": license,
            "type": "module",
            "main": "./dist/generated-l2/index.js",
            "types": "./dist/generated-l2/index.d.ts",
            "exports": { ".": {
                "types": "./dist/generated-l2/index.d.ts",
                "import": "./dist/generated-l2/index.js",
                "require": "./dist/generated-l2/index.js"
            } },
            "files": ["dist"],
            "sideEffects": [
                "./dist/generated-l2/c.js",
                "./dist/generated-l2/init.js",
                "./dist/generated-l2/error-catalogs/*",
                "./dist/generated-l2/snippets/**"
            ],
            "scripts": {
                "prebuild": VERSION_PRE_SCRIPT,
                "pretest": VERSION_PRE_SCRIPT,
                "pretypecheck": VERSION_PRE_SCRIPT,
                "build": "tsc -p tsconfig.json && node -e \"const fs=require('fs');for (const f of ['c.js','c.d.ts','c_bg.wasm']) fs.copyFileSync('src/generated/'+f,'dist/generated-l2/'+f);const s='src/generated/snippets';if(fs.existsSync(s))fs.cpSync(s,'dist/generated-l2/snippets',{recursive:true})\""
            },
            "dependencies": {
                "@bufbuild/protobuf": PROTOBUF_ES_RANGE,
                "@opentelemetry/api": ">=1.9.0 <1.10.0"
            },
            "peerDependencies": { (RUNTIME_PACKAGE): ">=0.2.0" },
            "devDependencies": {
                "@bufbuild/buf": "^1.50.0",
                "@bufbuild/protoc-gen-es": "^2.16.0",
                "@types/node": "^22.20.1",
                "typescript": "^5.0.0"
            },
            "publishConfig": { "registry": TEST_REGISTRY, "access": access }
        })
    }

    #[test]
    fn an_apache_package_manifest_is_the_whole_public_document() {
        let mut package = package_for(false);
        package.license = "Apache-2.0".to_owned();
        assert_eq!(
            read_manifest(&package, ">=0.2.0"),
            expected_manifest("Apache-2.0", "public")
        );
    }

    #[test]
    fn an_elv2_or_proprietary_private_registry_manifest_is_the_whole_restricted_document() {
        for license in ["Elastic-2.0", "LicenseRef-Proprietary"] {
            let mut package = package_for(false);
            package.license = license.to_owned();
            assert_eq!(
                read_manifest(&package, ">=0.2.0"),
                expected_manifest(license, "restricted"),
                "{license}"
            );
        }
    }

    #[test]
    fn files_cover_every_top_level_directory_the_exports_reach() {
        let exports = serde_json::json!({
            ".": { "types": "./dist/a.d.ts", "import": "./dist/a.js" },
            "./x": ["./lib/x.js", "./dist/x.js"]
        });
        assert_eq!(published_files(&exports), ["dist", "lib"]);
    }

    #[test]
    fn an_in_tree_runtime_is_a_dev_link_behind_a_peer_range_at_the_floor() {
        let document = read_manifest(&package_for(false), "file:../rt");
        assert_eq!(
            document["peerDependencies"][RUNTIME_PACKAGE],
            format!(">={RUNTIME_FLOOR}")
        );
        assert_eq!(document["devDependencies"][RUNTIME_PACKAGE], "file:../rt");
        assert!(document["dependencies"].get(RUNTIME_PACKAGE).is_none());
    }

    #[test]
    fn a_released_runtime_is_the_peer_range_alone() {
        let document = read_manifest(&package_for(false), ">=0.2.0");
        assert_eq!(document["peerDependencies"][RUNTIME_PACKAGE], ">=0.2.0");
        assert!(document["devDependencies"].get(RUNTIME_PACKAGE).is_none());
        assert!(document["dependencies"].get(RUNTIME_PACKAGE).is_none());
    }

    #[test]
    fn a_runtime_package_next_to_the_spec_is_linked_relative_to_the_output() {
        let dir = scratch("link");
        runtime_at(&dir, RUNTIME_JSON);
        let out = dir.join("tests/l2/typescript");
        assert_eq!(
            runtime_dependency(&dir, &out).expect("dependency").0,
            "file:../../../api-bones-sdk-runtime-ts"
        );
        std::fs::create_dir_all(&out).expect("out");
        assert_eq!(
            runtime_dependency(&dir, &out).expect("dependency").0,
            "file:../../../api-bones-sdk-runtime-ts"
        );
        assert_eq!(
            runtime_dependency(&dir, &dir.join("sdk"))
                .expect("dependency")
                .0,
            "file:../api-bones-sdk-runtime-ts"
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_link_is_the_same_through_a_symlinked_output() {
        let dir = scratch("symlink");
        runtime_at(&dir, RUNTIME_JSON);
        std::fs::create_dir_all(dir.join("real/deep")).expect("real");
        std::os::unix::fs::symlink(dir.join("real/deep"), dir.join("alias")).expect("symlink");
        let through_alias = runtime_dependency(&dir, &dir.join("alias"))
            .expect("dependency")
            .0;
        assert_eq!(
            through_alias,
            runtime_dependency(&dir, &dir.join("real/deep"))
                .expect("dependency")
                .0
        );
        assert_eq!(through_alias, "file:../../api-bones-sdk-runtime-ts");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_runtime_registry_is_read_from_its_publish_config() {
        let dir = scratch("registry");
        runtime_at(&dir, REGISTRY_RUNTIME_JSON);
        assert_eq!(
            runtime_dependency(&dir, &dir.join("out"))
                .expect("dependency")
                .1,
            Some(TEST_REGISTRY.to_owned())
        );
        runtime_at(&dir, RUNTIME_JSON);
        assert_eq!(
            runtime_dependency(&dir, &dir.join("out"))
                .expect("dependency")
                .1,
            None
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_missing_or_foreign_runtime_package_falls_back_to_the_floor() {
        let floor = format!(">={RUNTIME_FLOOR}");
        let dir = scratch("floor");
        assert_eq!(
            runtime_dependency(&dir, &dir.join("out")).expect("floor").0,
            floor
        );
        runtime_at(&dir, "{\"name\":\"@other/runtime\"}");
        assert_eq!(
            runtime_dependency(&dir, &dir.join("out")).expect("floor").0,
            floor
        );
        runtime_at(&dir, "not json");
        assert_eq!(
            runtime_dependency(&dir, &dir.join("out")).expect("floor").0,
            floor
        );
        runtime_at(&dir, "{}");
        assert_eq!(
            runtime_dependency(&dir, &dir.join("out")).expect("floor").0,
            floor
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_floor_contract_lane_pins_the_runtime_at_the_floor() {
        let manifest =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/typescript-floor/package.json");
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(manifest).expect("the floor lane manifest"),
        )
        .expect("json");
        assert_eq!(
            manifest["devDependencies"][RUNTIME_PACKAGE], RUNTIME_FLOOR,
            "the floor lane installs the runtime at exactly the floor"
        );
    }

    #[test]
    fn the_floor_is_a_single_minimum_the_connect_package_peers_on() {
        let parts: Vec<&str> = RUNTIME_FLOOR.split('.').collect();
        assert_eq!(parts.len(), 3, "{RUNTIME_FLOOR}");
        assert!(
            parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
            "{RUNTIME_FLOOR}"
        );
        let peer =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../api-bones-connect-ts/package.json");
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(peer).expect("the connect manifest"))
                .expect("json");
        assert_eq!(
            manifest["peerDependencies"][RUNTIME_PACKAGE],
            format!(">={RUNTIME_FLOOR}")
        );
    }

    #[test]
    fn the_runtime_publishes_every_proto_a_wrapper_imports_from_it() {
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../api-bones-sdk-runtime-ts");
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(runtime.join("package.json")).expect("the runtime manifest"),
        )
        .expect("json");
        let generated = std::fs::read_to_string(runtime.join("buf.gen.yaml")).expect("template");
        for proto in RUNTIME_PROTOS {
            let stem = proto.strip_suffix(".proto").expect("a proto file");
            let specifier = proto_specifier(proto, "./");
            assert_eq!(specifier, format!("{RUNTIME_PACKAGE}/{stem}_pb.js"));
            assert_eq!(
                manifest["exports"][format!("./{stem}_pb.js")],
                serde_json::json!({
                    "types": format!("./dist/generated/{stem}_pb.d.ts"),
                    "default": format!("./dist/generated/{stem}_pb.js")
                })
            );
            assert!(generated.contains(&format!("/proto/{proto}\n")), "{proto}");
        }
        assert_eq!(
            proto_specifier("bones/v1/delegation.proto", "./"),
            "./proto/bones/v1/delegation_pb.js"
        );
    }

    #[test]
    fn a_relative_path_climbs_out_of_the_origin_then_descends() {
        let path = |from, to| relative(Path::new(from), Path::new(to));
        assert_eq!(path("/a/b/c", "/a/d"), Path::new("../../d"));
        assert_eq!(path("/a", "/a/b/c"), Path::new("b/c"));
        assert_eq!(path("/a/b", "/a/b"), Path::new(""));
    }

    #[test]
    fn a_path_resolves_through_its_longest_existing_ancestor() {
        let dir = scratch("resolved").canonicalize().expect("canonical");
        assert_eq!(resolved(&dir).expect("existing"), dir);
        assert_eq!(
            resolved(&dir.join("x/y")).expect("missing tail"),
            dir.join("x/y")
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_package_exports_one_entry_with_its_types_and_depends_on_protobuf_es() {
        let document = read_manifest(&package_for(false), ">=0.2.0");
        assert_eq!(
            document["exports"],
            serde_json::json!({
                ".": {
                    "types": "./dist/generated-l2/index.d.ts",
                    "import": "./dist/generated-l2/index.js",
                    "require": "./dist/generated-l2/index.js"
                }
            })
        );
        assert_eq!(
            document["dependencies"]["@bufbuild/protobuf"],
            PROTOBUF_ES_RANGE
        );
    }

    #[test]
    fn the_compiler_reads_the_protobuf_es_output_next_to_the_generated_sources() {
        assert!(tsconfig(false).contains("\"include\": [\"src/generated/**/*.ts\"]"));
    }

    const PROTO: &str = r#"syntax = "proto3";
package t.v1;
import "google/protobuf/duration.proto";
import "google/protobuf/empty.proto";
import "google/protobuf/timestamp.proto";
import "google/protobuf/wrappers.proto";
enum Color { COLOR_UNSPECIFIED = 0; COLOR_RED = 1; }
message Widget { string id = 1; }
message Number { uint32 value = 1; }
message Tick { int64 at = 1; }
message GetWidgetArgs { string id = 1; optional string label = 2; }
message FindArgs {
  repeated string tags = 1;
  map<string, int64> counts = 2;
  Color color = 3;
  google.protobuf.Timestamp since = 4;
}
message ListNumbersArgs { uint32 limit = 1; optional uint32 page_size = 2; }
message WatchArgs { string from = 1; }
message ChunksArgs { string key = 1; }
message CountArgs { string key = 1; }
message NoFields {}
message SignalArgs { string signal = 1; }
message LabelArgs { string kind = 1; optional string suffix = 2; }
message WrongArgs { string other = 1; }
message WidgetsOptions { string tenant = 1; optional int64 retries = 2; }
message OtherOptions { string tenant = 1; }
message MismatchOptions { int64 tenant = 1; }
message BaseOptions { string base_url = 1; }
message TrustOptions { string tenant = 1; bytes ca_pem = 2; }
message BoundsArgs { uint32 low = 1; uint32 high = 2; }
message ShoutArgs { string kind = 1; }
"#;

    const WIDGETS: &str = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl Widgets {
    #[export]
    pub async fn get_widget(&self, id: String, label: Option<String>) -> Result<generated::t::v1::Widget, Error> { body() }
    #[export]
    pub async fn find(&self, tags: Vec<String>, counts: HashMap<String, i64>, color: Color, since: SystemTime) -> Result<(), Error> { body() }
    #[export]
    pub async fn ping(&self) -> Result<(), Error> { body() }
    #[export]
    pub fn list_numbers(&self, limit: u32, page_size: Option<u32>) -> ListCall<generated::t::v1::Number> { body() }
    #[export]
    pub async fn watch(&self, from: String) -> Stream<generated::t::v1::Tick> { body() }
    #[export]
    pub fn chunks(&self, key: String) -> Batch<generated::t::v1::Widget> { body() }
    #[export(sync)]
    pub fn label(&self, kind: &str, suffix: Option<String>) -> String { body() }
    #[export(sync)]
    pub fn count(&self, key: String) -> Result<i64, Error> { body() }
}
"#;

    fn model_of(source: &str) -> Model {
        Model::from_source(source).expect("a model")
    }

    #[test]
    fn an_enum_whose_name_union_is_another_signature_type_is_refused() {
        let message = refused(
            "#[client(surface = \"s\", proto = generated::t::v1)] impl Widgets { \
             #[export] pub async fn read(&self, foo: Foo) -> Result<generated::t::v1::FooName, Error> { body() } }",
            "syntax = \"proto3\";\npackage t.v1;\n\
             enum Foo { FOO_UNSPECIFIED = 0; }\n\
             message FooName { string id = 1; }\n\
             message ReadArgs { Foo foo = 1; }\n",
        );
        assert!(
            message.contains("the enum lookups would be named FooName"),
            "{message}"
        );
    }

    fn spec_of(model: &Model) -> SpecL2Methods {
        let mut spec = SpecL2Methods::default();
        spec.surfaces.insert("s".to_owned());
        spec.surfaces.insert("t".to_owned());
        let on_s = spec.endpoints.entry("s".to_owned()).or_default();
        for export in model
            .clients
            .iter()
            .flat_map(|c| &c.exports)
            .filter(|export| !export.local)
        {
            on_s.insert(
                format!("t.v1.W/{}", export.method),
                vec![export.method.clone()],
            );
        }
        spec
    }

    fn generated(source: &str, proto: &str) -> anyhow::Result<BTreeMap<String, String>> {
        let model = model_of(source);
        let mut package = package_for(false);
        package.spec = spec_of(&model);
        package.wasm_sha256 = "ab".repeat(32);
        let contract = testkit::compile(proto);
        generate(&model, &package, &contract).map(|files| files.into_iter().collect())
    }

    fn client() -> String {
        generated(WIDGETS, PROTO)
            .expect("generated")
            .remove("src/generated/client.ts")
            .expect("client.ts")
    }

    fn refused(source: &str, proto: &str) -> String {
        format!("{:#}", generated(source, proto).expect_err("refused"))
    }

    /// The widgets with a sync export behind the feature `seed`, which no
    /// endpoint entry names.
    fn gated_widgets() -> (Model, Package) {
        let open = WIDGETS
            .trim_end()
            .strip_suffix('}')
            .expect("the closing brace of the impl");
        let model = model_of(&format!(
            "{open}    #[cfg(feature = \"seed\")]\n    #[export(sync, test_only)]\n    pub fn seed_state(&self) -> u32 {{ body() }}\n}}\n"
        ));
        let mut package = package_for(false);
        package.spec = spec_of(&model);
        for entries in package.spec.endpoints.values_mut() {
            entries.retain(|name, _| !name.ends_with("/seed_state"));
        }
        package.wasm_sha256 = "ab".repeat(32);
        (model, package)
    }

    #[test]
    fn a_gated_export_is_written_to_the_test_only_entry_alone() {
        let (model, package) = gated_widgets();
        let contract = testkit::compile(PROTO);
        let published = generate(&model, &package, &contract).expect("published");
        for (path, text) in &published {
            assert!(!text.contains("seed_state"), "{path}");
            assert!(!text.contains("seedState"), "{path}");
            assert!(!text.contains(TEST_ONLY_DIR), "{path}");
        }
        let test_only = generate_test_only(&model, &package, &contract).expect("test only");
        assert!(
            test_only
                .iter()
                .any(|(path, text)| path == "src/generated/client.ts"
                    && text.contains("__seed_state"))
        );
        assert!(
            test_only
                .iter()
                .all(|(path, _)| path == "tsconfig.json" || path.starts_with("src/"))
        );
    }

    #[test]
    fn a_published_artefact_that_names_a_gated_export_is_refused() {
        const LEAKED: &str = include_str!("../tests/fixtures/release-leak/leaked_glue.d.ts");
        let model = model_of(
            "#[client(surface = \"s\")] impl Widgets { #[cfg(feature = \"seed\")] #[export(sync, test_only)] pub fn seed_state(&self) -> u32 { body() } }",
        );
        let refused = refuse_leak(&model, "acme", [("glue.d.ts", LEAKED)])
            .expect_err("leaked")
            .to_string();
        assert!(refused.contains("`glue.d.ts`"), "{refused}");
        assert!(refused.contains("`acme__Widgets__seed_state`"), "{refused}");
        assert!(refused.contains("`seed`"), "{refused}");
        let longer = LEAKED.replace("__seed_state", "__seed_state_of");
        refuse_leak(&model, "acme", [("glue.d.ts", longer.as_str())]).expect("another name");
    }

    #[test]
    fn required_parameters_are_positional_and_optional_fields_ride_the_trailing_options() {
        let client = client();
        assert!(
            client.contains(
                "  async getWidget(id: string, opts?: GetWidgetOptions): Promise<Widget> {"
            )
        );
        assert!(client.contains(
            "export type GetWidgetOptions = CallOptions & {\n  readonly label?: string;\n};"
        ));
        assert!(client.contains(
            "toBinary(GetWidgetArgsSchema, create(GetWidgetArgsSchema, { id, label: opts?.label }))"
        ));
        assert!(client.contains("return fromBinary(WidgetSchema, bytes);"));
    }

    #[test]
    fn a_call_is_built_from_the_args_message_and_the_call_context() {
        let client = client();
        assert!(client.contains("const ctx = callCtx(opts?.signal);"));
        assert!(client.contains(
            "await this.#wasm.svc__Widgets__get_widget(request, ctx.traceparent, ctx.tracestate, ctx.baggage, ctx.signal)"
        ));
        assert!(client.contains("throw mapError(rejection);"));
    }

    #[test]
    fn field_types_follow_the_proto_kinds() {
        let client = client();
        assert!(client.contains(
            "async find(tags: readonly (string)[], counts: Readonly<Record<string, bigint>>, color: Color, since: MessageInitShape<typeof TimestampSchema>, opts?: CallOptions): Promise<void> {"
        ));
        assert!(client.contains("create(FindArgsSchema, { tags: [...tags], counts,"));
        assert!(client.contains("type Color"));
        assert!(client.contains("type Widget"));
        assert!(client.contains("WidgetSchema"));
        assert!(client.contains("from \"@bufbuild/protobuf/wkt\";"));
        assert!(client.contains("from \"./proto/t/v1/t_pb.js\";"));
    }

    #[test]
    fn a_unit_result_awaits_and_a_zero_parameter_export_builds_the_empty_message() {
        let client = client();
        assert!(client.contains("async ping(opts?: CallOptions): Promise<void> {"));
        assert!(client.contains("toBinary(EmptySchema, create(EmptySchema))"));
        assert!(client.contains(
            "      await this.#wasm.svc__Widgets__ping(request, ctx.traceparent, ctx.tracestate, ctx.baggage, ctx.signal);"
        ));
    }

    #[test]
    fn a_list_takes_the_list_options_and_reads_its_page_size_there() {
        let client = client();
        assert!(
            client.contains(
                "  listNumbers(limit: number, opts?: ListOptions): ListCall<t_v1_Number> {"
            )
        );
        assert!(
            client.contains("create(ListNumbersArgsSchema, { limit, pageSize: opts?.pageSize })")
        );
        assert!(client.contains(
            "walk: this.#wasm.svc__Widgets__list_numbers(request, ctx.traceparent, ctx.tracestate, ctx.baggage, ctx.signal),\n      prefetch: opts?.prefetch,\n      decodePage: "
        ));
        assert!(
            client.contains("decodePage: (delivered) => decodePage(delivered, t_v1_NumberSchema),")
        );
        assert!(client.contains("import { listCall } from \"./pages.js\";"));
        assert!(!client.contains("GetNumbersOptions"));
        assert!(!client.contains("ListNumbersOptions"));
    }

    #[test]
    fn the_list_adapter_cancels_only_when_asked_and_leaves_through_the_core() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let pages = &files["src/generated/pages.ts"];
        assert!(
            pages.contains("if (source.prefetch !== undefined) walk.setPrefetch(source.prefetch);")
        );
        assert!(!pages.contains("signal?.aborted"));
        assert_eq!(pages.matches("walk.leave()").count(), 1);
        assert_eq!(pages.matches("walk.cancel()").count(), 1);
        assert!(pages.contains("cancel(): void {\n      walk.cancel();\n    },"));
        assert!(!pages.contains("addEventListener"));
    }

    #[test]
    fn a_message_named_like_a_global_is_imported_under_its_package_name() {
        let client = client();
        assert!(client.contains("type Number as t_v1_Number"));
        assert!(client.contains("NumberSchema as t_v1_NumberSchema"));
    }

    #[test]
    fn a_stream_decodes_each_item_and_a_batch_each_chunk() {
        let client = client();
        assert!(client.contains("watch(from: string, opts?: CallOptions): AsyncIterable<Tick> {"));
        assert!(client.contains("(bytes) => fromBinary(TickSchema, bytes),"));
        assert!(client.contains(
            "chunks(key: string, opts?: CallOptions): AsyncIterable<BatchItem<Widget>[]> {"
        ));
        assert!(client.contains("(bytes) => decodeBatchChunk(bytes, WidgetSchema),"));
    }

    #[test]
    fn a_sync_export_has_no_call_context_and_takes_options_only_for_optional_fields() {
        let client = client();
        assert!(client.contains("  label(kind: string, opts?: LabelOptions): string {"));
        assert!(client.contains("const bytes = this.#wasm.svc__Widgets__label(request);"));
        assert!(client.contains("return fromBinary(StringValueSchema, bytes).value;"));
        assert!(client.contains("  count(key: string): bigint {"));
        assert!(client.contains("return fromBinary(Int64ValueSchema, bytes).value;"));
    }

    #[test]
    fn a_message_sharing_an_exported_objects_name_is_refused() {
        let mut imports = Imports {
            classes: BTreeSet::from(["Widget".to_owned()]),
            ..Imports::default()
        };
        imports.add("t.v1.Gadget", "t.v1", "t/v1/t.proto", true, true);
        imports.unambiguous().expect("no shared name");
        let alias = imports.add("t.v1.Widget", "t.v1", "t/v1/t.proto", true, true);
        assert_eq!(alias, "Widget");
        let refusal = imports
            .unambiguous()
            .expect_err("a shared name")
            .to_string();
        assert!(
            refusal.contains("`t.v1.Widget` and the exported object `Widget`"),
            "{refusal}"
        );
    }

    #[test]
    fn a_js_name_is_the_member_name_and_a_free_reserved_word_is_refused() {
        let files = objects_with(
            "#[export(sync, js_name = \"default\")] pub fn default_label(&self) -> String { body() }",
        )
        .expect("generated");
        assert!(
            files["api-surface.d.ts"].contains("  default("),
            "{}",
            files["api-surface.d.ts"]
        );
        let refused = generated(
            "#[client(surface = \"s\")] impl Widgets { #[export(sync, js_name = \"default\")] pub fn size() -> u32 { body() } }",
            PROTO,
        )
        .expect_err("refused");
        assert!(
            format!("{refused:#}").contains("reserved word"),
            "{refused:#}"
        );
    }

    fn objects_source() -> String {
        testkit::objects_source(
            "    #[export(sync)]\n    pub fn live_views(&self) -> u32 { body() }\n",
            "    #[export(sync)]\n    pub fn kind_is(&self, kind: String) -> bool { body() }\n    #[export]\n    pub async fn reload(&self) -> Result<WidgetView, Error> { body() }\n",
        )
    }

    fn objects(file: &str) -> String {
        let proto = format!(
            "{PROTO}\nmessage OpenViewArgs {{ string id = 1; }}\nmessage KindIsArgs {{ string kind = 1; }}\n"
        );
        generated(&objects_source(), &proto)
            .expect("generated")
            .remove(file)
            .expect(file)
    }

    #[test]
    fn an_export_returning_an_object_wraps_the_handle_the_core_answered() {
        let client = objects("src/generated/client.ts");
        assert!(
            client.contains(
                "  async openView(id: string, opts?: CallOptions): Promise<WidgetView> {"
            )
        );
        assert!(client.contains(
            "const bytes = await this.#wasm.svc__Widgets__open_view(request, ctx.traceparent, ctx.tracestate, ctx.baggage, ctx.signal);\n      return new WidgetView(bytes);"
        ));
        assert!(client.contains("  label(): Label {"));
        assert!(client.contains(
            "const bytes = (loaded(), svc__WidgetView).svc__WidgetView__label(handleOf(this), request);\n      return new Label(bytes);"
        ));
        assert!(client.contains("import { init, loaded, WRAPPER_BOUNDARY } from \"./init.js\";"));
    }

    #[test]
    fn a_static_of_an_object_is_a_static_of_its_class() {
        let files = objects_with(
            "    #[export(sync, js_name = \"default\")]\n    pub fn standard() -> Self { body() }\n    #[export(sync)]\n    pub fn refreshed(&self) -> Self { body() }\n",
        )
        .expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(
            client.contains("  static default(): WidgetView {"),
            "{client}"
        );
        assert!(
            client.contains("(loaded(), svc__WidgetView).svc__WidgetView__standard(request)"),
            "{client}"
        );
        assert!(client.contains("  refreshed(): WidgetView {"), "{client}");
        assert!(
            client.contains(
                "(loaded(), svc__WidgetView).svc__WidgetView__refreshed(handleOf(this), request)"
            ),
            "{client}"
        );
        assert!(!client.contains("export function default"), "{client}");
    }

    const OPENED: &str = r#"
#[client(surface = "s", proto = generated::t::v1, shared)]
impl Sessions {
    #[export(sync)]
    pub fn count(&self, key: String) -> Result<i64, Error> { body() }
}
#[client(surface = "s", proto = generated::t::v1)]
impl Grants {
    #[export(sync)]
    pub fn label(&self, kind: &str, suffix: Option<String>) -> String { body() }
    #[export(sync, constructor, ffi = false)]
    pub fn over_sessions(sessions: &Sessions) -> Self { body() }
}
"#;

    fn built_over(file: &str) -> String {
        generated(OPENED, PROTO)
            .expect("generated")
            .remove(file)
            .expect(file)
    }

    /// The text of the class `name` of `client.ts`: up to the next top-level
    /// declaration.
    fn class_text<'a>(client: &'a str, name: &str) -> &'a str {
        let start = client
            .find(&format!("export class {name} {{"))
            .expect("the class");
        let rest = &client[start + 1..];
        let end = rest
            .find("\nexport ")
            .map_or(client.len(), |at| start + 1 + at);
        &client[start..end]
    }

    #[test]
    fn a_constructor_is_a_static_that_opens_over_the_share_of_its_argument() {
        let client = built_over("src/generated/client.ts");
        assert!(
            client.contains("  static overSessions(sessions: Sessions): Grants {"),
            "{client}"
        );
        assert!(
            client.contains(
                "    try {\n      return new Grants((loaded(), svc__Grants).svc__Grants__over_sessions(shareOf(sessions)));\n    } catch (rejection) {\n      throw mapError(rejection);\n    }"
            ),
            "{client}"
        );
        let surface = built_over("api-surface.d.ts");
        assert!(
            surface.contains("  static overSessions(sessions: Sessions): Grants;\n"),
            "{surface}"
        );
        assert!(!surface.contains("__api_bones_sdk_share"), "{surface}");
        assert!(!surface.contains("WASM_OF"), "{surface}");
    }

    #[test]
    fn the_share_table_is_private_and_written_only_by_a_shared_class() {
        let client = built_over("src/generated/client.ts");
        assert_eq!(client.matches("const WASM_OF = ").count(), 1, "{client}");
        assert!(
            client.contains("const WASM_OF = /*#__PURE__*/ new WeakMap<object, unknown>();"),
            "{client}"
        );
        assert!(
            !client.contains("Symbol.for(\"@brefwiz/api-bones-sdk/wasm"),
            "{client}"
        );
        assert_eq!(client.matches("WASM_OF.set(").count(), 1, "{client}");
        assert!(
            class_text(&client, "Sessions")
                .contains("    this.#wasm = wasm;\n    WASM_OF.set(this, wasm);\n"),
            "{client}"
        );
        assert!(
            !class_text(&client, "Grants").contains("WASM_OF"),
            "{client}"
        );
        assert!(
            client.contains(
                "function shareOf(arg: object): Uint8Array {\n  const wasm = WASM_OF.get(arg) as { __api_bones_sdk_share(): Uint8Array } | undefined;\n  if (wasm === undefined) {"
            ),
            "{client}"
        );
    }

    #[test]
    fn an_argument_with_no_share_entry_raises_handle_foreign_before_any_wasm_call() {
        let client = built_over("src/generated/client.ts");
        let share = &client[client.find("function shareOf(").expect("shareOf")..];
        let share = &share[..share.find("\n}\n").expect("end of shareOf")];
        let lookup = share.find("WASM_OF.get(arg)").expect("the lookup");
        let missing = share
            .find("if (wasm === undefined) {")
            .expect("the missing entry");
        let refusal = share
            .find("throw new BonesError({ code: \"HANDLE_FOREIGN\"")
            .expect("the refusal");
        let call = share
            .find("wasm.__api_bones_sdk_share()")
            .expect("the share call");
        assert!(
            lookup < missing && missing < refusal && refusal < call,
            "{share}"
        );
        assert!(!share.contains("new Uint8Array(0)"), "{share}");
        assert!(
            share.contains(
                "emitter: \"bones\", platform: \"CONFLICT\", connectCode: \"failed_precondition\""
            ),
            "{share}"
        );
        assert!(
            client.contains("import { BonesError } from \"@brefwiz/api-bones-sdk-runtime\";\n"),
            "{client}"
        );
        // The refusal of the table is raised inside the static's try, so it
        // passes through `mapError` like the rejection of the core.
        assert!(
            client.contains("    try {\n      return new Grants((loaded(), svc__Grants).svc__Grants__over_sessions(shareOf(sessions)));\n    } catch (rejection) {\n      throw mapError(rejection);"),
            "{client}"
        );
    }

    #[test]
    fn the_rejection_of_the_core_for_a_released_or_foreign_handle_goes_through_map_error() {
        // The core rejects a released or empty handle (`HANDLE_RELEASED`) and a
        // handle of another module instance (`HANDLE_FOREIGN`) with
        // `CallError` bytes; `mapError` is `mapCallError`, which revives those
        // bytes into a `BonesError` and gives anything else back unchanged.
        let client = built_over("src/generated/client.ts");
        assert!(
            client.contains("function mapError(rejection: unknown): unknown {\n  return mapCallError(rejection);\n}"),
            "{client}"
        );
        let target = class_text(&client, "Grants");
        let opening = &target[target.find("static overSessions").expect("the static")..];
        let attempt = opening.find("try {").expect("try");
        let share = opening.find("shareOf(sessions)").expect("share");
        let caught = opening
            .find("catch (rejection) {\n      throw mapError(rejection);")
            .expect("catch");
        assert!(attempt < share && share < caught, "{opening}");
    }

    #[test]
    fn the_argument_class_never_names_the_target_and_the_target_names_it_as_a_type() {
        let client = built_over("src/generated/client.ts");
        let argument = class_text(&client, "Sessions");
        assert!(!argument.contains("Grants"), "{argument}");
        assert!(!argument.contains("overSessions"), "{argument}");
        let target = class_text(&client, "Grants");
        let named: Vec<&str> = target
            .lines()
            .filter(|line| line.contains("Sessions") && !line.trim_start().starts_with("/**"))
            .collect();
        assert_eq!(
            named,
            ["  static overSessions(sessions: Sessions): Grants {"],
            "{target}"
        );
        assert!(!target.contains("svc__Sessions"), "{target}");
    }

    #[test]
    fn a_package_with_no_constructor_has_no_share_table() {
        let client = client();
        for absent in ["WASM_OF", "shareOf", "__api_bones_sdk_share"] {
            assert!(!client.contains(absent), "{absent}");
        }
    }

    #[test]
    fn the_constructor_is_a_sync_method_of_the_document() {
        let document = built_over("l2-methods.json");
        assert!(
            document.contains("\"export\": \"svc__Grants__over_sessions\""),
            "{document}"
        );
        assert!(
            document.contains("\"typescript\": \"overSessions\""),
            "{document}"
        );
        assert!(!document.contains("__api_bones_sdk_share"), "{document}");
    }

    #[test]
    fn the_names_of_the_share_table_are_not_free_for_a_static_function() {
        for taken in ["WASM_OF", "shareOf"] {
            assert!(TAKEN.contains(&taken), "{taken}");
        }
    }

    fn objects_with(methods: &str) -> anyhow::Result<BTreeMap<String, String>> {
        let source = testkit::objects_source(
            "    #[export(sync)]\n    pub fn live_views(&self) -> u32 { body() }\n",
            &format!(
                "    #[export]\n    pub async fn reload(&self) -> Result<WidgetView, Error> {{ body() }}\n{methods}"
            ),
        );
        let proto = format!("{PROTO}\nmessage OpenViewArgs {{ string id = 1; }}\n");
        generated(&source, &proto)
    }

    #[test]
    fn a_stream_of_an_object_passes_the_objects_handle_when_it_opens_and_keeps_the_object() {
        let client = objects_with(
            "    #[export]\n    pub async fn watch(&self) -> Stream<generated::t::v1::Tick> { body() }\n",
        )
        .expect("generated")
        .remove("src/generated/client.ts")
        .expect("client");
        assert!(
            client.contains("  watch(opts?: CallOptions): AsyncIterable<Tick> {"),
            "{client}"
        );
        assert!(
            client.contains(
                "() => (loaded(), svc__WidgetView).svc__WidgetView__watch(handleOf(this), request,"
            ),
            "{client}"
        );
    }

    #[test]
    fn a_list_that_takes_an_object_is_refused() {
        let error = objects_with(
            "    #[export]\n    pub fn parts(&self, other: &WidgetView) -> ListCall<generated::t::v1::Number> { body() }\n",
        )
        .expect_err("refused");
        assert!(
            format!("{error:#}").contains("only a message, a scalar, an object or a stream"),
            "{error:#}"
        );
    }

    #[test]
    fn an_object_method_passes_its_own_handle_first_and_an_object_argument_after_the_request() {
        let client = objects("src/generated/client.ts");
        assert!(client.contains("  sameWidget(a: WidgetView, b: WidgetView): boolean {"));
        assert!(
            client.contains(
                "this.#wasm.svc__Widgets__same_widget(request, handleOf(a), handleOf(b))"
            )
        );
        assert!(client.contains("toBinary(EmptySchema, create(EmptySchema))"));
        assert!(client.contains("  kindIs(kind: string): boolean {"));
        assert!(client.contains(
            "(loaded(), svc__WidgetView).svc__WidgetView__kind_is(handleOf(this), request)"
        ));
        assert!(client.contains(
            "await (loaded(), svc__WidgetView).svc__WidgetView__reload(handleOf(this), request, ctx.traceparent, ctx.tracestate, ctx.baggage, ctx.signal)"
        ));
        assert!(client.contains("  async reload(opts?: CallOptions): Promise<WidgetView> {"));
    }

    #[test]
    fn only_a_credential_object_answers_the_runtime_s_credential_ask() {
        let source = objects_source().replacen(
            "#[client(object)]\npub struct WidgetView",
            "#[client(object, credential)]\npub struct WidgetView",
            1,
        );
        let proto = format!(
            "{PROTO}\nmessage OpenViewArgs {{ string id = 1; }}\nmessage KindIsArgs {{ string kind = 1; }}\n"
        );
        let mut files = generated(&source, &proto).expect("generated");
        for file in ["src/generated/client.ts", "api-surface.d.ts"] {
            let text = files.remove(file).expect(file);
            assert!(text.contains(CREDENTIAL_IMPORT), "{text}");
            assert_eq!(text.matches(CREDENTIAL_KEY).count(), 1, "{text}");
            assert!(!objects(file).contains("credentialAnswer"), "{file}");
        }
        let client = generated(&source, &proto)
            .expect("generated")
            .remove("src/generated/client.ts")
            .expect("client");
        assert!(
            client.contains(
                "(loaded(), svc__WidgetView__api_bones_sdk_credential).answer(handleOf(this), refresh, signal)"
            ),
            "{client}"
        );
        assert!(
            client.contains("  [credentialPeers](): Uint8Array {"),
            "{client}"
        );
        assert!(
            client
                .contains("export const WidgetView = /*#__PURE__*/ (() =>\n  class WidgetView {\n"),
            "{client}"
        );
        assert!(
            client.contains("})();\nexport type WidgetView = InstanceType<typeof WidgetView>;\n"),
            "{client}"
        );
        assert!(client.contains("export class Label {"), "{client}");
        assert!(
            client.contains(
                "(loaded(), svc__WidgetView__api_bones_sdk_credential).peers(handleOf(this))"
            ),
            "{client}"
        );
    }

    #[test]
    fn an_object_class_releases_its_handle_once_and_on_collection() {
        let client = objects("src/generated/client.ts");
        assert!(client.contains("export class WidgetView {"));
        assert!(client.contains("export class Label {"));
        assert!(client.contains(
            "const WidgetViewFinalizer = /*#__PURE__*/ new FinalizationRegistry<Uint8Array>((handle) => {\n  try {\n    (loaded(), svc__WidgetView).__api_bones_sdk_free(handle);"
        ));
        assert!(client.contains("    WidgetViewFinalizer.register(this, handle, this);"));
        assert!(client.contains(
            "  free(): void {\n    WidgetViewFinalizer.unregister(this);\n    try {\n      (loaded(), svc__WidgetView).__api_bones_sdk_free(handleOf(this));\n    } catch (rejection) {\n      throw mapError(rejection);"
        ));
        assert!(client.contains("  [Symbol.dispose](): void {\n    this.free();"));
        assert!(client.contains(
            "const OBJECT_HANDLES = ((globalThis as unknown as Record<symbol, WeakMap<object, Uint8Array>>)[Symbol.for(\"@brefwiz/api-bones-sdk/object-handles\")] ??= new WeakMap<object, Uint8Array>());"
        ));
        assert!(!client.contains("svc__WidgetView__new"));
        assert!(!client.contains("new WidgetView(wasm"));
    }

    #[test]
    fn an_object_is_no_field_of_the_entry_and_a_package_without_one_has_no_handle_table() {
        let client = objects("src/generated/client.ts");
        assert!(client.contains("export interface SvcSdk {\n  readonly widgets: Widgets;\n}"));
        assert!(!client.contains("readonly widgetView"));
        let plain = self::client();
        assert!(!plain.contains("OBJECT_HANDLES"));
        assert!(!plain.contains("handleOf"));
        assert!(!plain.contains("FinalizationRegistry"));
    }

    #[test]
    fn a_root_module_is_members_of_the_entry_and_no_top_level_function() {
        let root = "#[client(surface = \"s\", root)] pub mod reads { \
             #[export(sync, args = generated::t::v1::KindKnownArgs)] pub fn kind_known(kind: String) -> bool { body() } }";
        let proto = format!(
            "{PROTO}\nmessage OpenViewArgs {{ string id = 1; }}\nmessage KindIsArgs {{ string kind = 1; }}\nmessage KindKnownArgs {{ string kind = 1; }}\n"
        );
        let source = format!("{}\n{root}", objects_source());
        let files = generated(&source, &proto).expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(client.contains("  kindKnown(kind: string): boolean {"));
        assert!(client.contains("(loaded(), svc__reads).svc__reads__kind_known("));
        assert!(!client.contains("export function kindKnown"));
        assert!(files["api-surface.d.ts"].contains("  kindKnown(kind: string): boolean;\n}\n"));
        assert!(!files["src/generated/index.ts"].contains("kindKnown"));
        let clash = source.replace("pub fn kind_known(", "pub fn widgets(");
        let message = refused(&clash, &proto);
        assert!(message.contains("already holds"), "{message}");
    }

    #[test]
    fn a_call_env_is_the_pages_own_session_and_no_parameter() {
        let module = "#[client(surface = \"s\", proto = generated::t::v1)] pub mod envs { \
             #[export(sync)] pub fn env_ready(env: CallEnv) -> bool { body() } \
             #[export] pub async fn env_later(env: CallEnv) -> Result<(), Error> { body() } }";
        let source = format!("{WIDGETS}\n{module}");
        let proto = PROTO.to_owned();
        let files = generated(&source, &proto).expect("generated");
        let client = &files["src/generated/client.ts"];
        let host = "hostOf({ ...browserBffSession(), ...(opts?.cookieJar && { cookieJar: opts.cookieJar }) }, sink, SDK_PACKAGE_VERSION)";
        assert!(client.contains("export function envReady(opts?: EnvReadyOptions): boolean {"));
        assert!(client.contains(&format!(", {host});")), "{client}");
        assert!(
            client.contains(
                "export async function envLater(opts?: EnvLaterOptions): Promise<void> {"
            )
        );
        assert!(
            client.contains(&format!(", ctx.signal, {host});")),
            "{client}"
        );
        assert!(client.contains(
            "import { browserBffSession, type SdkCookieJar } from \"@brefwiz/api-bones-sdk-runtime\";"
        ));
        let surface = &files["api-surface.d.ts"];
        assert!(surface.contains(
            "export type EnvReadyOptions = CallOptions & {\n  readonly cookieJar?: SdkCookieJar;\n};\n"
        ));
        assert!(
            surface
                .contains("import type { SdkCookieJar } from \"@brefwiz/api-bones-sdk-runtime\";")
        );
    }

    #[test]
    fn a_static_object_is_a_const_minted_on_first_use() {
        let source = format!(
            "{}\n#[export] pub static HELD_VIEW: WidgetView = WidgetView;",
            objects_source()
        );
        let proto = format!(
            "{PROTO}\nmessage OpenViewArgs {{ string id = 1; }}\nmessage KindIsArgs {{ string kind = 1; }}\n"
        );
        let files = generated(&source, &proto).expect("generated");
        assert!(files["src/generated/client.ts"].contains(
            "export const heldView: WidgetView = /*#__PURE__*/ staticObject<WidgetView>(WidgetView, () => (loaded(), svc__WidgetView__static_HELD_VIEW)() as Uint8Array);"
        ));
        assert!(files["api-surface.d.ts"].contains("export declare const heldView: WidgetView;"));
        assert!(files["src/generated/index.ts"].contains("heldView"));
    }

    #[test]
    fn the_surface_and_the_index_declare_the_object_class_with_free_and_dispose() {
        let surface = objects("api-surface.d.ts");
        assert!(surface.contains(
            "export declare class WidgetView {\n  private constructor();\n  free(): void;\n  [Symbol.dispose](): void;\n  name(): string;\n  label(): Label;"
        ));
        assert!(surface.contains("  sameWidget(a: WidgetView, b: WidgetView): boolean;"));
        assert!(surface.contains("  reload(opts?: CallOptions): Promise<WidgetView>;"));
        let index = objects("src/generated/index.ts");
        assert!(
            index.contains("export { Widgets, WidgetView, Label, svcSdk } from \"./client.js\";")
        );
    }

    #[test]
    fn the_disposable_library_is_asked_for_only_by_a_package_with_an_object() {
        let with = objects("tsconfig.json");
        assert!(with.contains("\"lib\": [\"ES2022\", \"DOM\", \"ESNext.Disposable\"]"));
        let without = generated(WIDGETS, PROTO)
            .expect("generated")
            .remove("tsconfig.json")
            .expect("tsconfig.json");
        assert!(!without.contains("\"lib\""));
    }

    #[test]
    fn an_object_parameter_cannot_take_a_name_the_generated_body_owns() {
        let source = objects_source().replace(
            "a: &WidgetView, b: &WidgetView",
            "a: &WidgetView, request: &WidgetView",
        );
        let proto = format!(
            "{PROTO}\nmessage OpenViewArgs {{ string id = 1; }}\nmessage KindIsArgs {{ string kind = 1; }}\n"
        );
        let message = refused(&source, &proto);
        assert!(
            message.contains("parameter `request` takes a name the generated body owns"),
            "{message}"
        );
    }

    #[test]
    fn a_static_export_of_an_object_is_refused() {
        let source = objects_source().replace(
            "    #[export(sync)]\n    pub fn text(&self) -> String { body() }",
            "    #[export(sync)]\n    pub fn text() -> String { body() }",
        );
        let message = Model::from_source(&source)
            .expect_err("refused")
            .to_string();
        assert!(
            message.contains(
                "a static of an object type is an `#[export(sync)]` function that returns `Self`"
            ),
            "{message}"
        );
    }

    const HOSTED: &str = r#"
#[client(host, proto = generated::t::v1)]
pub trait Claims {
    #[export(sync, args = generated::t::v1::ClaimArgs)]
    fn claim_it(&self, id: &str, at: i64, live: bool, tag: Vec<u8>) -> bool;
}
#[client(surface = "s", proto = generated::t::v1)]
impl Widgets {
    #[export(sync, args = generated::t::v1::TakeArgs)]
    pub fn take(&self, claims: &dyn Claims, id: String) -> bool { body() }
}
"#;

    const CLAIM_ARGS: &str = "string id = 1; int64 at = 2; bool live = 3; bytes tag = 4;";

    fn hosted_proto(claim: &str) -> String {
        format!("{PROTO}\nmessage ClaimArgs {{ {claim} }}\nmessage TakeArgs {{ string id = 1; }}\n")
    }

    #[test]
    fn a_host_parameter_is_typed_by_its_interface_and_passed_to_the_core_as_it_is() {
        let mut files = generated(HOSTED, &hosted_proto(CLAIM_ARGS)).expect("generated");
        let interface = "export interface Claims {\n  claimIt(id: string, at: bigint, live: boolean, tag: Uint8Array): boolean;\n}\n";
        for file in ["src/generated/client.ts", "api-surface.d.ts"] {
            let text = files.remove(file).expect(file);
            assert!(text.contains(interface), "{file}: {text}");
            assert!(
                text.contains("take(claims: Claims, id: string): boolean"),
                "{file}: {text}"
            );
            assert!(!text.contains("handleOf"), "{file}: {text}");
            if file.ends_with("client.ts") {
                assert!(
                    text.contains("this.#wasm.svc__Widgets__take(request, claims);"),
                    "{text}"
                );
            }
        }
        let index = files.remove("src/generated/index.ts").expect("index");
        assert!(index.contains("Claims"), "{index}");
    }

    #[test]
    fn a_host_method_answering_bytes_is_passed_a_signal_and_its_interface_may_be_retained() {
        let source = HOSTED
            .replace(
                "pub trait Claims {",
                "pub trait Claims: MaybeSend + MaybeSync {",
            )
            .replace("-> bool;", "-> HostBytes<'_>;")
            .replace("claims: &dyn Claims", "claims: Arc<dyn Claims>");
        let mut files = generated(&source, &hosted_proto(CLAIM_ARGS)).expect("generated");
        let interface = "/** Implemented by the caller. */\nexport interface Claims {\n  /** Answer the bytes or a promise of them; throw or reject when you cannot answer: the export then fails `SERVICE_UNAVAILABLE` with none of it. `signal` aborts when the SDK stops waiting. */\n  claimIt(id: string, at: bigint, live: boolean, tag: Uint8Array, signal: AbortSignal): Uint8Array | Promise<Uint8Array>;\n}\n";
        for file in ["src/generated/client.ts", "api-surface.d.ts"] {
            let text = files.remove(file).expect(file);
            assert!(text.contains(interface), "{file}: {text}");
            assert!(
                text.contains("take(claims: Claims, id: string): boolean"),
                "{file}: {text}"
            );
        }
    }

    #[test]
    fn a_host_method_answering_a_message_is_typed_by_its_shape_and_encoded() {
        let source = HOSTED
            .replace(
                "pub trait Claims {",
                "pub trait Claims: MaybeSend + MaybeSync {",
            )
            .replace(
                "-> bool;",
                "-> HostMessage<'_, generated::t::v1::Trust>;\n    #[export(sync, args = generated::t::v1::LiveArgs)]\n    fn is_live(&self, id: &str) -> bool;",
            )
            .replace("claims: &dyn Claims", "claims: Arc<dyn Claims>");
        let proto = format!(
            "{}message LiveArgs {{ string id = 1; }}\nmessage Trust {{ repeated bytes ca = 1; }}\n",
            hosted_proto(CLAIM_ARGS)
        );
        let mut files = generated(&source, &proto).expect("generated");
        let shape = "claimIt(id: string, at: bigint, live: boolean, tag: Uint8Array, signal: AbortSignal): MessageInitShape<typeof TrustSchema> | Promise<MessageInitShape<typeof TrustSchema>>;";
        let surface = files.remove("api-surface.d.ts").expect("surface");
        assert!(surface.contains(shape), "{surface}");
        assert!(!surface.contains("encodingClaims"), "{surface}");
        let client = files.remove("src/generated/client.ts").expect("client");
        for wanted in [
            shape,
            "import type { MessageInitShape } from \"@bufbuild/protobuf\";",
            "function encodingClaims(host: Claims): object {",
            "if (typeof answer !== \"object\" || answer === null || Array.isArray(answer)) {",
            "return toBinary(TrustSchema, create(TrustSchema, answer));",
            "isLive: (...args: Parameters<Claims[\"isLive\"]>) => host.isLive(...args),",
            "this.#wasm.svc__Widgets__take(request, encodingClaims(claims));",
        ] {
            assert!(client.contains(wanted), "{wanted}: {client}");
        }
    }

    #[test]
    fn a_host_interface_mixing_bool_and_bytes_methods_says_which_is_synchronous() {
        let source = HOSTED
            .replace(
                "pub trait Claims {",
                "pub trait Claims: MaybeSend + MaybeSync {",
            )
            .replace(
                "-> bool;",
                "-> HostBytes<'_>;\n    #[export(sync, args = generated::t::v1::LiveArgs)]\n    fn is_live(&self, id: &str) -> bool;",
            )
            .replace("claims: &dyn Claims", "claims: Arc<dyn Claims>");
        let proto = format!(
            "{}message LiveArgs {{ string id = 1; }}\n",
            hosted_proto(CLAIM_ARGS)
        );
        let mut files = generated(&source, &proto).expect("generated");
        let interface = "/** Implemented by the caller. A boolean method is asked synchronously, and only the boolean `true` is a yes. */\nexport interface Claims {\n  /** Answer the bytes or a promise of them; throw or reject when you cannot answer: the export then fails `SERVICE_UNAVAILABLE` with none of it. `signal` aborts when the SDK stops waiting. */\n  claimIt(id: string, at: bigint, live: boolean, tag: Uint8Array, signal: AbortSignal): Uint8Array | Promise<Uint8Array>;\n  isLive(id: string): boolean;\n}\n";
        for file in ["src/generated/client.ts", "api-surface.d.ts"] {
            let text = files.remove(file).expect(file);
            assert!(text.contains(interface), "{file}: {text}");
        }
    }

    #[test]
    fn a_host_method_that_may_refuse_is_documented_and_may_return_a_rejection() {
        let source = HOSTED.replace("-> bool;", "-> Result<bool, HostUnavailable>;");
        let mut files = generated(&source, &hosted_proto(CLAIM_ARGS)).expect("generated");
        let interface = "export interface Claims {\n  /** Throw, or return a promise that rejects, when you cannot answer; the export then fails `SERVICE_UNAVAILABLE` with none of it. */\n  claimIt(id: string, at: bigint, live: boolean, tag: Uint8Array): boolean | Promise<never>;\n}\n";
        for file in ["src/generated/client.ts", "api-surface.d.ts"] {
            let text = files.remove(file).expect(file);
            assert!(text.contains(interface), "{file}: {text}");
        }
    }

    const PICK: &str = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl Widgets {
    #[export(sync, args = generated::t::v1::PickArgs)]
    pub fn pick(&self, id: String, delegation_id: String, serial: u64) -> bool { body() }
}
"#;

    #[test]
    fn a_declared_oneof_is_one_parameter_typed_as_a_discriminated_union() {
        let proto = format!(
            "{PROTO}\nmessage PickArgs {{ string id = 1; oneof grant_target {{ string delegation_id = 2; uint64 serial = 3; }} }}\n"
        );
        let mut files = generated(PICK, &proto).expect("generated");
        let union = "pick(id: string, grantTarget: { readonly case: \"delegationId\"; readonly value: string } | { readonly case: \"serial\"; readonly value: bigint }): boolean";
        for file in ["src/generated/client.ts", "api-surface.d.ts"] {
            let text = files.remove(file).expect(file);
            assert!(text.contains(union), "{file}: {text}");
            if file.ends_with("client.ts") {
                assert!(
                    text.contains("create(PickArgsSchema, { id, grantTarget })"),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn a_oneof_name_protobuf_es_respells_is_refused() {
        let source = PICK.replace("delegation_id: String", "value_of: String");
        let proto = format!(
            "{PROTO}\nmessage PickArgs {{ string id = 1; oneof grant_target {{ string value_of = 2; uint64 serial = 3; }} }}\n"
        );
        let message = refused(&source, &proto);
        assert!(
            message.contains("protobuf-es respells the name `valueOf`"),
            "{message}"
        );
    }

    #[test]
    fn a_host_method_whose_message_declares_a_oneof_is_refused() {
        let claim = "string id = 1; int64 at = 2; bool live = 3; oneof proof { bytes tag = 4; }";
        let message = refused(HOSTED, &hosted_proto(claim));
        assert!(
            message.contains("declares the oneof `proof`, which a host interface cannot spell"),
            "{message}"
        );
    }

    #[test]
    fn a_host_method_whose_message_differs_from_its_parameters_is_refused() {
        for (claim, why) in [
            (
                "int64 at = 1; string id = 2; bool live = 3; bytes tag = 4;",
                "in order",
            ),
            ("string id = 1; int64 at = 2; bool live = 3;", "in order"),
            (
                "string id = 1; int32 at = 2; bool live = 3; bytes tag = 4;",
                "field `at` is not a singular field",
            ),
            (
                "repeated string id = 1; int64 at = 2; bool live = 3; bytes tag = 4;",
                "field `id` is not a singular field",
            ),
            (
                "string id = 1; int64 at = 2; optional bool live = 3; bytes tag = 4;",
                "field `live` is not a singular field",
            ),
        ] {
            let message = refused(HOSTED, &hosted_proto(claim));
            assert!(message.contains(why), "{claim}: {message}");
        }
    }

    #[test]
    fn a_host_parameter_cannot_take_a_name_the_generated_body_owns() {
        let source = HOSTED.replace("claims: &dyn Claims", "request: &dyn Claims");
        let message = refused(&source, &hosted_proto(CLAIM_ARGS));
        assert!(
            message.contains("parameter `request` takes a name the generated body owns"),
            "{message}"
        );
    }

    #[test]
    fn a_host_interface_cannot_take_a_name_the_package_exports() {
        let source = HOSTED.replace("Claims", "Widgets");
        let message = refused(&source, &hosted_proto(CLAIM_ARGS));
        assert!(
            message.contains("the host interface `Widgets`"),
            "{message}"
        );
    }

    const STATICS: &str = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl Widgets {
    #[export(sync)]
    pub const LIMIT: u32 = 5;
    #[export(sync)]
    pub fn bounds(low: u32, high: u32) -> u32 { body() }
}

#[client(surface = "s", proto = generated::t::v1)]
mod text {
    #[export(sync)]
    pub fn shout(kind: String) -> String { body() }
}
"#;

    fn statics(file: &str) -> String {
        generated(STATICS, PROTO)
            .expect("generated")
            .remove(file)
            .expect(file)
    }

    #[test]
    fn a_static_export_is_a_top_level_function_over_the_loaded_module() {
        let client = statics("src/generated/client.ts");
        assert!(client.contains(
            "/** Callable once `init()` has resolved; throws `SdkNotInitializedError` before. */\nexport function bounds(low: number, high: number): number {"
        ));
        assert!(client.contains(
            "const bytes = (loaded(), svc__Widgets).svc__Widgets__bounds(request);\n    return fromBinary(UInt32ValueSchema, bytes).value;"
        ));
        assert!(client.contains("export function shout(kind: string): string {"));
        assert!(client.contains("(loaded(), svc__text).svc__text__shout(request)"));
        assert!(client.contains("import { init, loaded, WRAPPER_BOUNDARY } from \"./init.js\";"));
        assert!(
            !client.contains("  bounds("),
            "a static is not a class member"
        );
        assert!(client.contains("throw mapError(rejection);"));
    }

    #[test]
    fn a_constant_is_a_function_that_takes_nothing() {
        let client = statics("src/generated/client.ts");
        assert!(client.contains("export function limit(): number {"));
        assert!(client.contains("toBinary(EmptySchema, create(EmptySchema))"));
        assert!(client.contains("(loaded(), svc__Widgets).svc__Widgets__LIMIT(request)"));
        assert!(!client.contains("limit: number"));
    }

    #[test]
    fn a_client_module_has_no_class_and_no_entry_field() {
        let client = statics("src/generated/client.ts");
        assert!(!client.contains("class text"));
        assert!(!client.contains("svc__text__new"));
        assert!(!client.contains("readonly text:"));
        assert!(client.contains("export interface SvcSdk {\n  readonly widgets: Widgets;\n}"));
        let surface = statics("api-surface.d.ts");
        assert!(!surface.contains("class text"));
        assert!(surface.contains(
            "\n/** Callable once `init()` has resolved; throws `SdkNotInitializedError` before. */\nexport declare function shout(kind: string): string;\n"
        ));
        assert!(surface.contains("export declare function limit(): number;"));
    }

    #[test]
    fn a_crate_with_no_instance_client_has_no_entry() {
        let source = r#"
            #[client(surface = "s")]
            pub mod text {
                #[export(sync)]
                pub fn limit() -> u32 { 1 }
            }
        "#;
        for (path, text) in generated(source, PROTO).expect("generated") {
            assert!(!text.contains("svcSdk"), "{path}");
            assert!(!text.contains("SvcSdk"), "{path}");
        }
    }

    const OPENER: &str = r#"
        #[client(object, credential)]
        pub struct Session;
        #[client(object, surface = "s")]
        impl Session {
            #[export(sync)]
            pub fn base_url(&self) -> String { body() }
        }
        #[client(surface = "s", proto = generated::t::v1)]
        pub mod fixtures {
            #[export(opens = peer_sdk)]
            pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
        }
    "#;

    fn opening(source: &str) -> anyhow::Result<BTreeMap<String, String>> {
        let model = model_of(source);
        let mut package = package_for(false);
        package.spec = spec_of(&model);
        package.wasm_sha256 = "ab".repeat(32);
        package.peers.insert(
            "peer_sdk".to_owned(),
            Peer {
                name: "@x/peer".to_owned(),
                version: "1.2.3".to_owned(),
                link: "file:../peer".to_owned(),
            },
        );
        let field = if source.contains("opts: String") {
            "opts"
        } else {
            "origin"
        };
        let contract = testkit::compile(&format!(
            "{PROTO}\nmessage SessionClientArgs {{ string {field} = 1; }}\n"
        ));
        generate(&model, &package, &contract).map(|files| files.into_iter().collect())
    }

    #[test]
    fn an_opener_package_imports_its_peer_and_declares_it() {
        let files = opening(OPENER).expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(client.contains("import { svcSdk, type SvcSdk } from \"@x/peer\";"));
        assert!(client.contains("export async function sessionClient(origin: string"));
        assert!(client.contains("Promise<SvcSdk>"));
        assert!(
            client.contains("return await svcSdk({ credential: c }, { baseUrl: c.baseUrl() });")
        );
        let surface = &files["api-surface.d.ts"];
        assert!(surface.contains("import type { SvcSdk } from \"@x/peer\";"));
        assert!(surface.contains("Promise<SvcSdk>"));
        let manifest: serde_json::Value =
            serde_json::from_str(&files["package.json"]).expect("json");
        assert_eq!(manifest["peerDependencies"]["@x/peer"], ">=1.2.3");
        assert_eq!(manifest["devDependencies"]["@x/peer"], "file:../peer");
    }

    #[test]
    fn an_opener_is_refused_beside_an_entry_a_second_peer_or_a_taken_name() {
        let refused = |source: &str| format!("{:#}", opening(source).expect_err("refused"));
        let entry = format!(
            "{OPENER} pub struct Widgets; #[client(surface = \"s\")] impl Widgets {{ \
             #[export(sync)] pub fn limit(&self) -> u32 {{ body() }} }}"
        );
        assert!(refused(&entry).contains("instance `#[client]`"));
        let second = format!(
            "{OPENER} #[client(surface = \"s\")] pub mod more {{ #[export(opens = other_sdk)] \
             pub async fn other() -> Result<Session, Error> {{ body() }} }}"
        );
        assert!(refused(&second).contains("more than one peer SDK"));
        let named = OPENER.replace("origin: String", "opts: String");
        assert!(refused(&named).contains("parameter `opts`"));
        let unresolved = OPENER.replace("peer_sdk", "other_sdk");
        assert!(refused(&unresolved).contains("no peer package was resolved"));
    }

    /// The files of the package of `model`, whose bin export is `run_it`.
    fn bin_files(model: &Model) -> BTreeMap<String, String> {
        let mut package = package_for(false);
        package.spec = spec_of(model);
        package.wasm_sha256 = "ab".repeat(32);
        let dir = scratch(&format!("bin-{}", model.clients.len()));
        let source = dir.join("src/t/v1/t.proto");
        std::fs::create_dir_all(source.parent().expect("a directory")).expect("created");
        std::fs::write(
            source,
            "syntax = \"proto3\";\npackage t.v1;\nimport \"bones/sdk/v1/boundary.proto\";\n\
             import \"google/protobuf/wrappers.proto\";\n\
             message RunItArgs { repeated string args = 1; }\n\
             message Ran { bones.sdk.v1.BinOutcome outcome = 1; }\n",
        )
        .expect("a proto");
        let set = api_bones_descriptor_support::compile(&dir.join("src"), &dir.join("out"));
        let contract = Contract::decode(&std::fs::read(set).expect("a set")).expect("a set");
        std::fs::remove_dir_all(&dir).expect("cleaned");
        generate(model, &package, &contract)
            .expect("generated")
            .into_iter()
            .collect()
    }

    #[test]
    fn a_bin_export_is_a_script_of_the_package_and_not_of_its_entry() {
        let model = model_of(
            r#"
            #[client(surface = "s", proto = generated::t::v1)]
            pub mod tools {
                #[export(bin = "do-it")]
                pub async fn run_it(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
            }
        "#,
        );
        let files = bin_files(&model);
        let license = package_for(false).license;

        let script = format!(
            r#"#!/usr/bin/env node
// SPDX-License-Identifier: {}
// Generated by api-bones-sdk-gen; do not edit.
import {{ runIt }} from "../client.js";
import {{ init }} from "../init.js";

try {{
  await init();
  const outcome = await runIt(process.argv.slice(2));
  process.stdout.write(outcome.stdout);
  process.stderr.write(outcome.stderr);
  process.exitCode = outcome.exitCode;
}} catch (error) {{
  process.stderr.write(`${{error instanceof Error ? error.message : String(error)}}\n`);
  process.exitCode = 1;
}}
"#,
            license
        );
        assert_eq!(files["src/generated/bin/do-it.ts"], script);
        let manifest: serde_json::Value =
            serde_json::from_str(&files["package.json"]).expect("json");
        assert_eq!(
            manifest["bin"],
            serde_json::json!({ "do-it": "./dist/generated-l2/bin/do-it.js" })
        );
        let client = &files["src/generated/client.ts"];
        assert!(client.contains("export async function runIt("));
        assert!(client.contains("import { init, loaded, WRAPPER_BOUNDARY } from \"./init.js\";"));
        for public in [
            "src/generated/index.ts",
            "api-surface.d.ts",
            "l2-methods.json",
        ] {
            assert!(!files[public].contains("runIt"), "{public}");
        }
    }

    #[test]
    fn the_bin_of_a_root_module_is_no_member_of_the_entry() {
        let model = model_of(
            r#"
            #[client(surface = "s", proto = generated::t::v1)]
            impl Widgets {
                #[export(sync)]
                pub fn limit(&self) -> u32 { body() }
            }
            #[client(surface = "s", proto = generated::t::v1, root)]
            pub mod tools {
                #[export(bin = "do-it")]
                pub async fn run_it(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
            }
        "#,
        );
        let files = bin_files(&model);
        assert!(files["src/generated/client.ts"].contains("export async function runIt("));
        for public in ["src/generated/index.ts", "api-surface.d.ts"] {
            assert!(!files[public].contains("runIt"), "{public}");
        }
    }

    #[test]
    fn an_async_module_function_is_an_exported_async_function() {
        let source = r#"
            #[client(surface = "s")]
            pub mod jobs {
                #[export(local)]
                pub async fn drain() -> Result<(), Error> { body() }
            }
        "#;
        let files = generated(source, PROTO).expect("generated");
        assert!(files["src/generated/client.ts"].contains("export async function drain(opts?: "));
        assert!(files["api-surface.d.ts"].contains("export declare function drain(opts?: "));
    }

    #[test]
    fn the_index_exports_the_static_functions_and_the_not_initialised_error() {
        let index = statics("src/generated/index.ts");
        assert!(
            index
                .contains("export { Widgets, limit, bounds, shout, svcSdk } from \"./client.js\";")
        );
        assert!(index.contains("SdkNotInitializedError"));
        assert!(index.contains(
            "export { browserBffSession, cookieJar } from \"@brefwiz/api-bones-sdk-runtime\";"
        ));
    }

    #[test]
    fn a_package_with_a_client_imports_the_guard_for_its_open() {
        assert!(client().contains("import { init, loaded, WRAPPER_BOUNDARY } from \"./init.js\";"));
    }

    #[test]
    fn a_static_function_cannot_take_a_name_the_package_already_exports() {
        for (name, rust) in [
            ("init", "init"),
            ("sdkBuildInfo", "sdk_build_info"),
            ("svcSdk", concat!("svc", "_sdk")),
            ("mapError", "map_error"),
        ] {
            let source = format!(
                "#[client(surface = \"s\", proto = generated::t::v1)] impl Widgets {{ #[export(sync)] pub fn {rust}() -> u32 {{ body() }} }}"
            );
            let message = refused(&source, PROTO);
            assert!(
                message.contains(&format!("is the TypeScript function `{name}`")),
                "{name}: {message}"
            );
            assert!(message.contains("already exports"), "{message}");
        }
    }

    #[test]
    fn two_static_exports_cannot_share_a_function_name() {
        let source = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl Widgets { #[export(sync)] pub fn size() -> u32 { body() } }
#[client(surface = "t", proto = generated::t::v1)]
mod other { #[export(sync)] pub fn size() -> u32 { body() } }
"#;
        let message = refused(source, PROTO);
        assert!(
            message.contains("the static export `size` is the TypeScript function `size`"),
            "{message}"
        );
    }

    #[test]
    fn the_entry_opens_every_client_from_one_session_and_clients_have_no_create() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(!client.contains("static create"));
        assert!(client.contains(
            "export async function svcSdk(session: SdkSession, opts?: SvcSdkOptions): Promise<SvcSdk> {"
        ));
        assert!(client.contains("const baseUrl = opts?.baseUrl ?? pageOrigin();"));
        assert!(
            client
                .contains("const host = hostOf(session, sink, SDK_PACKAGE_VERSION);\n    return {")
        );
        assert!(client.contains(
            "import { SDK_PACKAGE_VERSION } from \"./sdk-package-version.generated.js\";"
        ));
        assert_eq!(
            files["src/generated/.gitignore"],
            "sdk-package-version.generated.ts\n"
        );
        assert!(client.contains(
            "widgets: new Widgets(svc__Widgets.svc__Widgets__new(baseUrl, host, new Uint8Array(0), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
        ));
        assert!(client.contains("export interface SvcSdk {\n  readonly widgets: Widgets;\n}"));
        assert!(client.contains("  readonly baseUrl?: string;\n}"));
    }

    #[test]
    fn the_surface_declares_the_signatures_the_client_implements() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let surface = &files["api-surface.d.ts"];
        assert!(
            surface.contains("  getWidget(id: string, opts?: GetWidgetOptions): Promise<Widget>;")
        );
        assert!(surface.contains("export declare class Widgets {\n  private constructor();"));
        assert!(surface.contains(
            "export declare function svcSdk(session: SdkSession, opts?: SvcSdkOptions): Promise<SvcSdk>;"
        ));
        assert!(surface.contains("import type { MessageInitShape } from \"@bufbuild/protobuf\";"));
        assert!(surface.contains("from \"./src/generated/proto/t/v1/t_pb.js\";"));
        assert!(!surface.contains("static create"));
    }

    #[test]
    fn the_index_exports_the_entry_the_options_and_the_message_types() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let index = &files["src/generated/index.ts"];
        assert!(index.contains("export { Widgets, svcSdk } from \"./client.js\";"));
        assert!(index.contains("GetWidgetOptions"));
        assert!(index.contains("SvcSdkOptions, SvcSdk }"));
        assert!(index.contains("CredentialSource"));
        assert!(index.contains("Number as t_v1_Number"));
        assert!(index.contains("from \"@bufbuild/protobuf/wkt\";"));
        assert!(
            index.contains(
                "export { init, SdkNotInitializedError, sdkBuildInfo } from \"./init.js\";"
            )
        );
    }

    const REACHING_PROTO: &str = r#"syntax = "proto3";
package t.v1;
import "google/protobuf/struct.proto";
enum Direct { DIRECT_UNSPECIFIED = 0; }
enum ViaList { VIA_LIST_UNSPECIFIED = 0; }
enum ViaMap { VIA_MAP_UNSPECIFIED = 0; }
enum Deep { DEEP_UNSPECIFIED = 0; }
message Leaf {
  enum Kind { KIND_UNSPECIFIED = 0; }
  Kind kind = 1;
  Leaf next = 2;
}
message Mid { Deep deep = 1; Leaf leaf = 2; }
message Item {
  repeated ViaList lists = 1;
  map<string, ViaMap> by_name = 2;
  Mid mid = 3;
  google.protobuf.Struct extra = 4;
}
message GetItemArgs { Direct direct = 1; }
"#;

    const REACHING: &str = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl Items {
    #[export]
    pub async fn get_item(&self, direct: Direct) -> Result<generated::t::v1::Item, Error> { body() }
}
"#;

    /// A contract of one file per `(path, package)`, each declaring a message.
    fn compiled(tag: &str, protos: &[(&str, &str)]) -> Contract {
        let dir = scratch(tag);
        let mut set = Vec::new();
        for (at, (path, package)) in protos.iter().enumerate() {
            let source = format!("syntax = \"proto3\";\npackage {package};\nmessage M{at} {{}}\n");
            // Encoded descriptor sets concatenate into one set.
            set.extend(api_bones_descriptor_support::compile_source(
                &dir.join(at.to_string()),
                path,
                &source,
            ));
        }
        std::fs::remove_dir_all(&dir).expect("cleaned");
        Contract::decode(&set).expect("a set")
    }

    #[test]
    fn a_file_of_an_own_package_is_a_namespace_named_without_a_repeated_stem() {
        let contract = compiled(
            "ns-own",
            &[
                ("my_svc/edge/v1/edge.proto", "my_svc.edge.v1"),
                ("my_svc/origin/v1/role.proto", "my_svc.origin.v1"),
                ("my_svc/types/v2/step_up.proto", "my_svc.types.v2"),
                ("my_svc/v1/root_key.proto", "my_svc.v1"),
            ],
        );
        let found = namespaces(&contract, "my-svc").expect("namespaces");
        assert_eq!(
            namespace_lines(&found, "./"),
            "export * as edgeV1 from \"./proto/my_svc/edge/v1/edge_pb.js\";\n\
             export * as originRoleV1 from \"./proto/my_svc/origin/v1/role_pb.js\";\n\
             export * as rootKeyV1 from \"./proto/my_svc/v1/root_key_pb.js\";\n\
             export * as typesStepUpV2 from \"./proto/my_svc/types/v2/step_up_pb.js\";\n"
        );
    }

    #[test]
    fn a_foreign_package_is_one_namespace_over_a_barrel_of_its_files() {
        let contract = compiled(
            "ns-foreign",
            &[
                ("bones/v1/b.proto", "bones.v1"),
                ("bones/v1/a.proto", "bones.v1"),
                ("spiffe/server/v1/service.proto", "spiffe.server.v1"),
            ],
        );
        let found = namespaces(&contract, "svc").expect("namespaces");
        assert_eq!(
            namespace_lines(&found, "./"),
            "export * as bonesV1 from \"./ns/bones_v1.js\";\n\
             export * as spiffeServerV1 from \"./ns/spiffe_server_v1.js\";\n"
        );
        let files = generated(WIDGETS, PROTO).expect("generated");
        let barrel = &files["src/generated/ns/t_v1.ts"];
        assert!(barrel.contains("export * from \"../proto/"), "{barrel}");
        let line = "export * as tV1 from \"./ns/t_v1.js\";";
        assert!(files["src/generated/index.ts"].contains(line));
        assert!(
            files["api-surface.d.ts"]
                .contains("export * as tV1 from \"./src/generated/ns/t_v1.js\";")
        );
    }

    #[test]
    fn googles_packages_take_no_namespace() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        assert!(!files["src/generated/index.ts"].contains("as googleProtobuf"));
        let found = namespaces(&testkit::compile(PROTO), "svc").expect("namespaces");
        assert_eq!(found.keys().collect::<Vec<_>>(), ["tV1"]);
        let common = compiled(
            "ns-google",
            &[
                ("google/api/field.proto", "google.api"),
                ("svc/a/v1/b.proto", "svc.a.v1"),
            ],
        );
        let found = namespaces(&common, "svc").expect("namespaces");
        assert_eq!(found.keys().collect::<Vec<_>>(), ["aBV1"]);
    }

    #[test]
    fn a_schema_is_spelled_through_the_namespace_of_its_package_or_file() {
        let contract = compiled(
            "ns-schemas",
            &[
                ("google/api/field.proto", "google.api"),
                ("svc/a/v1/b.proto", "svc.a.v1"),
                ("t/v1/t.proto", "t.v1"),
            ],
        );
        let found = namespaced_schemas(&contract, "svc").expect("schemas");
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            [
                ("svc.a.v1.M1".to_owned(), "aBV1.M1Schema".to_owned()),
                ("t.v1.M2".to_owned(), "tV1.M2Schema".to_owned()),
            ]
        );
    }

    #[test]
    fn two_sources_of_one_namespace_name_are_refused() {
        let contract = compiled(
            "ns-clash",
            &[
                ("svc/a/v1/b_c.proto", "svc.a.v1"),
                ("svc/a/b/v1/c.proto", "svc.a.b.v1"),
            ],
        );
        let message = namespaces(&contract, "svc")
            .expect_err("refused")
            .to_string();
        assert!(message.contains("namespace `aBCV1`"), "{message}");
    }

    #[test]
    fn a_namespace_named_as_another_export_of_the_entry_is_refused() {
        let source = WIDGETS.replace(
            "impl Widgets {\n",
            "impl Widgets {\n    #[export(sync)]\n    pub fn t_v1() -> u32 { body() }\n",
        );
        let message = refused(&source, PROTO);
        assert!(
            message.contains("namespace `tV1`, a name the package already exports"),
            "{message}"
        );
    }

    #[test]
    fn a_file_without_a_version_segment_is_refused() {
        for (tag, file, package) in [
            ("ns-versionless-foreign", "acme/field.proto", "acme"),
            ("ns-versionless-own", "svc/field.proto", "svc"),
        ] {
            let contract = compiled(tag, &[(file, package)]);
            let message = namespaces(&contract, "svc")
                .expect_err("refused")
                .to_string();
            assert!(
                message.contains(&format!("`{file}`")) && message.contains("no `vN` segment"),
                "{message}"
            );
        }
    }

    #[test]
    fn every_enum_a_signature_reaches_is_re_exported_as_a_value() {
        let files = generated(REACHING, REACHING_PROTO).expect("generated");
        let index = &files["src/generated/index.ts"];
        assert!(
            index.contains(
                "export type { GetItemArgs, Item } from \"./proto/t/v1/t_pb.js\";\nexport { Deep, Direct, GetItemArgsSchema, ItemSchema, Leaf_Kind, ViaList, ViaMap } from \"./proto/t/v1/t_pb.js\";\n"
            ),
            "{index}"
        );
    }

    #[test]
    fn an_enum_only_reached_through_a_message_is_not_imported_by_the_client() {
        let files = generated(REACHING, REACHING_PROTO).expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(client.contains("type Direct"), "{client}");
        for reached in ["Deep", "ViaList", "ViaMap", "Leaf_Kind"] {
            assert!(!client.contains(reached), "{reached} in {client}");
        }
        assert!(!files["api-surface.d.ts"].contains("Deep"));
    }

    #[test]
    fn the_well_known_messages_are_not_walked_for_enums() {
        let files = generated(REACHING, REACHING_PROTO).expect("generated");
        assert!(!files["src/generated/index.ts"].contains("NullValue"));
    }

    #[test]
    fn a_message_is_a_type_and_its_schema_is_a_value() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let index = &files["src/generated/index.ts"];
        assert!(index.contains("export type { "), "{index}");
        assert!(index.contains("export { "), "{index}");
        let types = index
            .lines()
            .find(|line| line.starts_with("export type {") && line.contains("_pb.js"))
            .expect("the types line");
        assert!(
            types.contains("Widget") && !types.contains("Schema"),
            "{types}"
        );
        let values = index
            .lines()
            .find(|line| line.starts_with("export {") && line.contains("_pb.js"))
            .expect("the values line");
        assert!(
            values.contains("WidgetSchema") && values.contains("Color"),
            "{values}"
        );
    }

    #[test]
    fn two_protobuf_types_that_would_share_an_import_name_are_refused() {
        let mut imports = Imports::default();
        imports.add("p.Foo", "p", "a.proto", false, true);
        imports.add("p.q.Foo", "p.q", "b.proto", false, true);
        imports.unambiguous().expect("two names");
        imports.add("p_q.Foo", "p_q", "c.proto", false, true);
        let error = imports.unambiguous().expect_err("a shared name");
        assert!(
            error
                .to_string()
                .contains("`p_q.Foo` and `p.q.Foo` are both named `p_q_Foo`"),
            "{error}"
        );
    }

    #[test]
    fn the_types_module_takes_the_credential_source_and_the_session_from_the_runtime() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let types = &files["src/generated/types.ts"];
        assert!(types.contains("export type { BatchItem, Credential, CredentialAsk, CredentialSource, SdkSession } from \"@brefwiz/api-bones-sdk-runtime\";"));
        assert!(types.contains("Pick<PageOptions, \"pageSize\" | \"prefetch\" | \"signal\">"));
        assert!(!types.contains("revive"));
    }

    #[test]
    fn the_stamped_digest_and_the_boundary_are_in_init() {
        let files = generated(WIDGETS, PROTO).expect("generated");
        let init = &files["src/generated/init.ts"];
        assert!(init.contains(&format!("const WASM_SHA256 = \"{}\";", "ab".repeat(32))));
        assert!(init.contains(&format!(
            "export const WRAPPER_BOUNDARY = {WRAPPER_BOUNDARY};"
        )));
        assert!(init.contains("BREFWIZ_SDK_EVIDENCE"));
        assert!(!init.contains("catalogs"), "init loads no catalog");
        assert!(init.contains("await initGlue({ module_or_path: input });"));
        for placeholder in ["@GLUE@", "@CRATE@", "@VERSION@", "@SHA256@", "@BOUNDARY@"] {
            assert!(!init.contains(placeholder), "{placeholder}");
        }
    }

    /// Every platform locale of `emitter`, each file naming `emitter`'s keys.
    fn full_set(emitter: &str) -> Vec<(String, String)> {
        api_bones_i18n::PLATFORM_LOCALES
            .iter()
            .map(|locale| {
                (
                    (*locale).to_owned(),
                    format!("{{\"{emitter}.errors.A.title\":\"{locale} \u{e9}\"}}"),
                )
            })
            .collect()
    }

    #[test]
    fn a_kept_locale_file_is_chunked() {
        let mut package = package_for(false);
        package.catalogs.platform = full_set("bones");
        package.catalogs.service = full_set("svc");
        package.catalogs.service.push((
            "ty-PF".to_owned(),
            "{\"svc.errors.A.title\":\"kept\"}".to_owned(),
        ));
        let chunks = chunks_of(&package.catalogs).expect("chunks");
        let kept: Vec<&str> = chunks
            .iter()
            .filter(|chunk| chunk.locale == "ty-PF")
            .map(|chunk| chunk.emitter.as_str())
            .collect();
        assert_eq!(kept, ["svc"]);
    }

    #[test]
    fn a_service_without_a_kept_locale_file_gets_an_empty_chunk() {
        let mut package = package_for(false);
        package.catalogs.platform = full_set("bones");
        package.catalogs.platform.push((
            "ty-PF".to_owned(),
            "{\"bones.errors.CONFLICT.title\":\"kept\"}".to_owned(),
        ));
        package.catalogs.service = full_set("svc");
        let chunks = chunks_of(&package.catalogs).expect("chunks");
        let kept: Vec<(&str, bool)> = chunks
            .iter()
            .filter(|chunk| chunk.locale == "ty-PF")
            .map(|chunk| (chunk.emitter.as_str(), chunk.json == "{}"))
            .collect();
        assert_eq!(kept, [("bones", false), ("svc", true)]);
    }

    #[test]
    fn a_package_ships_one_lazy_chunk_per_emitter_and_non_english_locale() {
        let mut package = package_for(false);
        package.catalogs.platform = full_set("bones");
        package.catalogs.service = full_set("svc");
        let files: BTreeMap<String, String> = chunks_of(&package.catalogs)
            .expect("chunks")
            .iter()
            .map(|chunk| {
                (
                    format!("{}/{}", chunk.emitter, chunk.locale),
                    chunk_ts(&package, chunk).expect("chunk"),
                )
            })
            .collect();
        assert_eq!(
            files.len(),
            2 * (api_bones_i18n::PLATFORM_LOCALES.len() - 1)
        );
        assert!(
            !files.keys().any(|key| key.ends_with("/en")),
            "English has no chunk"
        );
        assert_eq!(
            files["svc/fr"],
            "// SPDX-License-Identifier: MIT\n// Generated by api-bones-sdk-gen; do not edit.\nexport default \"{\\\"svc.errors.A.title\\\":\\\"fr \u{e9}\\\"}\";\n"
        );
        assert!(files["bones/de"].contains("bones.errors.A.title"));
    }

    #[test]
    fn the_loader_table_imports_each_chunk_lazily_in_emitter_order() {
        let mut package = package_for(false);
        package.catalogs.platform = full_set("bones");
        package.catalogs.service = full_set("svc");
        let chunks = chunks_of(&package.catalogs).expect("chunks");
        let table = loaders_ts(&package, &chunks).expect("table");
        assert!(
            table.contains("export const chunkEmitters: readonly string[] = [\"bones\", \"svc\"];")
        );
        assert!(table.contains(
            "  \"fr\": [\n    () => import(\"./bones/fr.generated.js\"),\n    () => import(\"./svc/fr.generated.js\"),\n  ],"
        ), "{table}");
        assert!(!table.contains("\"en\""), "{table}");
        assert_eq!(table.matches("() => import(").count(), chunks.len());
        let bare = loaders_ts(&package_for(false), &[]).expect("empty table");
        assert!(
            bare.contains("= [];") && bare.ends_with("= {};\n"),
            "{bare}"
        );
    }

    #[test]
    fn a_locale_without_a_file_for_an_emitter_is_refused() {
        let mut catalogs = Catalogs {
            platform: full_set("bones"),
            service: full_set("svc"),
        };
        catalogs.service.retain(|(locale, _)| locale != "de");
        let refused = format!("{:#}", chunks_of(&catalogs).err().expect("refused"));
        assert!(
            refused.contains("the `svc` error catalogs have no `de` file"),
            "{refused}"
        );
    }

    #[test]
    fn a_catalog_that_is_not_a_json_object_or_names_a_bad_emitter_is_refused() {
        let catalogs = Catalogs {
            service: vec![("fr".to_owned(), "[]".to_owned())],
            ..Catalogs::default()
        };
        let refused = format!("{:#}", chunks_of(&catalogs).err().expect("refused"));
        assert!(
            refused.contains("the `fr` error catalog is not a JSON object"),
            "{refused}"
        );
        let catalogs = Catalogs {
            service: vec![("fr".to_owned(), r#"{"a/b.errors.C.title":"x"}"#.to_owned())],
            ..Catalogs::default()
        };
        let refused = format!("{:#}", chunks_of(&catalogs).err().expect("refused"));
        assert!(refused.contains("cannot name a directory"), "{refused}");
    }

    #[test]
    fn a_service_catalog_never_speaks_for_bones_and_other_locales_are_skipped() {
        let catalogs = Catalogs {
            platform: vec![(
                "xx".to_owned(),
                r#"{"bones.errors.A.title":"x"}"#.to_owned(),
            )],
            service: vec![(
                "fr".to_owned(),
                r#"{"bones.errors.A.title":"hijack",".errors.Z.title":"z"}"#.to_owned(),
            )],
        };
        assert!(chunks_of(&catalogs).expect("chunks").is_empty());
    }

    #[test]
    fn the_generated_module_binds_both_members_to_the_wasm_exports() {
        let package = package_for(false);
        let module = catalogs_ts(&package, "svc_glue");
        assert!(module.starts_with(
            "// SPDX-License-Identifier: MIT\n// Generated by api-bones-sdk-gen; do not edit.\n"
        ));
        assert!(module.contains("makeErrorFormatter({"));
        assert!(module.contains("(loaded(), resolve_error)(error, locale)"));
        assert!(module.contains(" } from \"./svc_glue.js\";"));
        assert!(!module.contains("* as "));
        assert!(module.contains("negotiate_locale(locale)"));
        assert!(module.contains("__api_bones_load_bones_catalog(tag, chunk.default)"));
        assert!(module.contains("register_catalog(emitter, tag, chunk.default)"));
        assert!(module.contains("pending.catch(() => imports.delete(tag));"));
        assert!(!module.contains("registerErrorCatalog"));
        assert!(!module.contains("bones.errors."));
        let files = generated(WIDGETS, PROTO).expect("generated");
        assert!(files["src/generated/index.ts"].contains(
            "export { FormatErrorOptionError, formatError, loadErrorCatalog } from \"./catalogs.js\";"
        ));
        assert!(files.contains_key("src/generated/error-catalogs/loaders.generated.ts"));
    }

    #[test]
    fn the_catalogs_of_a_crate_are_the_platform_ones_and_those_in_its_catalogs_errors_directory() {
        let none = scratch("no-catalogs");
        let bare = Catalogs::of(&none).expect("catalogs");
        assert!(bare.platform.iter().any(|(locale, _)| locale == "en"));
        assert!(bare.service.is_empty());
        let home = scratch("catalogs");
        let dir = home.join("catalogs").join("errors");
        std::fs::create_dir_all(&dir).expect("a directory");
        std::fs::write(dir.join("fr.json"), "{}").expect("a catalog");
        std::fs::write(dir.join("en.json"), "{}").expect("a catalog");
        std::fs::write(dir.join("fr.sources.json"), "{}").expect("a sidecar");
        std::fs::write(dir.join("notes.txt"), "x").expect("a note");
        let found = Catalogs::of(&home).expect("catalogs");
        assert_eq!(
            found.service,
            vec![
                ("en".to_owned(), "{}".to_owned()),
                ("fr".to_owned(), "{}".to_owned())
            ]
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
        std::fs::create_dir_all(dir.join("en.json")).expect("a directory named like a catalog");
        assert!(Catalogs::of(&home).is_err());
    }

    fn init_of_package() -> String {
        generated(WIDGETS, PROTO)
            .expect("generated")
            .remove("src/generated/init.ts")
            .expect("init.ts")
    }

    #[test]
    fn init_hashes_the_module_only_when_the_run_collects_evidence() {
        let init = init_of_package();
        let gate = init
            .find("const directory = evidenceDirectory();")
            .expect("the gate reads the evidence directory");
        let plain = init[gate..]
            .find("if (directory === undefined) {\n    await initGlue({ module_or_path: input });\n    ready = true;\n    return;\n  }")
            .expect("no evidence: the module streams as it is");
        let hashed = init[gate..]
            .find("await recordProvenance(directory, bytes);")
            .expect("evidence: the module is checked");
        assert!(
            plain < hashed,
            "the unhashed path returns before any hashing"
        );
        assert!(init.contains(
            "return (globalThis as Host).process?.env?.BREFWIZ_SDK_EVIDENCE || undefined;"
        ));
        assert_eq!(
            init.matches("subtle.digest").count(),
            1,
            "the one hash is inside recordProvenance"
        );
        let record = init
            .find("async function recordProvenance")
            .expect("record");
        let digest = init.find("subtle.digest").expect("digest");
        let load = init.find("export const init = lazyOnce").expect("init");
        assert!(record < digest && digest < load);
    }

    #[test]
    fn init_refuses_a_module_that_is_not_the_stamped_one_before_loading_it() {
        let init = init_of_package();
        let stamp = "ab".repeat(32);
        assert!(init.contains(
            "if (wasmSha256 !== WASM_SHA256) {\n    throw new Error(`the wasm module is ${wasmSha256}, not the stamped ${WASM_SHA256}`);\n  }"
        ));
        assert!(init.contains(&format!("const WASM_SHA256 = \"{stamp}\";")));
        let check = init.find("wasmSha256 !== WASM_SHA256").expect("check");
        let write = init.find("fs.appendFile").expect("provenance line");
        assert!(check < write, "nothing is recorded for a refused module");
        let verified = init
            .find("await recordProvenance(directory, bytes);")
            .expect("verified");
        let load = init
            .find("await initGlue({ module_or_path: bytes });")
            .expect("loaded");
        assert!(verified < load, "the module loads only once it matched");
        assert!(init.contains("wasmSha256,\n  });"));
        assert!(init.contains("schema: \"api-bones.sdk-provenance/v1\""));
    }

    #[test]
    fn init_hashes_the_bytes_it_loads_for_a_url_input_and_a_buffer_input_alike() {
        let init = init_of_package();
        assert!(init.contains(
            "const bytes = input instanceof URL ? new Uint8Array(await (await globalThis.fetch(input)).arrayBuffer()) : new Uint8Array(input);"
        ));
    }

    #[test]
    fn the_wrapper_speaks_boundary_two() {
        assert_eq!(WRAPPER_BOUNDARY, 3);
    }

    #[test]
    fn an_args_message_the_descriptor_set_lacks_is_refused_by_name() {
        let proto = PROTO.replace("message GetWidgetArgs", "message Renamed");
        let message = refused(WIDGETS, &proto);
        assert!(
            message.contains("`t.v1.GetWidgetArgs` is missing from the descriptor set"),
            "{message}"
        );
    }

    #[test]
    fn an_export_taking_its_message_whole_binds_every_field_of_the_message() {
        let source = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl Widgets {
    #[export(sync)]
    pub fn bounds(&self, request: generated::t::v1::BoundsArgs) -> String { body() }
}
"#;
        let client = generated(source, PROTO)
            .expect("generated")
            .remove("src/generated/client.ts")
            .expect("client.ts");
        assert!(
            client.contains("  bounds(low: number, high: number): string {"),
            "{client}"
        );
        assert!(
            client.contains("create(BoundsArgsSchema, { low, high })"),
            "{client}"
        );
    }

    #[test]
    fn an_args_message_whose_fields_are_not_the_parameters_is_refused() {
        let source = WIDGETS.replace(
            "pub async fn watch(&self, from: String)",
            "pub async fn watch(&self, other: String, extra: String)",
        );
        let source = source.replace(
            "#[export]\n    pub async fn watch",
            "#[export(args = generated::t::v1::WrongArgs)]\n    pub async fn watch",
        );
        let message = refused(&source, PROTO);
        assert!(message.contains("`watch`"), "{message}");
        assert!(message.contains("the message declares fields"), "{message}");
    }

    #[test]
    fn a_zero_parameter_export_arrives_as_the_empty_message() {
        let source = WIDGETS.replace(
            "#[export]\n    pub async fn ping",
            "#[export(args = generated::t::v1::NoFields)]\n    pub async fn ping",
        );
        let message = refused(&source, PROTO);
        assert!(message.contains("`google.protobuf.Empty`"), "{message}");
    }

    #[test]
    fn a_parameter_may_not_take_a_name_the_call_context_owns() {
        let source = WIDGETS.replace(
            "pub async fn ping(&self)",
            "pub async fn ping(&self, signal: String)",
        );
        let source = source.replace(
            "#[export]\n    pub async fn ping",
            "#[export(args = generated::t::v1::SignalArgs)]\n    pub async fn ping",
        );
        let message = refused(&source, PROTO);
        assert!(message.contains("parameter `signal`"), "{message}");
        for name in ["prefetch", "cache", "traceparent", "tracestate", "baggage"] {
            assert!(RESERVED.contains(&name), "{name}");
        }
    }

    #[test]
    fn a_result_message_the_descriptor_set_lacks_is_refused() {
        let proto = PROTO.replace("message Tick { int64 at = 1; }", "");
        let message = refused(WIDGETS, &proto);
        assert!(message.contains("`t.v1.Tick` is missing"), "{message}");
    }

    #[test]
    fn a_list_or_batch_of_scalars_is_refused() {
        let item = Wire::Wrapper(Wrapper::String);
        let contract = testkit::compile(PROTO);
        let mut imports = Imports::default();
        let message = item_of(&contract, &mut imports, &item, "`names`")
            .expect_err("refused")
            .to_string();
        assert!(message.contains("a generated message, not `google.protobuf.StringValue`"));
    }

    #[test]
    fn a_wrapper_result_is_unwrapped_and_a_well_known_message_is_kept() {
        let contract = testkit::compile(PROTO);
        let mut imports = Imports::default();
        let cases = [
            (Wrapper::Bool, "boolean", "BoolValueSchema"),
            (Wrapper::Int32, "number", "Int32ValueSchema"),
            (Wrapper::UInt32, "number", "UInt32ValueSchema"),
            (Wrapper::Double, "number", "DoubleValueSchema"),
            (Wrapper::Int64, "bigint", "Int64ValueSchema"),
            (Wrapper::UInt64, "bigint", "UInt64ValueSchema"),
            (Wrapper::String, "string", "StringValueSchema"),
            (Wrapper::Bytes, "Uint8Array", "BytesValueSchema"),
        ];
        for (wrapper, ty, schema) in cases {
            let (found, read) = decoded(&contract, &mut imports, &Wire::Wrapper(wrapper), "b")
                .expect("decoded")
                .expect("a value");
            assert_eq!(found, ty);
            assert_eq!(read, format!("fromBinary({schema}, b).value"));
        }
        for (wrapper, name) in [
            (Wrapper::Timestamp, "Timestamp"),
            (Wrapper::Duration, "Duration"),
        ] {
            let (found, read) = decoded(&contract, &mut imports, &Wire::Wrapper(wrapper), "b")
                .expect("decoded")
                .expect("a value");
            assert_eq!(found, name);
            assert_eq!(read, format!("fromBinary({name}Schema, b)"));
        }
        assert!(
            decoded(&contract, &mut imports, &Wire::Empty, "b")
                .expect("decoded")
                .is_none()
        );
    }

    const OPTIONED: &str = r#"
#[client(surface = "s")]
impl A {
    pub fn from_host(base_url: String, host: JsValue, options: generated::t::v1::WidgetsOptions) -> Result<Self, Error> { body() }
    #[export]
    pub async fn ping(&self) -> Result<(), Error> { body() }
}
#[client(surface = "s")]
impl B {
    pub fn from_host(base_url: String, host: JsValue, options: generated::t::v1::OtherOptions) -> Result<Self, Error> { body() }
    #[export]
    pub async fn pong(&self) -> Result<(), Error> { body() }
}
#[client(surface = "s")]
impl C {
    pub fn from_host(base_url: String, host: JsValue) -> Result<Self, Error> { body() }
}
"#;

    #[test]
    fn the_entry_options_are_the_union_of_the_options_of_every_client() {
        let files = generated(OPTIONED, PROTO).expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(client.contains(
            "export interface SvcSdkOptions {\n  /** The server's address; the page's own origin when omitted. */\n  readonly baseUrl?: string;\n  readonly tenant?: string;\n  readonly retries?: bigint;\n}"
        ));
    }

    #[test]
    fn each_client_sends_only_its_own_options_message() {
        let files = generated(OPTIONED, PROTO).expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(client.contains(
            "a: new A(svc__A.svc__A__new(baseUrl, host, toBinary(WidgetsOptionsSchema, create(WidgetsOptionsSchema, { tenant: opts?.tenant, retries: opts?.retries })), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
        ));
        assert!(client.contains(
            "b: new B(svc__B.svc__B__new(baseUrl, host, toBinary(OtherOptionsSchema, create(OtherOptionsSchema, { tenant: opts?.tenant })), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
        ));
        assert!(client.contains(
            "c: new C(svc__C.svc__C__new(baseUrl, host, new Uint8Array(0), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
        ));
    }

    #[test]
    fn each_client_opens_alone_with_the_options_of_the_entry() {
        let files = generated(OPTIONED, PROTO).expect("generated");
        let client = &files["src/generated/client.ts"];
        assert!(client.contains(
            "  static open(session: SdkSession, opts?: SvcSdkOptions): B {\n    loaded();\n    const baseUrl = opts?.baseUrl ?? pageOrigin();"
        ));
        assert!(client.contains(
            "      return new B(svc__B.svc__B__new(baseUrl, host, toBinary(OtherOptionsSchema, create(OtherOptionsSchema, { tenant: opts?.tenant })), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY));"
        ));
        assert!(
            files["api-surface.d.ts"]
                .contains("  static open(session: SdkSession, opts?: SvcSdkOptions): B;")
        );
    }

    #[test]
    fn one_option_with_two_types_is_refused() {
        let source = OPTIONED.replace("OtherOptions", "MismatchOptions");
        let message = refused(&source, PROTO);
        assert!(
            message.contains("option `tenant` of `B` is `bigint`"),
            "{message}"
        );
        assert!(
            message.contains("another client takes it as `string`"),
            "{message}"
        );
    }

    #[test]
    fn an_option_may_not_take_the_name_of_the_base_address() {
        let source = OPTIONED.replace("OtherOptions", "BaseOptions");
        let message = refused(&source, PROTO);
        assert!(
            message.contains("option `BaseOptions.base_url` names the server's address"),
            "{message}"
        );
        assert!(message.contains("the options of `B`"), "{message}");
    }

    #[test]
    fn an_option_that_carries_transport_trust_is_refused() {
        let source = OPTIONED.replace("OtherOptions", "TrustOptions");
        let message = refused(&source, PROTO);
        assert!(message.contains("`TrustOptions.ca_pem`"), "{message}");
    }

    #[test]
    fn an_options_message_the_descriptor_set_lacks_is_refused() {
        let proto = PROTO.replace("message OtherOptions { string tenant = 1; }", "");
        let message = refused(OPTIONED, &proto);
        assert!(
            message.contains("`t.v1.OtherOptions` is missing"),
            "{message}"
        );
    }

    #[test]
    fn a_client_left_with_no_export_of_a_listed_surface_is_not_emitted() {
        let browser = "\n#[client(surface = \"t\", proto = generated::t::v1)]\nimpl Browser {\n    #[export]\n    pub async fn ping(&self) -> Result<(), Error> { body() }\n}\n";
        let model = model_of(&format!("{WIDGETS}{browser}"));
        let mut package = package_for(false);
        package.spec = spec_of(&model);
        package.spec.unlisted.insert("t".to_owned());
        package.wasm_sha256 = "ab".repeat(32);
        let files: BTreeMap<String, String> = generate(&model, &package, &testkit::compile(PROTO))
            .expect("generated")
            .into_iter()
            .collect();
        let client = &files["src/generated/client.ts"];
        assert!(client.contains("export class Widgets {"), "{client}");
        assert!(!client.contains("Browser"), "{client}");
        assert!(!client.contains("browser"), "{client}");
        assert!(!files["l2-methods.json"].contains("Browser"));
        assert!(!files["api-surface.d.ts"].contains("Browser"));
        assert!(!files["src/generated/index.ts"].contains("Browser"));
    }

    #[test]
    fn one_method_name_on_two_types_declares_one_options_type_per_type() {
        let gadgets = "\n#[client(surface = \"s\", proto = generated::t::v1)]\nimpl Gadgets {\n    #[export]\n    pub async fn get_widget(&self, id: String, label: Option<String>) -> Result<generated::t::v1::Widget, Error> { body() }\n}\n";
        let model = model_of(&format!("{WIDGETS}{gadgets}"));
        let mut package = package_for(false);
        package.spec = spec_of(&model);
        let on_s = package.spec.endpoints.entry("s".to_owned()).or_default();
        on_s.insert(
            "t.v1.W/get_widget".to_owned(),
            vec![
                "Widgets.get_widget".to_owned(),
                "Gadgets.get_widget".to_owned(),
            ],
        );
        package.wasm_sha256 = "ab".repeat(32);
        let files: BTreeMap<String, String> = generate(&model, &package, &testkit::compile(PROTO))
            .expect("generated")
            .into_iter()
            .collect();
        let client = &files["src/generated/client.ts"];
        for ty in ["Widgets", "Gadgets"] {
            assert!(
                client.contains(&format!(
                    "export type {ty}GetWidgetOptions = CallOptions & {{"
                )),
                "{client}"
            );
            assert!(
                client.contains(&format!("opts?: {ty}GetWidgetOptions): Promise<Widget>")),
                "{client}"
            );
        }
        assert!(!client.contains("export type GetWidgetOptions"), "{client}");
    }

    #[test]
    fn an_async_export_no_l2_methods_entry_lists_is_refused() {
        let model = model_of(WIDGETS);
        let mut package = package_for(false);
        package.spec = spec_of(&model);
        let document = l2_methods(&model, &package.spec, "svc", "c", "@x/y").expect("document");
        let mut trimmed = document.clone();
        trimmed.methods.retain(|m| !m.export.ends_with("__ping"));
        let contract = testkit::compile(PROTO);
        let message = match client_ts(&model, &package, &trimmed, &contract, "c") {
            Err(refused) => refused.to_string(),
            Ok(_) => panic!("an unlisted export is refused"),
        };
        assert!(message.contains("svc__Widgets__ping"), "{message}");
    }

    #[test]
    fn a_nested_message_is_imported_under_its_protobuf_es_name() {
        let contract = testkit::compile(
            "syntax = \"proto3\";\npackage t.v1;\nmessage Outer { message Inner { string a = 1; } }\n",
        );
        let mut imports = Imports::default();
        let inner = contract.message("t.v1.Outer.Inner").expect("message");
        assert_eq!(imports.message(&inner), "Outer_Inner");
        let lines = imports.lines("./", false);
        assert!(lines.contains("type Outer_Inner"), "{lines}");
        assert!(lines.contains("Outer_InnerSchema"), "{lines}");
    }

    #[test]
    fn the_package_prefix_resolves_a_name_two_messages_share() {
        let contract = testkit::compile(
            "syntax = \"proto3\";\npackage a.v1;\nmessage Item { string a = 1; }\nmessage Holder { string b = 1; }\n",
        );
        let other = testkit::compile(
            "syntax = \"proto3\";\npackage b.v1;\nmessage Item { string a = 1; }\n",
        );
        let mut imports = Imports::default();
        let first = imports.message(&contract.message("a.v1.Item").expect("a"));
        let second = imports.message(&other.message("b.v1.Item").expect("b"));
        assert_eq!(first, "Item");
        assert_eq!(second, "b_v1_Item");
        assert_eq!(
            imports.message(&contract.message("a.v1.Item").expect("a")),
            "Item"
        );
    }

    #[test]
    fn the_errors_module_names_the_codes_of_each_error_type() {
        let model = model_of(
            r#"#[error(emitter = "w")]
            pub enum WidgetError {
                #[error(code = "GONE", platform = "NOT_FOUND")] Gone,
                #[error(code = "BUSY", platform = "CONFLICT")] Busy,
            }"#,
        );
        let errors = errors_ts(
            &error_codes(&model, &testkit::contract(), "svc").expect("codes"),
            "MIT",
        );
        assert!(
            errors
                .contains("export { BonesError, PageError, isCursorRejected, sourceRefusal } from")
        );
        for wanted in [
            "export type WidgetErrorCode = \"GONE\" | \"BUSY\";",
            "import { BonesError } from",
            "export function widgetErrorCodeOf(error: unknown): WidgetErrorCode | undefined {",
            "error.emitter !== \"w\") return undefined;",
            "return ([\"GONE\", \"BUSY\"] as const).find((code) => code === carried);",
        ] {
            assert!(errors.contains(wanted), "{wanted}\n{errors}");
        }
    }

    #[test]
    fn a_schema_is_named_for_its_message_and_qualified_when_a_global_has_that_name() {
        assert_eq!(schema_name("contract.sdk.v1.Widget"), "WidgetSchema");
        assert_eq!(
            schema_name("contract.sdk.v1.Number"),
            "contract_sdk_v1_NumberSchema"
        );
        assert_eq!(schema_name("Bare"), "BareSchema");
    }
}

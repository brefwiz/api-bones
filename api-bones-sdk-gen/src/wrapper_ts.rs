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

use anyhow::{Context, anyhow, ensure};
use api_bones_sdk_model::{
    Client, Export, HandleKind, L2Methods, Model, Return, Shape, SpecL2Methods, Wire, Wrapper,
    export_name, l2_methods, typescript_name,
};
use prost_reflect::{FieldDescriptor, Kind, MessageDescriptor};

use crate::wrapper_common::{
    Contract, bound_fields, header, lower_first, merge_option, option_fields, pascal,
    service_pascal,
};
use crate::wrapper_files::File;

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
    /// The registry the in-tree runtime package publishes to; a published
    /// wrapper publishes to the same one.
    pub(crate) registry: Option<String>,
    /// The `sdk_surfaces` the exports name, and each endpoint's Rust methods.
    pub(crate) spec: SpecL2Methods,
    /// The surfaces whose typescript targets list the package, each with the
    /// endpoints its `l2_methods` names.
    pub(crate) listed: BTreeMap<String, Vec<String>>,
    /// The SHA-256 of the optimised wasm module, which `init.ts` states: the
    /// build stamps it, so a wrapper written without a module carries none.
    pub(crate) wasm_sha256: String,
    /// The error catalogs the package registers when it loads.
    pub(crate) catalogs: Catalogs,
}

/// The `(locale, json)` error catalogs a package registers with the runtime,
/// so `formatError` renders text without any setup by the app.
#[derive(Default)]
pub(crate) struct Catalogs {
    /// The platform's own `bones` catalogs.
    pub(crate) platform: Vec<(String, String)>,
    /// The Layer 2 crate's own catalogs, one file per locale in its `catalogs`
    /// directory; each key names its emitter.
    pub(crate) service: Vec<(String, String)>,
}

impl Catalogs {
    /// The platform catalogs and those in `<krate>/catalogs`, when it has them.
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
        let dir = krate.join("catalogs");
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

/// Every file of the package, in path order.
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
    let document = l2_methods(
        model,
        &package.spec,
        &package.service,
        &package.crate_name,
        &package.name,
    )?;
    let glue = package.crate_name.replace('-', "_");
    let rendered = client_ts(model, package, &document, contract, &glue)?;
    let mut files = vec![
        (
            "package.json".to_owned(),
            manifest(package, &glue, &package.runtime),
        ),
        ("tsconfig.json".to_owned(), tsconfig()),
        ("l2-methods.json".to_owned(), document.to_json()),
        (format!("{SOURCE_DIR}/types.ts"), types_ts(&package.license)),
        (
            format!("{SOURCE_DIR}/errors.ts"),
            errors_ts(model, &package.license),
        ),
        (format!("{SOURCE_DIR}/init.ts"), init_ts(package, &glue)),
        (format!("{SOURCE_DIR}/catalogs.ts"), catalogs_ts(package)?),
        (format!("{SOURCE_DIR}/pages.ts"), pages_ts(&package.license)),
        (format!("{SOURCE_DIR}/client.ts"), rendered.client.clone()),
        (
            format!("{SOURCE_DIR}/index.ts"),
            index_ts(model, &rendered, &package.license),
        ),
        (
            SURFACE_FILE.to_owned(),
            surface_dts(&rendered, &package.license),
        ),
    ];
    files.sort();
    Ok(files)
}

/// The npm name of the runtime package every wrapper imports.
pub(crate) const RUNTIME_PACKAGE: &str = "@brefwiz/api-bones-sdk-runtime";

/// The lowest runtime release the emitted code runs against. Raised when the
/// emitted code uses a runtime export a lower release lacks.
pub(crate) const RUNTIME_FLOOR: &str = "0.5.0";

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
    let link = relative(&resolved(out)?, &resolved(&home)?);
    let spelled: Vec<_> = link
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    Ok((format!("file:{}", spelled.join("/")), registry))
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

/// The manifest of the package. The runtime is a peer dependency, so the app
/// and the wrapper share one runtime instance. Built inside the api-bones tree
/// (`runtime` is a `file:` link) the link is a dev dependency and the peer range
/// is the floor release. Private exactly when the Layer 2 crate does not
/// publish; a published package publishes to the registry its runtime does,
/// with the access its license allows (see `access`).
fn manifest(package: &Package, glue: &str, runtime: &str) -> String {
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
    let entry = "./dist/generated-l2/index.js";
    let types = "./dist/generated-l2/index.d.ts";
    let exports = serde_json::json!({ ".": { "types": types, "import": entry } });
    let mut document = serde_json::json!({
        "name": package.name,
        "version": WRAPPER_PLACEHOLDER_VERSION,
        "license": package.license,
        "type": "module",
        "main": entry,
        "types": types,
        "files": published_files(&exports),
        "exports": exports,
        "scripts": { "build": format!("tsc -p tsconfig.json && node -e \"const fs=require('fs');for (const f of ['{glue}.js','{glue}_bg.wasm']) fs.copyFileSync('{SOURCE_DIR}/'+f,'dist/generated-l2/'+f)\"") },
        "dependencies": dependencies,
        "peerDependencies": { (RUNTIME_PACKAGE): peer },
        "devDependencies": dev
    });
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

fn tsconfig() -> String {
    format!(
        "{{\n  \"compilerOptions\": {{\n    \"target\": \"ES2022\",\n    \"module\": \"ES2022\",\n    \"moduleResolution\": \"bundler\",\n    \"strict\": true,\n    \"declaration\": true,\n    \"skipLibCheck\": true,\n    \"rootDir\": \"{SOURCE_DIR}\",\n    \"outDir\": \"dist/generated-l2\",\n    \"types\": [\"node\"]\n  }},\n  \"include\": [\"{SOURCE_DIR}/**/*.ts\"]\n}}\n"
    )
}

/// The `bones.sdk.v1` boundary version this generator's output speaks. The
/// core refuses a wrapper stamped for another one; a test pins it to the core's
/// `BOUNDARY`.
pub(crate) const WRAPPER_BOUNDARY: u32 = 1;

/// The directory of the protobuf-es output inside [`SOURCE_DIR`]; the imports
/// of every message point into it.
pub(crate) const PROTO_DIR: &str = "proto";

/// Names a call option may not take: they are the per-call context every
/// method already carries, or a local the generated body owns.
const RESERVED: [&str; 8] = [
    "signal",
    "prefetch",
    "cache",
    "traceparent",
    "tracestate",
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

/// What one TypeScript module imports from protobuf-es output.
#[derive(Default)]
struct Imports {
    /// Each message or enum by full name: its file, its protobuf-es name and
    /// the name it is imported as.
    named: BTreeMap<String, Imported>,
    /// The names taken, and by which full name.
    taken: BTreeMap<String, String>,
    /// The messages whose fields were walked for enums.
    walked: BTreeSet<String>,
    /// A name two different protobuf types would both be imported as.
    ambiguous: Vec<String>,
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
        self.add(
            value.full_name(),
            value.package_name(),
            value.parent_file().name(),
            false,
            true,
        )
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

    /// Two protobuf types imported under one name are refused.
    fn unambiguous(&self) -> anyhow::Result<()> {
        ensure!(
            self.ambiguous.is_empty(),
            "the signatures name types that would share an import name: {}",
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

/// `name`, or `name as alias` when the two differ.
fn spell(name: &str, alias: &str) -> String {
    if name == alias {
        name.to_owned()
    } else {
        format!("{name} as {alias}")
    }
}

/// The module specifier of the protobuf-es output of the proto file `file`:
/// the well-known types live in the protobuf-es package, every other file
/// under [`PROTO_DIR`] of `base`.
fn proto_specifier(file: &str, base: &str) -> String {
    if file.starts_with("google/protobuf/") {
        "@bufbuild/protobuf/wkt".to_owned()
    } else {
        format!(
            "{base}{PROTO_DIR}/{}_pb.js",
            file.strip_suffix(".proto").unwrap_or(file)
        )
    }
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
    /// The TypeScript name: the field's camel case name.
    name: String,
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
    let (_, fields) = bound_fields(contract, export, &RESERVED)?;
    Ok(fields
        .iter()
        .map(|field| Arg {
            ty: field_ts(imports, field),
            list: field.is_list(),
            optional: field
                .field_descriptor_proto()
                .proto3_optional
                .unwrap_or(false),
            name: field.json_name().to_owned(),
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
    let name = imports.message(&contract.message(wire.full_name())?);
    let read = format!("fromBinary({name}Schema, {bytes})");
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
) -> anyhow::Result<String> {
    ensure!(
        matches!(item, Wire::Message(_)),
        "{at}: a list or batch yields a generated message, not `{}`",
        item.full_name()
    );
    Ok(imports.message(&contract.message(item.full_name())?))
}

/// The TypeScript type of the options `export` takes: its call options
/// (list options for a list) and the optional fields of its args. The second
/// value is the declaration of a named options type, when there are optional
/// fields to name.
fn options_type(export: &Export, args: &[Arg]) -> (String, Option<String>) {
    let list = is_list(export);
    let base = if list { "ListOptions" } else { "CallOptions" };
    let own: Vec<&Arg> = args
        .iter()
        .filter(|arg| arg.optional && !(list && arg.name == "pageSize"))
        .collect();
    if own.is_empty() {
        return (base.to_owned(), None);
    }
    let name = format!("{}Options", pascal(&typescript_name(&export.method)));
    let mut text = format!("export type {name} = {base} & {{\n");
    for arg in own {
        let _ = writeln!(text, "  readonly {}?: {};", arg.name, arg.ty);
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
                format!("{0}: [...{0}]", arg.name)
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

/// The TypeScript method for `export`, indented as a class member. `receiver`
/// is what the wasm export is read off: `this.#wasm` for a method, the glue
/// class for a static export.
///
/// # Errors
///
/// As [`args_of`], and a list or batch item that is not a generated message.
fn method_ts(
    contract: &Contract,
    imports: &mut Imports,
    export: &Export,
    receiver: &str,
    wasm_name: &str,
) -> anyhow::Result<Method> {
    let name = typescript_name(&export.method);
    let args = args_of(contract, imports, export)?;
    let (opts_ty, declaration) = options_type(export, &args);
    let schema = format!(
        "{}Schema",
        imports.message(&contract.message(args_name(export))?)
    );
    let request = request_ts(export, &schema, &args);
    let mut params: Vec<String> = args
        .iter()
        .filter(|arg| !in_options(export, arg))
        .map(|arg| format!("{}: {}", arg.name, arg.ty))
        .collect();
    if !export.sync || declaration.is_some() {
        params.push(format!("opts?: {opts_ty}"));
    }
    let params = params.join(", ");
    let at = format!("`{}`", export.method);
    let call = format!("{receiver}.{wasm_name}");
    let ctx = "const ctx = callCtx(opts?.signal);\n    ";
    let tail = "request, ctx.traceparent, ctx.tracestate, ctx.signal";
    let guard = "    } catch (rejection) {\n      throw mapError(rejection);\n    }\n  }\n";
    let (ret, text) = match &export.ret {
        Return::Handle { kind, item } => {
            let item_ty = item_of(contract, imports, item, &at)?;
            match kind {
                HandleKind::List => (
                    format!("ListCall<{item_ty}>"),
                    format!(
                        "  {name}({params}): ListCall<{item_ty}> {{\n    {ctx}const request = {request};\n    return listCall<{item_ty}>({{\n      walk: {call}({tail}),\n      prefetch: opts?.prefetch,\n      decodePage: (delivered) => decodePage(delivered, {item_ty}Schema),\n      mapError,\n      sink,\n    }});\n  }}\n"
                    ),
                ),
                HandleKind::Stream => (
                    format!("AsyncIterable<{item_ty}>"),
                    format!(
                        "  {name}({params}): AsyncIterable<{item_ty}> {{\n    {ctx}const request = {request};\n    return iterableOf<{item_ty}>(\n      () => {call}({tail}),\n      (bytes) => fromBinary({item_ty}Schema, bytes),\n      mapError,\n    );\n  }}\n"
                    ),
                ),
                HandleKind::Batch => (
                    format!("AsyncIterable<BatchItem<{item_ty}>[]>"),
                    format!(
                        "  {name}({params}): AsyncIterable<BatchItem<{item_ty}>[]> {{\n    {ctx}const request = {request};\n    return iterableOf<BatchItem<{item_ty}>[]>(\n      () => {call}({tail}),\n      (bytes) => decodeBatchChunk(bytes, {item_ty}Schema),\n      mapError,\n    );\n  }}\n"
                    ),
                ),
            }
        }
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
        Return::Value(wire) | Return::Result { ok: wire, .. } => {
            let (ty, body) = match decoded(contract, imports, wire, "bytes")? {
                Some((ty, expr)) => (
                    ty,
                    format!("const bytes = {call}(request);\n      return {expr};"),
                ),
                None => ("void".to_owned(), format!("{call}(request);")),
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
                "  {name}({params}): void {{\n    const request = {request};\n    try {{\n      {call}(request);\n{guard}"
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
/// through `loaded()`, which refuses a caller that has not awaited `init()`.
fn free_function(method: &Method) -> (String, String) {
    let body: String = method
        .text
        .lines()
        .map(|line| format!("{}\n", line.strip_prefix("  ").unwrap_or(line)))
        .collect();
    let text = format!("\n/** {STATIC_DOC} */\nexport function {body}");
    let signature = format!(
        "\n/** {STATIC_DOC} */\nexport declare function {};\n",
        method.signature.trim().trim_end_matches(';')
    );
    (text, signature)
}

/// The sentence every static export documents.
const STATIC_DOC: &str =
    "Callable once `init()` has resolved; throws `SdkNotInitializedError` before.";

/// The identifiers `client.ts` and the entry of the package already use, which
/// a static export cannot take.
const TAKEN: [&str; 24] = [
    "init",
    "sdkBuildInfo",
    "loaded",
    "SdkNotInitializedError",
    "glue",
    "sink",
    "mapError",
    "create",
    "fromBinary",
    "toBinary",
    "callCtx",
    "decodeBatchChunk",
    "decodePage",
    "hostOf",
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
    entry: String,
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
    let mut imports = Imports::default();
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
    let mut free = String::new();
    let mut surface_free = String::new();
    let mut functions: Vec<String> = Vec::new();
    let mut taken: BTreeSet<String> = TAKEN.iter().map(|name| (*name).to_owned()).collect();
    taken.insert(entry.clone());
    taken.extend(
        model
            .clients
            .iter()
            .filter(|client| !client.module)
            .map(|client| client.ty.clone()),
    );
    for client in &model.clients {
        let ty = &client.ty;
        let class = wasm_class(package, client)?;
        let mut members = String::new();
        let mut surface_members = String::new();
        for export in &client.exports {
            let wasm_name = export_name(&package.service, ty, &export.method)?;
            if !export.sync && !listed.contains(wasm_name.as_str()) {
                return Err(anyhow!("`{wasm_name}` is not in l2-methods"));
            }
            let is_static = export.shape != Shape::Method;
            let receiver = if is_static {
                format!("loaded().{class}")
            } else {
                "this.#wasm".to_owned()
            };
            let method = method_ts(contract, &mut imports, export, &receiver, &wasm_name)?;
            if let Some((name, text)) = &method.options {
                declarations.push_str(text);
                declarations.push('\n');
                declared.push(name.clone());
            }
            if is_static {
                let name = typescript_name(&export.method);
                ensure!(
                    taken.insert(name.clone()),
                    "the static export `{}` is the TypeScript function `{name}`, which the package \
                     already exports or `client.ts` already uses",
                    export.method
                );
                let (text, signature) = free_function(&method);
                free.push_str(&text);
                surface_free.push_str(&signature);
                functions.push(name);
            } else {
                members.push('\n');
                members.push_str(&method.text);
                surface_members.push_str(&method.signature);
            }
        }
        if client.module {
            continue;
        }
        let _ = write!(
            classes,
            "\nexport class {ty} {{\n  readonly #wasm: glue.{class};\n\n  /** Built by `{entry}`; not for callers. */\n  constructor(wasm: glue.{class}) {{\n    this.#wasm = wasm;\n  }}\n"
        );
        let _ = write!(
            surface_classes,
            "\nexport declare class {ty} {{\n  private constructor();\n"
        );
        classes.push_str(&members);
        surface_classes.push_str(&surface_members);
        classes.push_str("}\n");
        surface_classes.push_str("}\n");
        let _ = writeln!(fields, "  readonly {}: {ty};", lower_first(ty));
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
        let _ = writeln!(
            construct,
            "      {}: new {ty}(wasm.{class}.{class}__new(baseUrl, hostOf(session, sink), {options}, WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),",
            lower_first(ty)
        );
    }
    let mut options_decl = format!(
        "/** What the entry takes besides the session: the server's address and the options of its clients. */\nexport interface {options_ty} {{\n  /** The server's address; the page's own origin when omitted. */\n  readonly baseUrl?: string;\n"
    );
    for (name, ty) in &union {
        let _ = writeln!(options_decl, "  readonly {name}?: {ty};");
    }
    options_decl.push_str("}\n");
    let sdk_decl = format!(
        "/** Every client of the service, opened from one session. */\nexport interface {sdk} {{\n{fields}}}\n"
    );
    let entry_fn = format!(
        "\n/** Opens every client of the service as `session` says, each with its own host; the base address is the page's own origin when omitted. */\nexport async function {entry}(session: SdkSession, opts?: {options_ty}): Promise<{sdk}> {{\n  const baseUrl = opts?.baseUrl ?? pageOrigin();\n  const wasm = await init();\n  try {{\n    return {{\n{construct}    }};\n  }} catch (rejection) {{\n    throw mapError(rejection);\n  }}\n}}\n"
    );
    let mut client = header(&package.license);
    client.push_str(
        "import { create, fromBinary, toBinary } from \"@bufbuild/protobuf\";\nimport {\n  callCtx,\n  decodeBatchChunk,\n  decodePage,\n  hostOf,\n  iterableOf,\n  JsSpanSink,\n  mapCallError,\n  pageOrigin,\n  RUNTIME_BOUNDARY,\n  type BatchItem,\n  type ListCall,\n  type SdkSession,\n} from \"@brefwiz/api-bones-sdk-runtime\";\n",
    );
    let init_names = if functions.is_empty() {
        "init, WRAPPER_BOUNDARY"
    } else {
        "init, loaded, WRAPPER_BOUNDARY"
    };
    let _ = writeln!(
        client,
        "import type * as glue from \"./{glue}.js\";\nimport {{ {init_names} }} from \"./init.js\";\nimport {{ listCall }} from \"./pages.js\";\nimport type {{ CallOptions, ListOptions }} from \"./types.js\";"
    );
    client.push_str(&imports.lines("./", false));
    client.push_str(
        "\nconst sink = new JsSpanSink();\n\nfunction mapError(rejection: unknown): unknown {\n  return mapCallError(rejection);\n}\n\n",
    );
    client.push_str(&declarations);
    client.push_str(&options_decl);
    client.push('\n');
    client.push_str(&sdk_decl);
    client.push_str(&classes);
    client.push_str(&free);
    client.push_str(&entry_fn);
    declared.push(options_ty.clone());
    declared.push(sdk.clone());
    imports.unambiguous()?;
    let surface = format!(
        "{declarations}{options_decl}\n{sdk_decl}{surface_classes}{surface_free}\nexport declare function {entry}(session: SdkSession, opts?: {options_ty}): Promise<{sdk}>;\n"
    );
    Ok(Rendered {
        client,
        imports,
        declared,
        surface,
        entry,
        functions,
    })
}

/// `api-surface.d.ts`: every client class with the signatures `client.ts`
/// implements, so a reader of the tracked surface sees the same parameter
/// and return types.
fn surface_dts(rendered: &Rendered, license: &str) -> String {
    let mut out = header(license);
    out.push_str(
        "import type { BatchItem, ListCall, SdkSession } from \"@brefwiz/api-bones-sdk-runtime\";\nimport type { MessageInitShape } from \"@bufbuild/protobuf\";\n",
    );
    let _ = writeln!(
        out,
        "import type {{ CallOptions, ListOptions }} from \"./{SOURCE_DIR}/types.js\";"
    );
    out.push_str(&rendered.imports.lines(&format!("./{SOURCE_DIR}/"), true));
    out.push('\n');
    out.push_str(&rendered.surface);
    out
}

fn index_ts(model: &Model, rendered: &Rendered, license: &str) -> String {
    let mut out = header(license);
    let mut names: Vec<&str> = model
        .clients
        .iter()
        .filter(|client| !client.module)
        .map(|client| client.ty.as_str())
        .collect();
    names.extend(rendered.functions.iter().map(String::as_str));
    names.push(&rendered.entry);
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
    out.push_str(&rendered.imports.reexports());
    out.push_str(
        "export * from \"./errors.js\";\nexport { init, SdkNotInitializedError, sdkBuildInfo } from \"./init.js\";\n",
    );
    out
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

fn errors_ts(model: &Model, license: &str) -> String {
    let mut out = header(license);
    out.push_str(
        "export { BonesError, PageError, isCursorRejected } from \"@brefwiz/api-bones-sdk-runtime\";\n",
    );
    for error in &model.errors {
        let codes: Vec<String> = error
            .variants
            .iter()
            .map(|variant| format!("\"{}\"", variant.code))
            .collect();
        let _ = write!(
            out,
            "\n/** The codes `{}` carries. */\nexport type {}Code = {};\n",
            error.name,
            error.name,
            codes.join(" | ")
        );
    }
    out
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

/// The module that registers the error catalogs with the runtime as it
/// loads: the platform's `bones` catalogs and the service's own, for every
/// platform locale, so `formatError` answers without setup. Only keys of the
/// form `<emitter>.errors.*` are written, the ones the runtime keeps; a service
/// catalog never speaks for `bones`.
fn catalogs_ts(package: &Package) -> anyhow::Result<String> {
    let mut slots: BTreeMap<(String, String), BTreeMap<String, String>> = BTreeMap::new();
    let sources = [
        (&package.catalogs.platform, true),
        (&package.catalogs.service, false),
    ];
    for (catalogs, platform) in sources {
        for (locale, json) in catalogs {
            if !api_bones_i18n::PLATFORM_LOCALES.contains(&locale.as_str()) {
                continue;
            }
            let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(json)
                .with_context(|| format!("the `{locale}` error catalog is not a JSON object"))?;
            for (key, value) in entries {
                let Some(text) = value.as_str() else { continue };
                let Some((emitter, _)) = key.split_once(".errors.") else {
                    continue;
                };
                if emitter.is_empty() || (emitter == "bones") != platform {
                    continue;
                }
                slots
                    .entry((emitter.to_owned(), locale.clone()))
                    .or_default()
                    .insert(key, text.to_owned());
            }
        }
    }
    let mut out = header(&package.license);
    out.push_str("import { registerErrorCatalog } from \"@brefwiz/api-bones-sdk-runtime\";\n");
    for ((emitter, locale), entries) in &slots {
        let _ = writeln!(
            out,
            "\nregisterErrorCatalog({}, {}, {{",
            json_string(emitter)?,
            json_string(locale)?
        );
        for (key, text) in entries {
            let _ = writeln!(out, "  {}: {},", json_string(key)?, json_string(text)?);
        }
        out.push_str("});\n");
    }
    Ok(out)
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
import initGlue, * as glue from "./@GLUE@.js";
import "./catalogs.js";

export type Glue = typeof glue;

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

let ready: Glue | undefined;

/** Thrown by a function that needs the wasm module before `init()` has resolved. */
export class SdkNotInitializedError extends Error {
  constructor() {
    super("the wasm module is not loaded: await init() before calling this function");
    this.name = "SdkNotInitializedError";
  }
}

/** The loaded wasm module, for the functions that run without a client. */
export function loaded(): Glue {
  if (ready === undefined) {
    throw new SdkNotInitializedError();
  }
  return ready;
}

/** Loads the wasm module once; concurrent callers share the one load. */
export const init = lazyOnce(async (): Promise<Glue> => {
  const input = await wasmInput(new URL("./@GLUE@_bg.wasm", import.meta.url));
  const directory = evidenceDirectory();
  if (directory === undefined) {
    await initGlue({ module_or_path: input });
    ready = glue;
    return glue;
  }
  const bytes = input instanceof URL ? new Uint8Array(await (await globalThis.fetch(input)).arrayBuffer()) : new Uint8Array(input);
  await recordProvenance(directory, bytes);
  await initGlue({ module_or_path: bytes });
  ready = glue;
  return glue;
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
        }
    }

    fn read_manifest(package: &Package, runtime: &str) -> serde_json::Value {
        serde_json::from_str(&manifest(package, "c", runtime)).expect("json")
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
                "import": "./dist/generated-l2/index.js"
            } },
            "files": ["dist"],
            "scripts": { "build": "tsc -p tsconfig.json && node -e \"const fs=require('fs');for (const f of ['c.js','c_bg.wasm']) fs.copyFileSync('src/generated/'+f,'dist/generated-l2/'+f)\"" },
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
                    "import": "./dist/generated-l2/index.js"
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
        assert!(tsconfig().contains("\"include\": [\"src/generated/**/*.ts\"]"));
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

    fn spec_of(model: &Model) -> SpecL2Methods {
        let mut spec = SpecL2Methods::default();
        spec.surfaces.insert("s".to_owned());
        spec.surfaces.insert("t".to_owned());
        let on_s = spec.endpoints.entry("s".to_owned()).or_default();
        for export in model.clients.iter().flat_map(|c| &c.exports) {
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
            "await this.#wasm.svc__Widgets__get_widget(request, ctx.traceparent, ctx.tracestate, ctx.signal)"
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
            "      await this.#wasm.svc__Widgets__ping(request, ctx.traceparent, ctx.tracestate, ctx.signal);"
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
            "walk: this.#wasm.svc__Widgets__list_numbers(request, ctx.traceparent, ctx.tracestate, ctx.signal),\n      prefetch: opts?.prefetch,\n      decodePage: "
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
            "const bytes = loaded().svc__Widgets.svc__Widgets__bounds(request);\n    return fromBinary(UInt32ValueSchema, bytes).value;"
        ));
        assert!(client.contains("export function shout(kind: string): string {"));
        assert!(client.contains("loaded().svc__text.svc__text__shout(request)"));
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
        assert!(client.contains("loaded().svc__Widgets.svc__Widgets__LIMIT(request)"));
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
    fn the_index_exports_the_static_functions_and_the_not_initialised_error() {
        let index = statics("src/generated/index.ts");
        assert!(
            index
                .contains("export { Widgets, limit, bounds, shout, svcSdk } from \"./client.js\";")
        );
        assert!(index.contains("SdkNotInitializedError"));
    }

    #[test]
    fn a_package_without_a_static_export_does_not_import_the_guard() {
        assert!(client().contains("import { init, WRAPPER_BOUNDARY } from \"./init.js\";"));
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
        let client = client();
        assert!(!client.contains("static create"));
        assert!(client.contains(
            "export async function svcSdk(session: SdkSession, opts?: SvcSdkOptions): Promise<SvcSdk> {"
        ));
        assert!(client.contains("const baseUrl = opts?.baseUrl ?? pageOrigin();"));
        assert!(!client.contains("const host ="));
        assert!(client.contains(
            "widgets: new Widgets(wasm.svc__Widgets.svc__Widgets__new(baseUrl, hostOf(session, sink), new Uint8Array(0), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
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
        assert!(init.contains("import \"./catalogs.js\";"));
        assert!(init.contains("await initGlue({ module_or_path: input });"));
        for placeholder in ["@GLUE@", "@CRATE@", "@VERSION@", "@SHA256@", "@BOUNDARY@"] {
            assert!(!init.contains(placeholder), "{placeholder}");
        }
    }

    #[test]
    fn the_catalogs_are_registered_with_the_runtime_when_the_module_loads() {
        let mut package = package_for(false);
        package.catalogs.platform = vec![
            (
                "en".to_owned(),
                r#"{"bones.errors.A.title":"a","bones.validation.X":"v","note":"n","bones.errors.N.title":1}"#.to_owned(),
            ),
            ("xx".to_owned(), r#"{"bones.errors.A.title":"x"}"#.to_owned()),
        ];
        package.catalogs.service = vec![(
            "fr".to_owned(),
            r#"{"svc.errors.B.title":"b \u00e9","bones.errors.A.title":"hijack",".errors.Z.title":"z"}"#.to_owned(),
        )];
        assert_eq!(
            catalogs_ts(&package).expect("catalogs"),
            "// SPDX-License-Identifier: MIT\n// Generated by api-bones-sdk-gen; do not edit.\nimport { registerErrorCatalog } from \"@brefwiz/api-bones-sdk-runtime\";\n\nregisterErrorCatalog(\"bones\", \"en\", {\n  \"bones.errors.A.title\": \"a\",\n});\n\nregisterErrorCatalog(\"svc\", \"fr\", {\n  \"svc.errors.B.title\": \"b \u{e9}\",\n});\n"
        );
        package.catalogs.service = vec![("fr".to_owned(), "[]".to_owned())];
        let refused = format!("{:#}", catalogs_ts(&package).expect_err("refused"));
        assert!(
            refused.contains("the `fr` error catalog is not a JSON object"),
            "{refused}"
        );
    }

    #[test]
    fn the_catalogs_of_a_crate_are_the_platform_ones_and_those_in_its_catalogs_directory() {
        let none = scratch("no-catalogs");
        let bare = Catalogs::of(&none).expect("catalogs");
        assert!(bare.platform.iter().any(|(locale, _)| locale == "en"));
        assert!(bare.service.is_empty());
        let home = scratch("catalogs");
        let dir = home.join("catalogs");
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
            .find("if (directory === undefined) {\n    await initGlue({ module_or_path: input });\n    ready = glue;\n    return glue;\n  }")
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
    fn the_wrapper_speaks_boundary_one() {
        assert_eq!(WRAPPER_BOUNDARY, 1);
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
        for name in ["prefetch", "cache", "traceparent", "tracestate"] {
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
            "a: new A(wasm.svc__A.svc__A__new(baseUrl, hostOf(session, sink), toBinary(WidgetsOptionsSchema, create(WidgetsOptionsSchema, { tenant: opts?.tenant, retries: opts?.retries })), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
        ));
        assert!(client.contains(
            "b: new B(wasm.svc__B.svc__B__new(baseUrl, hostOf(session, sink), toBinary(OtherOptionsSchema, create(OtherOptionsSchema, { tenant: opts?.tenant })), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
        ));
        assert!(client.contains(
            "c: new C(wasm.svc__C.svc__C__new(baseUrl, hostOf(session, sink), new Uint8Array(0), WRAPPER_BOUNDARY, RUNTIME_BOUNDARY)),"
        ));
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
        let errors = errors_ts(&model, "MIT");
        assert!(errors.contains("export { BonesError, PageError, isCursorRejected } from"));
        assert!(errors.contains("export type WidgetErrorCode = \"GONE\" | \"BUSY\";"));
    }
}

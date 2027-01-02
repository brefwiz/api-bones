// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `lane typescript`: the Node program that runs the commands of the test lane
//! harness against the TypeScript wrapper of a Layer 2 crate.
//!
//! The program is one file, `LaneDispatch.ts`. Its client opens and export
//! calls are generated as `switch` arms from the crate's `#[client]` items and
//! the `l2-methods.json` the wrapper wrote; everything else, the glue that
//! forwards the host, is fixed text (`lane_typescript.ts.tmpl`). The names the
//! arms spell are the wrapper's: the member of a method is `typescript_name`,
//! the member a client is opened as is its type with the first letter lowered,
//! and a schema is spelled through the wrapper's value namespaces
//! (`wrapper_ts::namespaced_schemas`). The file names no export that is
//! not in `l2-methods.json` and omits none. It is MIT, like the TypeScript
//! support files it imports.
//!
//! One file drives one wrapper package or several, one for each `--crate`,
//! `--methods` and `--descriptor` at the same position. The first is `W` and
//! `Pkg`: its errors, catalogs, guards, testkit glue and hello are the
//! program's. The arms of every other package spell its own instance `W<n>` and
//! types `Pkg<n>`. An export, a client the program opens or a host interface
//! that two packages name is refused.
//!
//! Placeholders of the template: `@HEADER@`, `@WRAPPER@` (the package),
//! `@EXTRA_IMPORTS@`, `@EXTRA_LETS@` and `@EXTRA_RENEWS@` (the type import,
//! instance and fresh import of each further package, empty for one),
//! `@EXPORTS@` (the export and surface pairs of `l2-methods.json`), `@OPEN@`
//! (one arm per client with methods and one for the whole SDK), `@CALL@` (one
//! arm per export), `@HOSTS@` (one adapter per host interface an export takes,
//! which asks the parent for each method), `@RELEASE@` (the method that releases an object), `@GC@`
//! (the statement of a collection that drops the objects the lane holds) and the
//! `@GUARD_*@` fragments of the request guards, empty without a guard package.
//!
//! A crate with `test_only` exports on a listed surface has an arm for each
//! (one on a surface with no published export is refused), and its dispatch drives the test-only entry of the wrapper package
//! (`@ENTRY@`), whose module is built with their features. The harness is told
//! of the published exports alone, and what only a `test_only` export reaches
//! is untyped: the published declarations, which type the file, spell none of
//! it.
//!
//! The wrapper is a module instance the program replaces on its hello and on
//! every reset (`let W`, imported through `freshInstance` of
//! `@brefwiz/fresh-instance`), so the
//! arms spell a value of the wrapper as `W.<name>` and a type of it as
//! `Pkg.<name>`, the type-only import of the same package.
//!
//! The object ops lower through the members file of the object surfaces: an
//! object is kept under an id like a client, a call names the object a method
//! runs on in `client` and the objects an export takes in `objects`, a release
//! is a handle op and a collection is a `gc` that drops the objects first. An
//! object facet the file does not lock for `typescript` is `unsupported`, which
//! fails the lane; the lane never invents a member.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use anyhow::{Context as _, bail, ensure};
use api_bones_sdk_model::{
    Client, Constructor, Export, HandleKind, HostAnswer, HostArg, HostInterface, Input, Model,
    Param, Return, Shape, SpecL2Methods, Wire, Wrapper, export_name, typescript_name,
};

use api_bones_sdk_gen::wrapper_common::{Contract, lower_first, service_pascal};
use api_bones_sdk_gen::wrapper_ts::{
    bound_params, namespaced_schemas, oneof_params, schema_name, test_only_entry,
};
use std::path::PathBuf;

use crate::lane_common::{
    LaneArgs, Methods, ObjectRows, client_arms, gated_arm, header, listed, object_type,
};

use crate::lane_guard::{self, Fragments, GuardPackage};

/// The fixed text of the program; the generated tables and names fill its `@`
/// placeholders.
const TEMPLATE: &str = include_str!("lane_typescript.ts.tmpl");

/// The license the program states.
const LICENSE: &str = "MIT";

/// The import the host adapters encode with, stated once however many packages
/// take host interfaces.
const HOST_IMPORT: &str = "import { BinaryWriter, WireType } from \"@bufbuild/protobuf/wire\";\n\n";

#[derive(clap::Args)]
pub(crate) struct LaneTypescriptArgs {
    #[command(flatten)]
    common: LaneArgs,
    /// The file descriptor set that declares every message the exports of the
    /// `--crate` at the same position cross as; an export that takes its args
    /// message whole is called by the message's fields. The guard requirement
    /// is read from the first
    #[arg(long, required = true)]
    descriptor: Vec<PathBuf>,
    /// The npm package that exports the guard factories the descriptor set
    /// names with `bones.v1.guard_factory`
    #[arg(long, requires = "guard_surface")]
    guard_package: Option<String>,
    /// The surface that names the factories of the guard package
    #[arg(long, requires = "guard_package")]
    guard_surface: Option<String>,
}

/// One wrapper package the program drives.
struct Package {
    model: Model,
    methods: Methods,
    contract: Contract,
}

/// The client opens of one package for the arm that builds the whole SDK.
struct Opened {
    /// The position of the package.
    index: usize,
    service: String,
    /// The types of the clients the package opens.
    clients: Vec<String>,
    /// Whether the published package declares every one of them.
    typed: bool,
}

/// Writes, or with `--check` verifies, the dispatch file described by `args`.
///
/// # Errors
///
/// A crate, descriptor set or methods document that cannot be read, counts of
/// them that differ, a crate whose exports differ from its document's, an
/// export the contract cannot spell, a name two packages claim, a stale file
/// under `--check`, and an I/O error.
pub(crate) fn run(args: &LaneTypescriptArgs) -> anyhow::Result<()> {
    let loaded = args.common.load_test_only()?;
    ensure!(
        args.descriptor.len() == loaded.len(),
        "give one --descriptor for each --crate"
    );
    let packages = loaded
        .into_iter()
        .zip(&args.descriptor)
        .map(|((model, methods), descriptor)| {
            Ok(Package {
                model,
                methods,
                contract: Contract::read(descriptor)?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let rows = match packages.iter().find(|p| !p.model.objects.is_empty()) {
        Some(package) => args.common.object_rows(&package.model, "typescript")?,
        None => ObjectRows::default(),
    };
    let guard_package = args
        .guard_package
        .as_deref()
        .zip(args.guard_surface.as_deref())
        .map(|(package, surface)| GuardPackage { package, surface });
    let first = packages.first().context("no package is given")?;
    let schemas = Schemas::new(&first.contract, &first.methods.service)?;
    let guards = lane_guard::fragments(&first.contract, guard_package.as_ref(), |message| {
        schemas.of(message)
    })?;
    args.common
        .write("typescript", &render(&packages, &rows, &guards)?)
}

/// The text of `LaneDispatch.ts`.
///
/// # Errors
///
/// A crate and a methods document that list different exports, an export the
/// dispatch cannot spell as a call, and a name two packages claim.
fn render(packages: &[Package], rows: &ObjectRows, guards: &Fragments) -> anyhow::Result<String> {
    claimed_once(packages)?;
    let first = packages.first().context("no package is given")?;
    let (mut open, mut calls, mut hosts, mut exports) =
        (String::new(), String::new(), String::new(), String::new());
    let (mut imports, mut lets, mut renews) = (String::new(), String::new(), String::new());
    let mut opened = Vec::new();
    let mut published = Vec::new();
    for (index, package) in packages.iter().enumerate() {
        let scoped = SpecL2Methods::default().scope(&package.model);
        let schemas = Schemas::new(&package.contract, &package.methods.service)?;
        let (opens, arms) = package_arms(index, package, &schemas, &scoped, rows, &mut opened)?;
        open.push_str(&named(&opens, index));
        calls.push_str(&named(&arms, index));
        let adapters = named(
            &host_adapters(&schemas, &package.contract, &package.model, &scoped)?,
            index,
        );
        hosts.push_str(match adapters.strip_prefix(HOST_IMPORT) {
            Some(rest) if !hosts.is_empty() => rest,
            _ => &adapters,
        });
        exports.push_str(&listed(&package.methods, "  ", |export, surface| {
            format!("[\"{export}\", \"{surface}\"]")
        }));
        if index > 0 {
            let name = &package.methods.package;
            let entry = wrapper_entry(&package.model, name);
            writeln!(imports, "import type * as Pkg{index} from \"{name}\";")?;
            writeln!(lets, "let W{index}: typeof Pkg{index};")?;
            writeln!(
                renews,
                "  W{index} = await freshInstance<typeof Pkg{index}>({entry});\n  await W{index}.init();"
            )?;
        }
        published.push(scoped);
    }
    open.push_str(&sdk_arms(&opened));
    let held: Vec<(&Model, &Model)> = packages.iter().map(|p| &p.model).zip(&published).collect();
    Ok(raised_tests(packages.len())
        .iter()
        .fold(TEMPLATE.to_owned(), |text, (name, with)| {
            text.replace(name, with)
        })
        .replace("@HEADER@", &header(LICENSE, "typescript"))
        .replace("@GUARD_IMPORTS@", &guards.imports)
        .replace("@GUARD_HOST@", &guards.host)
        .replace("@GUARD_METHOD@", &guards.method)
        .replace("@GUARD_CASE@", &guards.case)
        .replace("@GUARD_HELLO@", &guards.hello)
        .replace("@HOSTS@", &hosts)
        .replace(
            "@ENTRY@",
            &wrapper_entry(&first.model, &first.methods.package),
        )
        .replace("@WRAPPER@", &first.methods.package)
        .replace("@EXTRA_IMPORTS@", &imports)
        .replace("@EXTRA_LETS@", &lets)
        .replace("@EXTRA_RENEWS@", &renews)
        .replace("@EXPORTS@", &exports)
        .replace("@OPEN@", &open)
        .replace("@CALL@", &calls)
        .replace("@RELEASE@", &release_method(&held, rows))
        .replace("@GC@", &gc_statement(rows)))
}

/// The template's tests of what a wrapper raised: against `W` with one package,
/// else against the instance of each of the `packages`, since an error of one
/// is not an instance of another's class.
fn raised_tests(packages: usize) -> [(&'static str, String); 4] {
    let several = packages > 1;
    let test = |value: &str, class: &str| {
        if several {
            format!("raised({value}, \"{class}\")")
        } else {
            format!("{value} instanceof W.{class}")
        }
    };
    let instances = (1..packages).fold(String::new(), |mut instances, index| {
        let _ = write!(instances, ", W{index}");
        instances
    });
    let helper = if several {
        format!("{}\n", RAISED.replace("@INSTANCES@", &instances))
    } else {
        String::new()
    };
    [
        ("@RAISED@", helper),
        ("@IS_PAGE_ERROR@", test("error", "PageError")),
        (
            "@IS_OPTION_ERROR@",
            test("refused", "FormatErrorOptionError"),
        ),
        ("@IS_BONES_ERROR@", test("error", "BonesError")),
    ]
}

/// The function `raised` of a program that drives several packages.
const RAISED: &str = r"/** What a wrapper raises, by the name its package exports the class under. */
type Raised = { BonesError: Pkg.BonesError; PageError: Pkg.PageError; FormatErrorOptionError: Pkg.FormatErrorOptionError };

/** Whether `error` is the `kind` of any package's instance; a package with no such class raises none. */
function raised<K extends keyof Raised>(error: unknown, kind: K): error is Raised[K] {
  return [W@INSTANCES@].some((instance: object) => {
    const type = (instance as Partial<Record<K, abstract new (...args: never[]) => Raised[K]>>)[kind];
    return type !== undefined && error instanceof type;
  });
}
";

/// The `open` arms of the clients of `package` and the `call` arms of its
/// exports, spelled on `W`; what the whole SDK opens of it is added to
/// `opened`.
fn package_arms(
    index: usize,
    package: &Package,
    schemas: &Schemas,
    published: &Model,
    rows: &ObjectRows,
    opened: &mut Vec<Opened>,
) -> anyhow::Result<(String, String)> {
    let Package {
        model,
        methods,
        contract,
    } = package;
    let service = service_pascal(&methods.service);
    let opens_published = |client: &Client| {
        published
            .clients
            .iter()
            .any(|c| c.ty == client.ty && c.exports.iter().any(|e| e.shape == Shape::Method))
    };
    let (open, mut calls) = client_arms(
        model,
        methods,
        true,
        |client| {
            Ok(typed_arm(
                open_arm(schemas, &service, client),
                opens_published(client),
            ))
        },
        |client, export| {
            if on_entry(&model.roots, client) {
                return Ok(String::new());
            }
            let arm = gated_arm(
                contract,
                &methods.service,
                rows,
                client,
                export,
                unsupported_arm,
                |contract, service, client, export| {
                    call_arm(schemas, contract, service, client, export)
                },
            )?;
            Ok(typed_arm(arm, export.gate.is_none()))
        },
        |clients| {
            if !clients.is_empty() {
                opened.push(Opened {
                    index,
                    service: service.clone(),
                    clients: clients.iter().map(|client| client.ty.clone()).collect(),
                    typed: clients.iter().all(|client| opens_published(client)),
                });
            }
            String::new()
        },
    )?;
    for constructor in &model.constructors {
        let typed = [&constructor.target, &constructor.arg]
            .iter()
            .all(|name| published.clients.iter().any(|c| c.ty == **name));
        calls.push_str(&typed_arm(
            constructor_arm(&methods.service, constructor)?,
            typed,
        ));
    }
    Ok((open, calls))
}

/// Refuses a name two packages claim: an export, a client the program opens or
/// a host interface an export takes. Each is one `case` or one function of the
/// program, so the second would never run.
fn claimed_once(packages: &[Package]) -> anyhow::Result<()> {
    let mut claims: BTreeMap<String, &str> = BTreeMap::new();
    for Package { model, methods, .. } in packages {
        let mut names: BTreeSet<String> = methods
            .exports
            .iter()
            .map(|(export, _)| format!("export `{export}`"))
            .collect();
        for client in &model.clients {
            if !client.object
                && !client.module
                && client.exports.iter().any(|e| e.shape == Shape::Method)
            {
                names.insert(format!("client `{}`", client.ty));
            }
            for export in &client.exports {
                if model.is_bin(&client.ty, &export.method) {
                    continue;
                }
                let key = export_name(&methods.service, &client.ty, &export.method)?;
                names.insert(format!("export `{key}`"));
                names.extend(
                    export
                        .input
                        .params()
                        .iter()
                        .filter_map(Param::host_name)
                        .map(|host| format!("host interface `{host}`")),
                );
            }
        }
        for name in names {
            if let Some(other) = claims.insert(name.clone(), &methods.package) {
                bail!(
                    "the {name} is claimed twice: by `{other}` and by `{}`",
                    methods.package
                );
            }
        }
    }
    Ok(())
}

/// `text`, spelled on the instance `W` and the types `Pkg` of the first
/// package, as the package at `index` spells it.
fn named(text: &str, index: usize) -> String {
    if index == 0 {
        return text.to_owned();
    }
    text.replace("W.", &format!("W{index}."))
        .replace("(W as any)", &format!("(W{index} as any)"))
        .replace("Pkg.", &format!("Pkg{index}."))
}

/// What the program imports the wrapper by: `package`, or its test-only entry
/// when the dispatch calls a `test_only` export.
fn wrapper_entry(model: &Model, package: &str) -> String {
    let gated = model
        .clients
        .iter()
        .flat_map(|client| &client.exports)
        .any(|export| export.gate.is_some());
    if gated {
        format!(
            "new URL(\"{}\", import.meta.resolve(\"{package}\")).href",
            test_only_entry()
        )
    } else {
        format!("\"{package}\"")
    }
}

/// Whether `client` is a root module. Its functions are members of the entry's
/// result, which the dispatch does not open: they get no arm, so a call of one
/// is answered `unsupported`.
fn on_entry(roots: &[String], client: &Client) -> bool {
    roots.contains(&client.ty)
}

/// `arm` as it is where the published package declares what it names
/// (`typed`), else [`untyped`].
fn typed_arm(arm: String, typed: bool) -> String {
    if typed { arm } else { untyped(&arm) }
}

/// The adapters of the host interfaces the exports take: each is the object the
/// wrapper asks, which encodes a method's arguments message field by field (the
/// wrapper exports no schema of it) and answers with what the parent answered.
/// Empty without a host parameter.
fn host_adapters(
    schemas: &Schemas,
    contract: &Contract,
    model: &Model,
    published: &Model,
) -> anyhow::Result<String> {
    let taken: BTreeSet<String> = model
        .clients
        .iter()
        .flat_map(|client| &client.exports)
        .flat_map(|export| export.input.params())
        .filter_map(Param::host_name)
        .collect();
    let mut adapters = String::new();
    for host in model.hosts.iter().filter(|h| taken.contains(&h.name)) {
        let typed = published.hosts.iter().any(|h| h.name == host.name);
        adapters.push_str(&host_adapter(schemas, contract, host, typed)?);
    }
    if adapters.is_empty() {
        return Ok(adapters);
    }
    Ok(format!(
        "import {{ BinaryWriter, WireType }} from \"@bufbuild/protobuf/wire\";\n\n{adapters}"
    ))
}

/// The adapter of one host interface; `typed` when the published package
/// declares it.
fn host_adapter(
    schemas: &Schemas,
    contract: &Contract,
    host: &HostInterface,
    typed: bool,
) -> anyhow::Result<String> {
    let ty = &host.name;
    let mut members = String::new();
    for method in &host.methods {
        let message = contract.message(&method.args.full_name)?;
        let mut names = Vec::new();
        let mut encoded = String::new();
        for (index, param) in method.params.iter().enumerate() {
            let field = message.get_field_by_name(&param.name).with_context(|| {
                format!("`{}` has no field `{}`", method.args.full_name, param.name)
            })?;
            let (wire, write) = match HostArg::of(&param.ty) {
                Some(HostArg::String) => ("LengthDelimited", "string"),
                Some(HostArg::Bytes) => ("LengthDelimited", "bytes"),
                Some(HostArg::Int64) => ("Varint", "int64"),
                Some(HostArg::Bool) => ("Varint", "bool"),
                None => bail!("`{ty}.{}` takes `{}`", method.name, param.ty),
            };
            names.push(format!("a{index}"));
            write!(
                encoded,
                ".tag({}, WireType.{wire}).{write}(a{index})",
                field.number()
            )?;
        }
        let member = typescript_name(&method.name);
        // Bytes may come later: the answer is awaited off this thread under the
        // `signal` the wrapper aborts when it stops waiting, so a bound it
        // keeps can fire while the parent still holds the ask.
        let (params, asked, signal) = match &method.answer {
            HostAnswer::Bytes | HostAnswer::Message(_) => {
                names.push("signal".to_owned());
                (names.join(", "), "later", ", signal")
            }
            HostAnswer::Bool | HostAnswer::Fallible => (names.join(", "), "now", ""),
        };
        let decoded = match &method.answer {
            HostAnswer::Message(answer) => format!(
                ".then((bytes) => fromBinary({}, bytes as Uint8Array))",
                schemas.of(&answer.full_name)
            ),
            _ => String::new(),
        };
        let returned = if typed {
            format!("ReturnType<Pkg.{ty}[\"{member}\"]>")
        } else {
            "any".to_owned()
        };
        let decoded = if typed { decoded } else { untyped(&decoded) };
        writeln!(
            members,
            "    {member}: ({params}) => ask.{asked}(\"{}\", new BinaryWriter(){encoded}.finish(){signal}){decoded} as {returned},",
            method.name
        )?;
    }
    let interface = if typed {
        format!("Pkg.{ty}")
    } else {
        "Record<string, (...args: any[]) => any>".to_owned()
    };
    Ok(format!(
        "/** The `{ty}` the parent implements. */\nfunction host{ty}(ask: AskInterface): {interface} {{\n  return {{\n{members}  }};\n}}\n\n"
    ))
}

/// `text` with each name it takes from the wrapper untyped: the file is typed
/// by the published declarations, which spell no `test_only` export, nor a
/// client, object, host or message only one reaches.
fn untyped(text: &str) -> String {
    let text = text
        .replace("W.", "(W as any).")
        .replace("const a = ", "const a: any = ");
    let mut parts = text.split("<Pkg.");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("<any>");
        out.push_str(part.split_once('>').map_or(part, |(_, rest)| rest));
    }
    out
}

/// The arm of `call` for an export whose object facet the members file does
/// not lock: the harness counts the report as red.
fn unsupported_arm(key: &str, facet: &str) -> String {
    format!("      case \"{key}\": {{\n        return unsupported(\"object.{facet}\");\n      }}\n")
}

/// The method of `Lane` that releases the object an id names, by the member the
/// `release` row locks. The object stays registered, so a later call on it
/// reaches the wrapper's own refusal. Without the row, or without an object
/// type, every release is `unsupported`. `held` is each package's model and what
/// of it is published, in the order of the packages.
fn release_method(held: &[(&Model, &Model)], rows: &ObjectRows) -> String {
    let refused =
        "  release(_id: bigint): Outcome {\n    return unsupported(\"object.release\");\n  }\n";
    let Some(release) = rows.method("release") else {
        return refused.to_owned();
    };
    let mut arms = String::new();
    for (index, (model, published)) in held.iter().enumerate() {
        for ty in &model.objects {
            let (class, object) = if published.objects.contains(ty) {
                (format!("W.{ty}"), "object")
            } else {
                (format!("(W as any).{ty}"), "(object as any)")
            };
            arms.push_str(&named(
                &format!(
                    "    if (object instanceof {class}) {{\n      {object}.{release}();\n      return unit();\n    }}\n"
                ),
                index,
            ));
        }
    }
    if arms.is_empty() {
        return refused.to_owned();
    }
    format!(
        "  /** Releases an object at once; a second release is the wrapper's no-op. */\n  release(id: bigint): Outcome {{\n    const found = this.#objects.has(id) ? this.#clients.get(id) : undefined;\n    if (found === undefined) return unsupported(`object ${{id}}`);\n    const object = found.client;\n{arms}    return unsupported(`object ${{id}}`);\n  }}\n"
    )
}

/// The statement of `gc` that reacts to a collection of objects: drop the
/// objects the lane holds when the `collect` row is locked, refuse otherwise.
fn gc_statement(rows: &ObjectRows) -> String {
    if rows.has("collect") {
        "    if (g.objects) this.forgetObjects();\n".to_owned()
    } else {
        "    if (g.objects) return unsupported(\"object.collect\");\n".to_owned()
    }
}

/// How the program spells the schema of each message of one wrapper package.
struct Schemas(BTreeMap<String, String>);

impl Schemas {
    /// # Errors
    ///
    /// A descriptor set whose value namespaces the wrapper of `service` cannot
    /// name.
    fn new(contract: &Contract, service: &str) -> anyhow::Result<Self> {
        namespaced_schemas(contract, service).map(Self)
    }

    /// The expression of the schema of the message `full_name`: the
    /// protobuf-es well-known types are `wkt`, every other message is the
    /// wrapper's export under the namespace of its package or file, so two
    /// packages that share a message name stay apart. A message no namespace
    /// holds is the entry's own export of it.
    fn of(&self, full_name: &str) -> String {
        if let Some(own) = full_name.strip_prefix("google.protobuf.") {
            return format!("wkt.{own}Schema");
        }
        match self.0.get(full_name) {
            Some(namespaced) => format!("W.{namespaced}"),
            None => format!("W.{}", schema_name(full_name)),
        }
    }
}

/// The entry function of the wrapper, which opens every client of the service.
fn entry(service: &str) -> String {
    format!("W.{}Sdk", lower_first(service))
}

/// The arm of `open` that builds `client` through the entry and keeps the one
/// client, with the options its open command carries.
fn open_arm(schemas: &Schemas, service: &str, client: &Client) -> String {
    let options = client.options.as_ref().map_or_else(String::new, |options| {
        format!(
            ", ...fromBinary({}, o.options)",
            schemas.of(&options.full_name)
        )
    });
    format!(
        "      case \"{ty}\":\n        return this.keep(o, (await this.build(o, (s, b) => {entry}(s, {{ ...b{options} }}))).{member});\n",
        ty = client.ty,
        entry = entry(service),
        member = lower_first(&client.ty)
    )
}

/// The arms of `open` that build the whole SDK of a service and keep the
/// clients of every package of it together. An open that carries no base
/// address passes none to the wrapper; Rust decides the refusal, the lane never
/// invents an address.
fn sdk_arms(opened: &[Opened]) -> String {
    let mut services: Vec<&str> = Vec::new();
    for part in opened {
        if !services.contains(&part.service.as_str()) {
            services.push(&part.service);
        }
    }
    let mut arms = String::new();
    for service in services {
        let (mut builds, mut kept) = (String::new(), Vec::new());
        for part in opened.iter().filter(|part| part.service == service) {
            let sdk = match part.index {
                0 => "s".to_owned(),
                index => format!("s{index}"),
            };
            let build = format!(
                "        const {sdk} = await this.build(o, (session, b) => {}(session, b));\n",
                entry(service)
            );
            builds.push_str(&named(&typed_arm(build, part.typed), part.index));
            kept.extend(
                part.clients
                    .iter()
                    .map(|ty| format!("{ty}: {sdk}.{}", lower_first(ty))),
            );
        }
        let _ = write!(
            arms,
            "      case \"{service}Sdk\": {{\n{builds}        return this.keepAll(o, {{ {} }});\n      }}\n",
            kept.join(", ")
        );
    }
    arms
}

/// The TypeScript expression that wraps the value `call` of `wire` for the
/// report: its message bytes, or a bare unit for no value.
fn answer(schemas: &Schemas, wire: &Wire, call: &str) -> String {
    let name = schemas.of(wire.full_name());
    match wire {
        Wire::Empty => format!("{call};\n        return unit();"),
        Wire::Wrapper(Wrapper::Timestamp | Wrapper::Duration) | Wire::Message(_) => {
            format!("return ok(toBinary({name}, {call}));")
        }
        Wire::Wrapper(_) => {
            format!("return ok(toBinary({name}, create({name}, {{ value: {call} }})));")
        }
    }
}

/// One parameter of an export as the arm passes it.
enum Slot {
    /// A field of the args message: its name and whether it is optional.
    Data(String, bool),
    /// A required message field of the args message, by its name.
    Message(String),
    /// A oneof of the args message, by its parameter name.
    Oneof(String),
    /// An object the command carries, by its type.
    Object(String),
    /// A host interface the command carries, by its trait.
    Host(String),
}

/// The arguments the arm passes: the positional ones, then the options object
/// when it holds anything.
fn call_values(export: &Export, params: &[Slot]) -> String {
    let list = matches!(
        export.ret,
        Return::Handle {
            kind: HandleKind::List,
            ..
        }
    );
    let mut values: Vec<String> = Vec::new();
    let mut options: Vec<String> = Vec::new();
    let mut taken = 0;
    let mut hosts = 0;
    for slot in params {
        let (name, optional) = match slot {
            Slot::Object(ty) => {
                values.push(format!("this.ob<Pkg.{ty}>(c, {taken})"));
                taken += 1;
                continue;
            }
            Slot::Host(ty) => {
                values.push(format!("this.hi(c, {hosts}, host{ty})"));
                hosts += 1;
                continue;
            }
            Slot::Oneof(name) => {
                values.push(format!(
                    "a.{name} as Extract<typeof a.{name}, {{ case: string }}>"
                ));
                continue;
            }
            // An unset message field goes on as `undefined`: the wrapper leaves
            // the field out of its request, where a default message in its
            // place would answer a request the caller never made.
            Slot::Message(name) => {
                values.push(format!("a.{name}!"));
                continue;
            }
            Slot::Data(name, optional) => (name, optional),
        };
        if list && name == "pageSize" {
            options.insert(0, "...this.lo(c, a.pageSize)".to_owned());
        } else if *optional {
            options.push(format!(
                "...(a.{name} === undefined ? {{}} : {{ {name}: a.{name} }})"
            ));
        } else {
            values.push(format!("a.{name}"));
        }
    }
    if list && options.is_empty() {
        options.push("...this.lo(c)".to_owned());
    }
    let awaited =
        !export.sync && matches!(export.ret, Return::Result { .. } | Return::Object { .. });
    if awaited {
        options.push("signal".to_owned());
    }
    if !options.is_empty() {
        values.push(format!("{{ {} }}", options.join(", ")));
    }
    values.join(", ")
}

/// The JSON names of the fields of `message` that hold one message.
fn message_fields(message: &prost_reflect::MessageDescriptor) -> BTreeSet<String> {
    message
        .fields()
        .filter(|f| f.kind().as_message().is_some() && !f.is_list() && !f.is_map())
        .map(|f| f.json_name().to_owned())
        .collect()
}

/// The arm of `call` that runs a constructor: the client the command names is
/// the argument, and the wrapper's static opens the target over it. The
/// target is kept as the object the Rust lane wraps, so releasing it never
/// closes the argument.
///
/// # Errors
///
/// A constructor whose export name the service cannot spell.
fn constructor_arm(service: &str, constructor: &Constructor) -> anyhow::Result<String> {
    let key = export_name(service, &constructor.target, &constructor.method)?;
    Ok(format!(
        "      case \"{key}\": {{\n        return this.object(c, W.{}.{}(this.cl<Pkg.{}>(c)));\n      }}\n",
        constructor.target,
        constructor.typescript_name(),
        constructor.arg
    ))
}

/// The arm of `call` that runs `export`: it decodes the args message, passes
/// the parameters positionally and the optional ones, and the page size of a
/// list, in the options object after them, as `wrapper typescript` declares
/// them, and reports what the wrapper returns. An export the arm awaits also
/// takes the `signal` of the command in that object, so an abandonment reaches
/// the wrapper; a handle is cancelled by its own op. The trace the call
/// continues is the one `call` has already entered.
///
/// # Errors
///
/// An export the contract cannot spell, and one whose args message the
/// descriptor set lacks or does not match its parameters.
fn call_arm(
    schemas: &Schemas,
    contract: &Contract,
    service: &str,
    client: &Client,
    export: &Export,
) -> anyhow::Result<String> {
    let key = export_name(service, &client.ty, &export.method)?;
    // An export that takes its args message whole is called by the message's
    // fields, as the wrapper spreads it into parameters.
    // A parameter that crosses as an object or a host interface is no field of
    // the args message: it is the next of the objects, or of the hosts, the
    // command carries, in parameter order.
    let params: Vec<Slot> = match &export.input {
        Input::Fields(params) => params
            .iter()
            .map(|param| {
                if let Some(host) = param.host_name() {
                    Slot::Host(host)
                } else if param.object {
                    Slot::Object(object_type(&param.ty).to_owned())
                } else {
                    Slot::Data(param.json_name(), param.ty.starts_with("Option"))
                }
            })
            .collect(),
        Input::Message(_) => bound_params(contract, export)?
            .into_iter()
            .map(|(name, optional)| Slot::Data(name, optional))
            .collect(),
    };
    let args = contract.message(export.args.full_name());
    let declares_oneof = args
        .as_ref()
        .is_ok_and(|message| message.oneofs().any(|oneof| !oneof.is_synthetic()));
    let messages = args.as_ref().map(message_fields).unwrap_or_default();
    let oneofs = if declares_oneof {
        oneof_params(contract, export)?
    } else {
        Vec::new()
    };
    // The members of a oneof are one parameter, passed where the first stands.
    let params: Vec<Slot> = params
        .into_iter()
        .filter_map(|slot| {
            let Slot::Data(name, optional) = slot else {
                return Some(slot);
            };
            // An export that takes its message whole names the oneof itself,
            // every other one names its members.
            match oneofs
                .iter()
                .find(|o| o.name == name || o.members.contains(&name))
            {
                Some(oneof) if oneof.slot == name || oneof.name == name => {
                    Some(Slot::Oneof(oneof.name.clone()))
                }
                Some(_) => None,
                None if !optional && messages.contains(&name) => Some(Slot::Message(name)),
                None => Some(Slot::Data(name, optional)),
            }
        })
        .collect();
    let values = call_values(export, &params);
    let member = export.typescript_name();
    let call = if export.shape == Shape::Method {
        format!("this.cl<Pkg.{}>(c).{member}({values})", client.ty)
    } else {
        format!("W.{member}({values})")
    };
    let body = match &export.ret {
        Return::Handle { kind, item } => {
            let (verb, item) = (
                match kind {
                    HandleKind::List => "walk",
                    HandleKind::Batch => "batch",
                    HandleKind::Stream => "stream",
                },
                schemas.of(item.full_name()),
            );
            format!("return this.{verb}(c, {call}, {item});")
        }
        Return::Result { ok, .. } if !export.sync => answer(schemas, ok, &format!("await {call}")),
        Return::Result { ok: wire, .. } | Return::Value(wire) => answer(schemas, wire, &call),
        Return::Unit => answer(schemas, &Wire::Empty, &call),
        Return::Optional(wire) => format!(
            "const found = {call};\n        if (found === null) {{\n          return unit();\n        }}\n        {}",
            answer(schemas, wire, "found")
        ),
        Return::Object { .. } if !export.sync => format!("return this.object(c, await {call});"),
        Return::Object { .. } => format!("return this.object(c, {call});"),
    };
    let decode = if params
        .iter()
        .all(|slot| matches!(slot, Slot::Object(_) | Slot::Host(_)))
    {
        String::new()
    } else {
        format!(
            "        const a = fromBinary({}, c.args);\n",
            schemas.of(export.args.full_name())
        )
    };
    Ok(format!(
        "      case \"{key}\": {{\n{decode}        {body}\n      }}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lane_common::lane_testkit::{as_object, object_param, same_widget};
    use crate::wrapper_common::testkit::{
        compile, export_of, message_wire as message, param_of, scratch,
    };
    use api_bones_sdk_model::{ErrorRef, ProtoRef};

    fn client_of(ty: &str, exports: Vec<Export>) -> Client {
        Client {
            ty: ty.to_owned(),
            module: false,
            object: false,
            surface: "sdk-call".to_owned(),
            proto: None,
            exports,
            options: None,
        }
    }

    fn definitions() -> Contract {
        compile(
            "syntax = \"proto3\";\npackage t.v1;\n\
             message Whole { string display_name = 1; optional uint32 limit = 2; uint64 serial = 3; }\n\
             message Other { string id = 1; }\n\
             message Pick { string id = 1; oneof grant_target { string delegation_id = 2; uint64 serial = 3; } }\n\
             message Nested { Other other = 1; repeated Other more = 2; }\n\
             message Forget { optional string org_id = 1; }\n",
        )
    }

    fn schemas() -> Schemas {
        Schemas::new(&definitions(), "svc").expect("schemas")
    }

    fn arm(export: &Export) -> String {
        object_arm(&client_of("Things", vec![]), export)
    }

    fn with_params(mut export: Export, params: Vec<Param>) -> Export {
        export.input = Input::Fields(params);
        export
    }

    fn optional(name: &str) -> Param {
        Param {
            ty: "Option < u32 >".to_owned(),
            ..param_of(name)
        }
    }

    #[test]
    fn a_refusal_is_reported_with_the_violations_the_public_error_holds() {
        let encoder = TEMPLATE
            .split("function callError(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("callError");
        assert!(
            encoder.contains(
                "violations: error.violations.map(({ field, message, rule, args }) => ({ field, message, rule, args: argsOf(args) })),"
            ),
            "{encoder}"
        );
    }

    #[test]
    fn a_refusal_is_reported_with_the_infos_and_plan_requirement_of_its_call() {
        let encoder = TEMPLATE
            .split("function callError(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("callError");
        assert!(
            encoder.contains("\n    infos: error.call.infos,\n"),
            "{encoder}"
        );
        assert!(
            encoder.contains(
                "error.call.planRequirement ?? (waitable && !error.retryable ? create(PlanRequirementSchema) : undefined);"
            ),
            "{encoder}"
        );
        assert!(
            encoder.contains("...(planRequirement === undefined ? {} : { planRequirement }),"),
            "{encoder}"
        );
    }

    #[test]
    fn a_client_carries_the_host_it_was_opened_for_into_what_it_binds() {
        assert!(
            TEMPLATE.contains("return hostScope.run(o.host, () => this.#opens(o));"),
            "open"
        );
        let bind = TEMPLATE
            .split("bind<T>(ctx: Context, target: T): T {")
            .nth(1)
            .and_then(|rest| rest.split("\n  }\n").next())
            .expect("bind");
        assert!(
            bind.contains("const host = hostScope.getStore();"),
            "{bind}"
        );
        assert!(bind.contains("hostScope.run(host, run)"), "{bind}");
    }

    #[test]
    fn a_session_credential_is_an_object_that_answers_its_peers() {
        let session = TEMPLATE
            .split("async function sessionOf(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("sessionOf");
        assert!(session.contains("[credentialAnswer]: async ("), "{session}");
        assert!(session.contains("[credentialPeers]: ()"), "{session}");
        assert!(session.contains("case: \"credentialPeers\""), "{session}");
        assert!(!session.contains("credential: async"), "{session}");
    }

    #[test]
    fn a_session_answers_its_peers_from_the_latest_credential_answer() {
        let session = TEMPLATE
            .split("async function sessionOf(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("sessionOf");
        assert!(
            session.contains("signal, declare);"),
            "every credential answer replaces the peers held: {session}"
        );
        let held = session
            .find("if (declared !== undefined) return declared;")
            .expect("the held peers are answered");
        let asked = session
            .find("case: \"credentialPeers\"")
            .expect("the harness is asked before the first answer");
        assert!(held < asked, "{session}");
        assert_eq!(
            session.matches("declared = ").count(),
            1,
            "only a credential answer is held, so a changed set is still seen: {session}"
        );
        assert!(TEMPLATE.contains("waiting.declared?.(answer.declaredPeers)"));
    }

    #[test]
    fn what_a_test_only_export_names_of_the_wrapper_is_untyped() {
        assert_eq!(typed_arm("W.x".to_owned(), true), "W.x");
        assert_eq!(typed_arm("W.x".to_owned(), false), "(W as any).x");
        assert_eq!(wrapper_entry(&Model::default(), "@a/b"), "\"@a/b\"");
        assert_eq!(
            untyped(
                "const a = fromBinary(W.XSchema, c.args);\nthis.cl<Pkg.Things>(c).seed(this.ob<Pkg.View>(c, 0), wkt.X)"
            ),
            "const a: any = fromBinary((W as any).XSchema, c.args);\nthis.cl<any>(c).seed(this.ob<any>(c, 0), wkt.X)"
        );
    }

    #[test]
    fn a_call_decodes_its_args_and_passes_optional_parameters_in_the_options_object() {
        let export = with_params(
            export_of(
                "get_one",
                &[],
                message("GetOneArgs"),
                Return::Result {
                    ok: message("One"),
                    error: ErrorRef::Sdk,
                },
            ),
            vec![param_of("the_id"), optional("limit")],
        );
        assert_eq!(
            arm(&export),
            "      case \"svc__Things__get_one\": {\n        const a = fromBinary(W.GetOneArgsSchema, c.args);\n        return ok(toBinary(W.OneSchema, await this.cl<Pkg.Things>(c).getOne(a.theId, { ...(a.limit === undefined ? {} : { limit: a.limit }), signal })));\n      }\n"
        );
    }

    /// The shape `wrapper typescript` declares for it:
    /// `forget(opts?: ForgetOptions): void`.
    #[test]
    fn a_sync_export_is_passed_its_one_optional_argument_in_the_options_object() {
        let mut export = with_params(
            export_of("forget", &[], message("Forget"), Return::Unit),
            vec![optional("org_id")],
        );
        export.sync = true;
        let arm = arm(&export);
        assert!(
            arm.contains(".forget({ ...(a.orgId === undefined ? {} : { orgId: a.orgId }) });"),
            "{arm}"
        );
    }

    #[test]
    fn only_an_export_the_arm_awaits_takes_the_signal_of_the_command() {
        let result = || Return::Result {
            ok: message("One"),
            error: ErrorRef::Sdk,
        };
        let awaited = export_of("fetch", &[], Wire::Empty, result());
        assert!(arm(&awaited).contains("await this.cl<Pkg.Things>(c).fetch({ signal })"));
        let sync = Export {
            sync: true,
            ..export_of("peek", &[], Wire::Empty, result())
        };
        assert!(arm(&sync).contains("this.cl<Pkg.Things>(c).peek())"));
        let handle = export_of(
            "watch",
            &[],
            Wire::Empty,
            Return::Handle {
                kind: HandleKind::Stream,
                item: message("Item"),
            },
        );
        assert!(arm(&handle).contains("this.cl<Pkg.Things>(c).watch(), "));
    }

    #[test]
    fn a_list_takes_its_page_size_through_the_lane_and_a_batch_or_stream_yields_its_item() {
        let handle = |method: &str, kind| {
            let export = export_of(
                method,
                &[],
                message("Args"),
                Return::Handle {
                    kind,
                    item: Wire::Wrapper(Wrapper::Timestamp),
                },
            );
            arm(&with_params(
                export,
                vec![param_of("page_size"), optional("x")],
            ))
        };
        let list = handle("all", HandleKind::List);
        assert!(
            list.contains(
                "return this.walk(c, this.cl<Pkg.Things>(c).all({ ...this.lo(c, a.pageSize), ...(a.x === undefined ? {} : { x: a.x }) }), wkt.TimestampSchema);"
            ),
            "{list}"
        );
        assert!(handle("many", HandleKind::Batch).contains("return this.batch(c, "));
        assert!(handle("watch", HandleKind::Stream).contains("a.pageSize, { ...(a.x"));
        let plain = export_of(
            "bare",
            &[],
            Wire::Empty,
            Return::Handle {
                kind: HandleKind::List,
                item: message("Item"),
            },
        );
        assert!(arm(&plain).contains(".bare({ ...this.lo(c) }), W.ItemSchema);"));
    }

    #[test]
    fn only_the_modules_named_as_roots_hang_on_the_entry() {
        let roots = ["reads".to_owned()];
        assert!(on_entry(&roots, &client_of("reads", vec![])));
        assert!(!on_entry(&roots, &client_of("Things", vec![])));
    }

    #[test]
    fn a_static_calls_the_wrapper_and_a_scalar_is_wrapped_for_the_report() {
        let constant = Export {
            sync: true,
            shape: Shape::Constant,
            ..export_of(
                "MAX",
                &[],
                Wire::Empty,
                Return::Value(Wire::Wrapper(Wrapper::UInt32)),
            )
        };
        assert_eq!(
            arm(&constant),
            "      case \"svc__Things__MAX\": {\n        return ok(toBinary(wkt.UInt32ValueSchema, create(wkt.UInt32ValueSchema, { value: W.max() })));\n      }\n"
        );
        let unit = Export {
            sync: true,
            ..export_of("ping", &[], Wire::Empty, Return::Unit)
        };
        assert!(arm(&unit).contains("this.cl<Pkg.Things>(c).ping();\n        return unit();"));
    }

    #[test]
    fn an_export_that_takes_its_message_whole_is_called_by_the_fields_of_the_message() {
        let mut whole = export_of("echo", &[], message("Whole"), Return::Unit);
        whole.input = Input::Message(param_of("request"));
        assert_eq!(
            arm(&whole),
            "      case \"svc__Things__echo\": {\n        const a = fromBinary(W.tV1.WholeSchema, c.args);\n        this.cl<Pkg.Things>(c).echo(a.displayName, a.serial, { ...(a.limit === undefined ? {} : { limit: a.limit }) });\n        return unit();\n      }\n"
        );
    }

    #[test]
    fn a_required_message_parameter_left_unset_stays_unset() {
        let nest = with_params(
            export_of("nest", &[], message("Nested"), Return::Unit),
            vec![param_of("other"), param_of("more")],
        );
        let arm = arm(&nest);
        assert!(arm.contains(".nest(a.other!, a.more);"), "{arm}");
    }

    #[test]
    fn a_oneof_is_passed_as_one_argument_where_its_first_member_stands() {
        let arm = arm(&export_of(
            "pick",
            &["id", "delegation_id", "serial"],
            message("Pick"),
            Return::Unit,
        ));
        assert!(
            arm.contains(
                ".pick(a.id, a.grantTarget as Extract<typeof a.grantTarget, { case: string }>)"
            ),
            "{arm}"
        );
    }

    #[test]
    fn a_oneof_of_a_message_taken_whole_is_cast_to_its_set_cases() {
        let mut whole = export_of("pick", &[], message("Pick"), Return::Unit);
        whole.input = Input::Message(param_of("request"));
        let arm = arm(&whole);
        assert!(
            arm.contains(
                ".pick(a.id, a.grantTarget as Extract<typeof a.grantTarget, { case: string }>)"
            ),
            "{arm}"
        );
    }

    #[test]
    fn messages_of_one_name_in_two_packages_are_spelled_apart() {
        let dir = scratch("collision");
        let protos = dir.join("protos");
        for (package, body) in [
            ("t", "message Item { message Part {} }"),
            ("u", "message Item {}"),
        ] {
            let at = protos.join(format!("{package}/v1"));
            std::fs::create_dir_all(&at).expect("a directory");
            std::fs::write(
                at.join(format!("{package}.proto")),
                format!("syntax = \"proto3\";\npackage {package}.v1;\n{body}\n"),
            )
            .expect("a proto");
        }
        let set = api_bones_descriptor_support::compile(&protos, &dir.join("root"));
        let schemas = Schemas::new(&Contract::read(&set).expect("a set"), "svc").expect("schemas");
        std::fs::remove_dir_all(&dir).expect("cleaned");
        assert_eq!(schemas.of("t.v1.Item"), "W.tV1.ItemSchema");
        assert_eq!(schemas.of("u.v1.Item"), "W.uV1.ItemSchema");
        assert_eq!(schemas.of("t.v1.Item.Part"), "W.tV1.Item_PartSchema");
        assert_eq!(
            schemas.of("google.protobuf.Timestamp"),
            "wkt.TimestampSchema"
        );
        assert_eq!(schemas.of("v.v1.Number"), "W.v_v1_NumberSchema");
    }

    #[test]
    fn a_message_taken_whole_that_the_descriptor_set_lacks_is_refused() {
        let client = client_of("Things", vec![]);
        let mut whole = export_of("a", &[], message("Missing"), Return::Unit);
        whole.input = Input::Message(param_of("request"));
        let said = format!(
            "{:#}",
            call_arm(&schemas(), &definitions(), "svc", &client, &whole).expect_err("no")
        );
        assert!(said.contains("missing from the descriptor set"), "{said}");
    }

    #[test]
    fn a_name_the_wrapper_cannot_spell_is_refused() {
        let client = client_of("Things", vec![]);
        let unspellable = export_of("a__b", &[], message("Other"), Return::Unit);
        assert!(call_arm(&schemas(), &definitions(), "svc", &client, &unspellable).is_err());
    }

    #[test]
    fn a_function_that_awaits_is_awaited_on_the_wrapper_under_the_signal_of_the_command() {
        let open = Export {
            shape: Shape::Function,
            ..export_of(
                "open_session",
                &["base_url"],
                message("OpenSessionArgs"),
                Return::Object {
                    name: "Credential".to_owned(),
                    error: Some(ErrorRef::Sdk),
                },
            )
        };
        assert_eq!(
            object_arm(&client_of("fixtures", vec![]), &open),
            "      case \"svc__fixtures__open_session\": {\n        const a = fromBinary(W.OpenSessionArgsSchema, c.args);\n        return this.object(c, await W.openSession(a.baseUrl, { signal }));\n      }\n"
        );
    }

    fn object_client(ty: &str) -> Client {
        as_object(client_of(ty, vec![]))
    }

    fn object_arm(client: &Client, export: &Export) -> String {
        call_arm(&schemas(), &definitions(), "svc", client, export).expect("an arm")
    }

    #[test]
    fn an_export_that_makes_an_object_keeps_it_and_an_async_one_is_awaited() {
        let returns = Return::Object {
            name: "WidgetView".to_owned(),
            error: None,
        };
        let open = export_of(
            "open_view",
            &["id"],
            message("OpenViewArgs"),
            Return::Object {
                name: "WidgetView".to_owned(),
                error: Some(ErrorRef::Sdk),
            },
        );
        assert_eq!(
            object_arm(&client_of("WidgetsClient", vec![]), &open),
            "      case \"svc__WidgetsClient__open_view\": {\n        const a = fromBinary(W.OpenViewArgsSchema, c.args);\n        return this.object(c, await this.cl<Pkg.WidgetsClient>(c).openView(a.id, { signal }));\n      }\n"
        );
        let label = Export {
            sync: true,
            ..export_of("label", &[], Wire::Empty, returns)
        };
        assert_eq!(
            object_arm(&object_client("WidgetView"), &label),
            "      case \"svc__WidgetView__label\": {\n        return this.object(c, this.cl<Pkg.WidgetView>(c).label());\n      }\n"
        );
    }

    #[test]
    fn a_method_of_an_object_runs_on_the_object_the_call_names() {
        let reload = export_of(
            "reload",
            &[],
            Wire::Empty,
            Return::Object {
                name: "WidgetView".to_owned(),
                error: Some(ErrorRef::Sdk),
            },
        );
        assert_eq!(
            object_arm(&object_client("WidgetView"), &reload),
            "      case \"svc__WidgetView__reload\": {\n        return this.object(c, await this.cl<Pkg.WidgetView>(c).reload({ signal }));\n      }\n"
        );
        let name = Export {
            sync: true,
            ..export_of(
                "name",
                &[],
                Wire::Empty,
                Return::Value(Wire::Wrapper(Wrapper::String)),
            )
        };
        assert_eq!(
            object_arm(&object_client("WidgetView"), &name),
            "      case \"svc__WidgetView__name\": {\n        return ok(toBinary(wkt.StringValueSchema, create(wkt.StringValueSchema, { value: this.cl<Pkg.WidgetView>(c).name() })));\n      }\n"
        );
    }

    #[test]
    fn objects_an_export_takes_are_the_objects_of_the_command_in_parameter_order() {
        let same = same_widget();
        assert_eq!(
            object_arm(&client_of("WidgetsClient", vec![]), &same),
            "      case \"svc__WidgetsClient__same_widget\": {\n        return ok(toBinary(wkt.BoolValueSchema, create(wkt.BoolValueSchema, { value: this.cl<Pkg.WidgetsClient>(c).sameWidget(this.ob<Pkg.WidgetView>(c, 0), this.ob<Pkg.WidgetView>(c, 1)) })));\n      }\n"
        );
        let mut mixed = Export {
            args: message("IsOpenArgs"),
            ..same
        };
        mixed.input = Input::Fields(vec![object_param("a"), param_of("kind")]);
        let text = object_arm(&client_of("WidgetsClient", vec![]), &mixed);
        assert!(
            text.contains("const a = fromBinary(W.IsOpenArgsSchema, c.args);")
                && text.contains(".sameWidget(this.ob<Pkg.WidgetView>(c, 0), a.kind)"),
            "{text}"
        );
    }

    #[test]
    fn a_host_interface_is_asked_of_the_parent_under_the_hosts_of_the_command() {
        let model = Model::from_source(
            r#"
            #[client(host, proto = t::v1)]
            pub trait Claims { #[export(sync)] fn claim(&self, id: &str, at_unix: i64) -> bool; }
            #[client(surface = "s", proto = t::v1)]
            impl C {
                #[export(sync)]
                pub fn take(&self, claims: &dyn Claims) -> bool { body() }
            }
            "#,
        )
        .expect("a model");
        let contract = compile(
            "syntax = \"proto3\";\npackage t.v1;\n\
             message ClaimArgs { string id = 1; int64 at_unix = 2; }\n",
        );
        assert_eq!(
            host_adapters(
                &Schemas::new(&contract, "svc").expect("schemas"),
                &contract,
                &model,
                &model
            )
            .expect("adapters"),
            "import { BinaryWriter, WireType } from \"@bufbuild/protobuf/wire\";\n\n\
             /** The `Claims` the parent implements. */\n\
             function hostClaims(ask: AskInterface): Pkg.Claims {\n  return {\n    \
             claim: (a0, a1) => ask.now(\"claim\", new BinaryWriter()\
             .tag(1, WireType.LengthDelimited).string(a0).tag(2, WireType.Varint).int64(a1)\
             .finish()) as ReturnType<Pkg.Claims[\"claim\"]>,\n  };\n}\n\n"
        );
        let export = &model.clients[0].exports[0];
        let values = call_values(export, &[Slot::Host("Claims".to_owned())]);
        assert_eq!(values, "this.hi(c, 0, hostClaims)");
    }

    #[test]
    fn a_host_interface_method_that_answers_bytes_is_awaited_under_the_signal_of_the_wrapper() {
        let model = Model::from_source(
            r#"
            #[client(host, proto = t::v1)]
            pub trait Labels { #[export(sync)] fn label(&self, id: &str) -> HostBytes<'_>; }
            #[client(surface = "s", proto = t::v1)]
            impl C {
                #[export(sync)]
                pub fn take(&self, labels: &dyn Labels) -> bool { body() }
            }
            "#,
        )
        .expect("a model");
        let contract = compile(
            "syntax = \"proto3\";\npackage t.v1;\n\
             message LabelArgs { string id = 1; }\n",
        );
        assert_eq!(
            host_adapters(
                &Schemas::new(&contract, "svc").expect("schemas"),
                &contract,
                &model,
                &model
            )
            .expect("adapters"),
            "import { BinaryWriter, WireType } from \"@bufbuild/protobuf/wire\";\n\n\
             /** The `Labels` the parent implements. */\n\
             function hostLabels(ask: AskInterface): Pkg.Labels {\n  return {\n    \
             label: (a0, signal) => ask.later(\"label\", new BinaryWriter()\
             .tag(1, WireType.LengthDelimited).string(a0).finish(), signal) \
             as ReturnType<Pkg.Labels[\"label\"]>,\n  };\n}\n\n"
        );
    }

    #[test]
    fn a_host_interface_method_that_answers_a_message_decodes_the_parents_bytes() {
        let model = Model::from_source(
            r#"
            #[client(host, proto = t::v1)]
            pub trait Trust { #[export(sync)] fn anchors(&self) -> HostMessage<'_, t::v1::Anchors>; }
            #[client(surface = "s", proto = t::v1)]
            impl C {
                #[export(sync)]
                pub fn take(&self, trust: &dyn Trust) -> bool { body() }
            }
            "#,
        )
        .expect("a model");
        let contract = compile(
            "syntax = \"proto3\";\npackage t.v1;\n\
             message AnchorsArgs {}\nmessage Anchors { repeated bytes ca = 1; }\n",
        );
        let hidden = host_adapters(
            &Schemas::new(&contract, "svc").expect("schemas"),
            &contract,
            &model,
            &Model::default(),
        )
        .expect("adapters");
        assert!(
            hidden.contains("(ask: AskInterface): Record<string, (...args: any[]) => any> {")
                && hidden.contains(
                    "fromBinary((W as any).tV1.AnchorsSchema, bytes as Uint8Array)) as any,"
                ),
            "{hidden}"
        );
        let adapters = host_adapters(
            &Schemas::new(&contract, "svc").expect("schemas"),
            &contract,
            &model,
            &model,
        )
        .expect("adapters");
        assert!(
            adapters.contains(
                "anchors: (signal) => ask.later(\"anchors\", new BinaryWriter().finish(), signal)\
                 .then((bytes) => fromBinary(W.tV1.AnchorsSchema, bytes as Uint8Array)) \
                 as ReturnType<Pkg.Trust[\"anchors\"]>,"
            ),
            "{adapters}"
        );
    }

    #[test]
    fn an_object_facet_the_members_file_does_not_lock_renders_unsupported() {
        let open = export_of(
            "open_view",
            &[],
            Wire::Empty,
            Return::Object {
                name: "WidgetView".to_owned(),
                error: Some(ErrorRef::Sdk),
            },
        );
        let client = client_of("WidgetsClient", vec![]);
        let none = ObjectRows::default();
        assert_eq!(
            gated_arm(
                &definitions(),
                "svc",
                &none,
                &client,
                &open,
                unsupported_arm,
                |contract, service, client, export| {
                    call_arm(&schemas(), contract, service, client, export)
                }
            )
            .expect("an arm"),
            "      case \"svc__WidgetsClient__open_view\": {\n        return unsupported(\"object.open_view\");\n      }\n"
        );
        // An export with no object in it is never gated.
        let plain = Export {
            sync: true,
            ..export_of("ping", &[], Wire::Empty, Return::Unit)
        };
        assert!(
            gated_arm(
                &definitions(),
                "svc",
                &none,
                &client,
                &plain,
                unsupported_arm,
                |contract, service, client, export| {
                    call_arm(&schemas(), contract, service, client, export)
                }
            )
            .expect("an arm")
            .contains("this.cl<Pkg.WidgetsClient>(c).ping();")
        );
    }

    #[test]
    fn a_release_calls_the_member_the_row_locks_and_without_the_row_is_unsupported() {
        let model = Model::from_source(
            "#[client(object)]\npub struct WidgetView;\n#[client(object)]\npub struct Label;",
        )
        .expect("a model");
        let members = crate::native_tests::members::Members::parse(
            "schema = \"bones.sdk.members.v1\"\nsurface = \"sdk-object\"\ntargets = [\"typescript\"]\n\
             [typescript.\"object.release\"]\nmember = \"view.free(): void\"\nsig = \"x\"\nsrc = \"C1\"\n\
             [typescript.\"object.collect\"]\nmember = \"FinalizationRegistry\"\nsig = \"x\"\nsrc = \"C1\"\n",
        )
        .expect("members");
        let rows = ObjectRows::of(&members, "typescript");
        let method = release_method(&[(&model, &model)], &rows);
        assert!(
            method.contains(
                "if (object instanceof W.WidgetView) {\n      object.free();\n      return unit();\n    }"
            ) && method.contains("if (object instanceof W.Label) {"),
            "{method}"
        );
        assert!(
            method.contains("release(id: bigint): Outcome {"),
            "{method}"
        );
        let hidden = release_method(&[(&model, &Model::default())], &rows);
        assert!(
            hidden.contains(
                "if (object instanceof (W as any).Label) {\n      (object as any).free();"
            ),
            "{hidden}"
        );
        let refused =
            "  release(_id: bigint): Outcome {\n    return unsupported(\"object.release\");\n  }\n";
        assert_eq!(
            release_method(&[(&model, &model)], &ObjectRows::default()),
            refused
        );
        assert_eq!(
            release_method(&[(&Model::default(), &Model::default())], &rows),
            refused
        );
        let second = release_method(
            &[(&Model::default(), &Model::default()), (&model, &model)],
            &rows,
        );
        assert!(
            second.contains("if (object instanceof W1.Label) {\n      object.free();"),
            "{second}"
        );
        assert_eq!(
            gc_statement(&rows),
            "    if (g.objects) this.forgetObjects();\n"
        );
        assert_eq!(
            gc_statement(&ObjectRows::default()),
            "    if (g.objects) return unsupported(\"object.collect\");\n"
        );
    }

    #[test]
    fn the_guard_package_and_the_guard_surface_come_together() {
        #[derive(clap::Parser)]
        struct Parsed {
            #[command(flatten)]
            args: LaneTypescriptArgs,
        }
        let parse = |extra: &[&str]| {
            let base = [
                "lane",
                "--crate",
                "c",
                "--methods",
                "m",
                "--lane-crate",
                "l",
                "--out",
                "o",
                "--descriptor",
                "d",
            ];
            <Parsed as clap::Parser>::try_parse_from(base.iter().chain(extra))
                .map(|parsed| parsed.args.guard_package)
                .map_err(|error| error.kind())
        };
        let missing = Err(clap::error::ErrorKind::MissingRequiredArgument);
        assert_eq!(parse(&["--guard-package", "p"]), missing);
        assert_eq!(parse(&["--guard-surface", "s"]), missing);
        assert_eq!(
            parse(&["--guard-package", "p", "--guard-surface", "s"]),
            Ok(Some("p".to_owned()))
        );
        assert_eq!(parse(&[]), Ok(None));
    }

    #[test]
    fn a_constructor_opens_the_target_over_the_client_the_command_names() {
        let model = Model::from_source(
            "#[client(surface = \"s\", shared)] impl SessionClient { #[export(sync)] pub fn ready(&self) -> bool { body() } }\n\
             #[client(surface = \"s\")] impl AccessClient { #[export(sync)] pub fn label(&self) -> bool { body() }\n\
             #[export(sync, constructor, ffi = false)] pub fn over_session(session: &SessionClient) -> Self { body() } }",
        )
        .expect("a model");
        let arm = constructor_arm("svc", &model.constructors[0]).expect("an arm");
        assert_eq!(
            arm,
            "      case \"svc__AccessClient__over_session\": {\n        return this.object(c, W.AccessClient.overSession(this.cl<Pkg.SessionClient>(c)));\n      }\n"
        );
        assert_eq!(
            typed_arm(arm, false),
            "      case \"svc__AccessClient__over_session\": {\n        return this.object(c, (W as any).AccessClient.overSession(this.cl<any>(c)));\n      }\n"
        );
    }

    #[test]
    fn a_client_is_opened_through_the_entry_with_its_options_and_the_sdk_keeps_every_client() {
        let mut client = client_of("ThingsClient", vec![]);
        assert_eq!(
            open_arm(&schemas(), "Svc", &client),
            "      case \"ThingsClient\":\n        return this.keep(o, (await this.build(o, (s, b) => W.svcSdk(s, { ...b }))).thingsClient);\n"
        );
        client.options = Some(ProtoRef {
            path: "t::Opts".to_owned(),
            full_name: "t.v1.Opts".to_owned(),
        });
        assert!(
            open_arm(&schemas(), "Svc", &client)
                .contains("{ ...b, ...fromBinary(W.OptsSchema, o.options) }")
        );
        let part = |index, clients: &[&str], typed| Opened {
            index,
            service: "Svc".to_owned(),
            clients: clients.iter().map(|ty| (*ty).to_owned()).collect(),
            typed,
        };
        let sdk = sdk_arms(&[part(0, &["ThingsClient", "MoreClient"], true)]);
        assert!(sdk.contains("case \"SvcSdk\": {"), "{sdk}");
        assert!(
            sdk.contains("keepAll(o, { ThingsClient: s.thingsClient, MoreClient: s.moreClient })")
        );
        let both = sdk_arms(&[
            part(0, &["ThingsClient"], true),
            part(1, &["SeedClient"], false),
        ]);
        assert_eq!(both.matches("case \"SvcSdk\"").count(), 1, "{both}");
        assert!(
            both.contains(
                "const s1 = await this.build(o, (session, b) => (W1 as any).svcSdk(session, b));"
            ) && both.contains("{ ThingsClient: s.thingsClient, SeedClient: s1.seedClient }"),
            "{both}"
        );
        assert_eq!(sdk_arms(&[]), "");
    }
}

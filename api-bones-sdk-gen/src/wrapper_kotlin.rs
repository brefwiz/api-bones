// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `wrapper kotlin`: the Kotlin package that fronts the native build of a
//! Layer 2 crate.
//!
//! Layer 1 is the uniffi-bindgen output of the crate's cdylib, copied
//! verbatim. Everything else is generated from the crate's `#[error]` and
//! `#[client]` items, the SPEC's `l2_methods` and the descriptor set that
//! declares the messages the exports cross as. The package holds no decision
//! logic: a method builds the protobuf message of its arguments, calls the
//! uniffi function with the bytes and decodes the bytes it answers once, with
//! the Java messages protoc generates. User-facing text comes from the core
//! (`formatError`), never from a diagnostic message. No symbol accepts a
//! trust root, pin or verifier: the only address is the entry's `baseUrl`.

use anyhow::Context;

use api_bones_protos::error_args::ErrorArgKind;
use api_bones_sdk_model::Input;

use crate::wrapper_common::prelude::*;
use crate::wrapper_errors::{Code, ErrorCodes, error_codes};
use crate::wrapper_ts::WRAPPER_PLACEHOLDER_VERSION;

/// The host adapter every client is opened with. Each hook of `FfiHost` runs
/// inside a guard that catches every `Throwable` and answers a fixed value:
/// the credential hook refuses with an empty `FfiException.Call`, the others
/// answer "no" or nothing. No exception text, cause or stack of the app's
/// host reaches the native core, and the package never installs or replaces a
/// process-wide failure handler.
const GUARDED_HOST: &str = "
/** The app's host with every hook held to a fixed answer: nothing it throws crosses to the core. */
private class GuardedHost(private val host: FfiHost) : FfiHost {
    override fun credential(refresh: Boolean): ByteArray =
        try { host.credential(refresh) } catch (refused: Throwable) { throw FfiException.Call(ByteArray(0)) }

    override fun anonymous(): Boolean =
        try { host.anonymous() } catch (refused: Throwable) { false }

    override fun unauthenticated() {
        try { host.unauthenticated() } catch (refused: Throwable) { }
    }

    override fun locale(): String? =
        try { host.locale() } catch (refused: Throwable) { null }

    override fun spanStart(start: ByteArray): ByteArray =
        try { host.spanStart(start) } catch (refused: Throwable) { ByteArray(0) }

    override fun spanEnd(end: ByteArray) {
        try { host.spanEnd(end) } catch (refused: Throwable) { }
    }
}
";

/// Where the sources live inside the package.
const SOURCE_ROOT: &str = "src/main/kotlin";

/// The tracked declaration surface of the generated clients.
const SURFACE_FILE: &str = "api-surface.kt.txt";

/// The protobuf runtime the generated package depends on.
const PROTOBUF_KOTLIN: &str = "com.google.protobuf:protobuf-kotlin:4.31.1";

/// The coroutines the `suspend` and `Flow` shapes need.
const COROUTINES: &str = "org.jetbrains.kotlinx:kotlinx-coroutines-core:1.10.2";

/// What uniffi's Kotlin bindings load the native library through.
const JNA: &str = "net.java.dev.jna:jna:5.17.0";

/// The Kotlin version of the generated build script.
const KOTLIN_PLUGIN: &str = "2.2.0";

/// Kotlin hard keywords: a name that is one cannot be spelled unescaped.
const KEYWORDS: [&str; 28] = [
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
];

/// Names the generated bodies declare themselves; `trace` and `prefetch` are
/// the trailing parameters of a call.
const RESERVED: [&str; 5] = ["ffi", "request", "builder", "trace", "prefetch"];

/// The uniffi-bindgen output the package carries as its Layer 1.
struct Bindings {
    /// Every file of the output: its path under the output root and its text.
    files: Vec<File>,
}

/// Writes the Kotlin package described by `args`.
///
/// # Errors
///
/// A SPEC that declares no Kotlin package or more than one, a crate or
/// descriptor set that cannot be read, a bindgen output that is empty or
/// declares no `FfiHandle`, an export the contract cannot spell, and an I/O
/// error.
pub(crate) fn run(args: &crate::WrapperArgs) -> anyhow::Result<()> {
    let package = package_of(&args.spec, &args.krate)?;
    let (model, contract, root) = read_inputs(
        args,
        &package.service,
        "--bindings is required: the uniffi bindgen output the package carries as its Layer 1",
    )?;
    let bindings = Bindings::read(root)?;
    let files = generate(&model, &package, &contract, &bindings)?;
    write(&args.out, &files)
}

/// The one Kotlin package of the SPEC.
///
/// # Errors
///
/// A SPEC without front matter, service or surfaces; no surface that declares
/// a kotlin package, or surfaces that declare several (one package per
/// language); a package that is not a lower-case dotted name; a manifest that
/// names no crate.
fn package_of(spec: &Path, krate: &Path) -> anyhow::Result<Package> {
    Package::read(spec, krate, FfiLanguage::Kotlin, |name| {
        ensure!(
            name.split('.').all(|segment| {
                segment.starts_with(|c: char| c.is_ascii_lowercase())
                    && segment
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    && !KEYWORDS.contains(&segment)
            }),
            "kotlin package `{name}` is not a lower-case dotted name"
        );
        Ok(())
    })
}

impl Bindings {
    /// The output tree at `root`.
    ///
    /// # Errors
    ///
    /// A root that is missing or holds no file, and an output with no Kotlin
    /// file that declares `FfiHandle`.
    fn read(root: &Path) -> anyhow::Result<Self> {
        let files = read_bindings(root)?;
        let bindings = Self { files };
        bindings.package_declaring("FfiHandle").map_err(|_| {
            anyhow!(
                "the bindings in {} declare no FfiHandle in a Kotlin package",
                root.display()
            )
        })?;
        Ok(bindings)
    }

    /// The Kotlin package of the file that declares `name`: a class, an
    /// interface, an object or a top-level function.
    ///
    /// # Errors
    ///
    /// A name no Kotlin file of the output declares.
    fn package_declaring(&self, name: &str) -> anyhow::Result<&str> {
        self.files
            .iter()
            .filter(|(path, text)| path.ends_with(".kt") && declares(text, name))
            .find_map(|(_, text)| {
                text.lines()
                    .find_map(|line| line.strip_prefix("package "))
                    .map(str::trim)
            })
            .ok_or_else(|| anyhow!("the bindings declare no `{name}` in a Kotlin package"))
    }

    /// The qualified name an `import` of `name` takes.
    ///
    /// # Errors
    ///
    /// A name no Kotlin file of the output declares.
    fn import(&self, name: &str) -> anyhow::Result<String> {
        Ok(format!("{}.{name}", self.package_declaring(name)?))
    }
}

/// Whether `text` declares `name` as a class, interface, object or top-level
/// function, not as a longer name that starts with it.
fn declares(text: &str, name: &str) -> bool {
    if text.contains(&format!("fun `{name}`(")) {
        return true;
    }
    let part_of_a_name = |c: char| c.is_alphanumeric() || c == '_';
    ["class", "interface", "object"].iter().any(|keyword| {
        let needle = format!("{keyword} {name}");
        text.match_indices(&needle).any(|(at, _)| {
            let before = text[..at].chars().next_back();
            let after = text[at + needle.len()..].chars().next();
            !before.is_some_and(part_of_a_name) && !after.is_some_and(part_of_a_name)
        })
    })
}

/// The name protoc gives the Java outer class of a file: its stem in camel
/// case.
fn camel(stem: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in stem.chars() {
        if c == '_' {
            upper = true;
        } else if c.is_ascii_digit() {
            out.push(c);
            upper = true;
        } else if upper {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The Java class protoc writes for the type `full_name` of `file`.
fn java_name(file: &FileDescriptor, full_name: &str) -> String {
    let proto_package = file.package_name();
    let local = full_name
        .strip_prefix(proto_package)
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or(full_name);
    let options = file.file_descriptor_proto().options.as_ref();
    let package = options
        .and_then(|o| o.java_package.as_deref())
        .filter(|p| !p.is_empty())
        .unwrap_or(proto_package);
    let mut parts = Vec::new();
    if !package.is_empty() {
        parts.push(package.to_owned());
    }
    if !options.and_then(|o| o.java_multiple_files).unwrap_or(false) {
        parts.push(outer_class(file));
    }
    parts.push(local.to_owned());
    parts.join(".")
}

fn outer_class(file: &FileDescriptor) -> String {
    if let Some(name) = file
        .file_descriptor_proto()
        .options
        .as_ref()
        .and_then(|o| o.java_outer_classname.as_deref())
        .filter(|name| !name.is_empty())
    {
        return name.to_owned();
    }
    let base = file.name().rsplit('/').next().unwrap_or_default();
    let name = camel(base.strip_suffix(".proto").unwrap_or(base));
    let taken = file.messages().any(|m| m.name() == name)
        || file.enums().any(|e| e.name() == name)
        || file.services().any(|s| s.name() == name);
    if taken {
        format!("{name}OuterClass")
    } else {
        name
    }
}

pub fn message_class(message: &MessageDescriptor) -> String {
    java_name(&message.parent_file(), message.full_name())
}

fn enum_class(descriptor: &EnumDescriptor) -> String {
    java_name(&descriptor.parent_file(), descriptor.full_name())
}

/// How a Kotlin value becomes the Java value the builder takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Conv {
    Same,
    UInt,
    ULong,
    Bytes,
}

impl Conv {
    fn to_java(self, value: &str) -> String {
        match self {
            Self::Same => value.to_owned(),
            Self::UInt => format!("{value}.toInt()"),
            Self::ULong => format!("{value}.toLong()"),
            Self::Bytes => format!("com.google.protobuf.ByteString.copyFrom({value})"),
        }
    }
}

/// The Kotlin type of a field and how it reaches the Java builder.
fn kotlin_type(kind: &Kind) -> (String, Conv) {
    let (ty, conv) = match kind {
        Kind::Double => ("Double", Conv::Same),
        Kind::Float => ("Float", Conv::Same),
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 => ("Int", Conv::Same),
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 => ("Long", Conv::Same),
        Kind::Uint32 | Kind::Fixed32 => ("UInt", Conv::UInt),
        Kind::Uint64 | Kind::Fixed64 => ("ULong", Conv::ULong),
        Kind::Bool => ("Boolean", Conv::Same),
        Kind::String => ("String", Conv::Same),
        Kind::Bytes => ("ByteArray", Conv::Bytes),
        Kind::Message(message) => return (message_class(message), Conv::Same),
        Kind::Enum(descriptor) => return (enum_class(descriptor), Conv::Same),
    };
    (ty.to_owned(), conv)
}

/// One parameter of a method, bound to the field of the args message it
/// travels in.
pub struct Arg {
    pub name: String,
    pub ty: String,
    pub conv: Conv,
    pub optional: bool,
    pub list: bool,
    /// The Java builder member's suffix: `Id` of `setId`.
    pub member: String,
    /// The field parameter whose position it takes: its own, or a oneof's
    /// first member's.
    pub slot: String,
    /// The name protoc-java gives the field in a oneof's case enum.
    pub constant: String,
    /// The members of a oneof parameter, whose `ty` is its sealed class; none
    /// for a field.
    pub cases: Vec<Arg>,
}

/// The names a case of a sealed class would hide from its siblings.
const SHADOWING: [&str; 9] = [
    "String",
    "Boolean",
    "Int",
    "Long",
    "UInt",
    "ULong",
    "Float",
    "Double",
    "ByteArray",
];

/// The parameter of `oneof`.
fn oneof_arg(oneof: &Oneof) -> anyhow::Result<Arg> {
    let name = ident(oneof.name.clone())?;
    let cases = oneof
        .members
        .iter()
        .map(arg_of)
        .collect::<anyhow::Result<Vec<_>>>()?;
    if let Some(case) = cases
        .iter()
        .find(|case| SHADOWING.contains(&case.member.as_str()) || case.member == oneof.type_name)
    {
        return Err(anyhow!(
            "oneof `{}`: the case `{}` would hide a type of that name",
            oneof.full_name,
            case.member
        ));
    }
    Ok(Arg {
        member: pascal(&name),
        slot: oneof.slot.clone(),
        constant: String::new(),
        ty: oneof.type_name.clone(),
        conv: Conv::Same,
        optional: false,
        list: false,
        cases,
        name,
    })
}

/// The sealed class a oneof parameter is taken as, and its surface lines.
fn sealed_class(oneof: &Oneof) -> anyhow::Result<(String, String)> {
    let arg = oneof_arg(oneof)?;
    let ty = &arg.ty;
    let mut text = format!(
        "\n/** The one member of the oneof `{}` a call sets. */\nsealed class {ty} {{\n",
        oneof.full_name
    );
    let mut surface = format!("sealed class {ty} {{\n");
    for case in &arg.cases {
        let line = format!(
            "data class {}(val value: {}) : {ty}()",
            case.member, case.ty
        );
        let _ = writeln!(text, "    {line}");
        let _ = writeln!(surface, "    {line}");
    }
    text.push_str("}\n");
    surface.push_str("}\n");
    Ok((text, surface))
}

/// The name of an export's function in the uniffi scaffolding: the wasm export
/// name in lower case with single underscores.
fn ffi_symbol(service: &str, ty: &str, method: &str) -> anyhow::Result<String> {
    let mut name = export_name(service, ty, method)?.to_lowercase();
    while name.contains("__") {
        name = name.replace("__", "_");
    }
    Ok(name)
}

/// The Kotlin function uniffi-bindgen writes for the scaffolding function
/// `symbol`: lower camel case.
fn kotlin_name(symbol: &str) -> String {
    typescript_name(symbol)
}

/// A name the generated Kotlin can spell as written.
fn ident(name: String) -> anyhow::Result<String> {
    ensure!(
        !KEYWORDS.contains(&name.as_str()) && !RESERVED.contains(&name.as_str()),
        "`{name}` is a Kotlin keyword or a name the generated bodies own"
    );
    Ok(name)
}

pub fn arg_of(field: &FieldDescriptor) -> anyhow::Result<Arg> {
    ensure!(
        !field.is_map(),
        "field `{}` is a map, which a method parameter cannot be",
        field.name()
    );
    let (ty, conv) = kotlin_type(&field.kind());
    let name = ident(field.json_name().to_owned())?;
    Ok(Arg {
        member: pascal(&name),
        slot: name.clone(),
        constant: field.name().to_ascii_uppercase(),
        cases: Vec::new(),
        name,
        ty,
        conv,
        optional: field
            .field_descriptor_proto()
            .proto3_optional
            .unwrap_or(false),
        list: field.is_list(),
    })
}

/// The parameters of `export` bound to the fields of the message its args
/// cross as, in parameter order.
///
/// # Errors
///
/// An args message the descriptor set lacks, one whose field names are not
/// exactly the parameter names, a zero-parameter export whose args are not
/// `google.protobuf.Empty`, and a parameter that cannot be spelled.
pub fn args_of(contract: &Contract, export: &Export) -> anyhow::Result<Vec<Arg>> {
    let (_, bound) = bound_fields(contract, export, &RESERVED)?;
    bound
        .iter()
        .map(|binding| {
            match binding {
                Binding::Field(field) => arg_of(field),
                Binding::Oneof(oneof) => oneof_arg(oneof),
            }
            .with_context(|| format!("`{}` (args `{}`)", export.method, export.args.full_name()))
        })
        .collect()
}

/// The Kotlin type and expression that read a value of `wire` out of the
/// bytes `bytes`; `None` for no value.
fn decoded(
    contract: &Contract,
    wire: &Wire,
    bytes: &str,
) -> anyhow::Result<Option<(String, String)>> {
    let class = match wire {
        Wire::Empty => return Ok(None),
        Wire::Wrapper(wrapper) => wkt_class(*wrapper),
        Wire::Message(reference) => message_class(&contract.message(&reference.full_name)?),
    };
    let read = format!("{class}.parseFrom({bytes})");
    Ok(Some(match wire {
        Wire::Wrapper(Wrapper::Bool) => ("Boolean".to_owned(), format!("{read}.value")),
        Wire::Wrapper(Wrapper::Int32) => ("Int".to_owned(), format!("{read}.value")),
        Wire::Wrapper(Wrapper::UInt32) => ("UInt".to_owned(), format!("{read}.value.toUInt()")),
        Wire::Wrapper(Wrapper::Int64) => ("Long".to_owned(), format!("{read}.value")),
        Wire::Wrapper(Wrapper::UInt64) => ("ULong".to_owned(), format!("{read}.value.toULong()")),
        Wire::Wrapper(Wrapper::Double) => ("Double".to_owned(), format!("{read}.value")),
        Wire::Wrapper(Wrapper::String) => ("String".to_owned(), format!("{read}.value")),
        Wire::Wrapper(Wrapper::Bytes) => (
            "ByteArray".to_owned(),
            format!("{read}.value.toByteArray()"),
        ),
        _ => (class, read),
    }))
}

/// The Java class of a `google.protobuf` wrapper message.
fn wkt_class(wrapper: Wrapper) -> String {
    let name = wrapper.full_name();
    format!("com.{name}")
}

/// One method of a generated client, as a class member indented four spaces.
struct Method {
    text: String,
    signature: String,
}

/// The list and batch shapes yield generated messages.
pub fn item_class(contract: &Contract, item: &Wire, at: &str) -> anyhow::Result<String> {
    match item {
        Wire::Message(reference) => Ok(message_class(&contract.message(&reference.full_name)?)),
        other => Err(anyhow!(
            "{at}: a list or batch yields a generated message, not `{}`",
            other.full_name()
        )),
    }
}

/// The lines that build the `request` bytes of a call.
fn request_kt(contract: &Contract, export: &Export, args: &[Arg]) -> anyhow::Result<String> {
    if args.is_empty() {
        return Ok(
            "        val request = com.google.protobuf.Empty.getDefaultInstance().toByteArray()\n"
                .to_owned(),
        );
    }
    let class = message_class(&contract.message(export.args.full_name())?);
    let mut text = format!("        val builder = {class}.newBuilder()\n");
    for arg in args {
        let name = &arg.name;
        let member = &arg.member;
        if !arg.cases.is_empty() {
            let _ = writeln!(text, "        when ({name}) {{");
            for case in &arg.cases {
                let _ = writeln!(
                    text,
                    "            is {}.{} -> builder.set{}({})",
                    arg.ty,
                    case.member,
                    case.member,
                    case.conv.to_java(&format!("{name}.value"))
                );
            }
            text.push_str("        }\n");
        } else if arg.list {
            let value = if arg.conv == Conv::Same {
                name.clone()
            } else {
                format!("{name}.map {{ {} }}", arg.conv.to_java("it"))
            };
            let _ = writeln!(text, "        builder.addAll{member}({value})");
        } else if arg.optional {
            let _ = writeln!(
                text,
                "        if ({name} != null) builder.set{member}({})",
                arg.conv.to_java(name)
            );
        } else {
            let _ = writeln!(
                text,
                "        builder.set{member}({})",
                arg.conv.to_java(name)
            );
        }
    }
    text.push_str("        val request = builder.build().toByteArray()\n");
    Ok(text)
}

const GUARD: &str =
    "        } catch (e: FfiException) {\n            throw e.toError()\n        }\n";

/// The code the core refuses a released object with.
const RELEASED_CODE: &str = "HANDLE_RELEASED";

/// The guard of a call on an object or with one: the binding's released-object
/// check (an `IllegalStateException` of the uniffi object) is the core's
/// `HANDLE_RELEASED`, as every other target refuses it.
const GUARD_OBJECT: &str = "        } catch (e: FfiException) {\n            throw e.toError()\n        } catch (e: IllegalStateException) {\n            throw releasedError()\n        }\n";

/// The Kotlin member for `export`. `imports` collects what the bindings
/// declare that it calls. The call has the arity of the scaffolding function:
/// the client for a method, the arguments unless the export is a constant, and
/// the call's context unless the export is sync. A call with a context ends
/// with `trace`, and a list with `prefetch` before it.
fn method_kt(
    contract: &Contract,
    service: &str,
    bindings: &Bindings,
    client: &Client,
    export: &Export,
    imports: &mut BTreeSet<String>,
) -> anyhow::Result<Method> {
    let at = format!("`{}`", export.method);
    let name = ident(typescript_name(&export.method))?;
    let args = args_of(contract, export)?;
    let function = kotlin_name(&ffi_symbol(service, &client.ty, &export.method)?);
    imports.insert(bindings.import(&function)?);
    let traced = export.shape == Shape::Method && !export.sync;
    let list = traced
        && matches!(
            export.ret,
            Return::Handle {
                kind: HandleKind::List,
                ..
            }
        );
    let context = if list {
        "callCtx(trace, prefetch)"
    } else {
        "callCtx(trace)"
    };
    let objects = object_params(export);
    let mut trail = String::new();
    for object in &objects {
        let _ = write!(trail, ", {}.ffi", ident(object.json_name())?);
    }
    let call = match export.shape {
        Shape::Method if export.sync => format!("{function}(ffi, request{trail})"),
        Shape::Method => format!("{function}(ffi, request, {context}{trail})"),
        Shape::Function => format!("{function}(request{trail})"),
        Shape::Constant => format!("{function}()"),
    };
    let data = |arg: &Arg| {
        if arg.list {
            format!("{}: List<{}>", arg.name, arg.ty)
        } else {
            format!("{}: {}", arg.name, arg.ty)
        }
    };
    let mut params: Vec<String> = match &export.input {
        Input::Fields(all) => {
            let mut required = Vec::new();
            for param in all {
                if param.object {
                    required.push(format!(
                        "{}: {}",
                        ident(param.json_name())?,
                        object_type(param)
                    ));
                } else if let Some(arg) = args
                    .iter()
                    .find(|arg| arg.slot == param.json_name() && !arg.optional)
                {
                    required.push(data(arg));
                }
            }
            required
        }
        Input::Message(_) => args.iter().filter(|arg| !arg.optional).map(data).collect(),
    };
    params.extend(
        args.iter()
            .filter(|arg| arg.optional)
            .map(|arg| format!("{}: {}? = null", arg.name, arg.ty)),
    );
    params.extend(list.then(|| "prefetch: UInt? = null".to_owned()));
    params.extend(traced.then(|| "trace: CallTrace? = null".to_owned()));
    let params = params.join(", ");
    let request = if export.shape == Shape::Constant {
        String::new()
    } else {
        request_kt(contract, export, &args)?
    };
    let (suspend, ret, body) = match &export.ret {
        Return::Handle { kind, item } => {
            // A batch or a stream calls at its first read, outside the guard
            // of the member, so the released check wraps that call itself.
            let opened = if (client.object || !objects.is_empty()) && *kind != HandleKind::List {
                format!(
                    "try {{ {call} }} catch (e: IllegalStateException) {{ throw releasedError() }}"
                )
            } else {
                call.clone()
            };
            let (ret, body) = handle_kt(contract, kind, item, &opened, &request, &at)?;
            (false, format!(": {ret}"), body)
        }
        Return::Object { name: object, .. } => (
            !export.sync,
            format!(": {object}"),
            guarded(&request, &format!("return {object}({call})")),
        ),
        Return::Result { ok, .. } if !export.sync => call_kt(contract, ok, &call, &request, true)?,
        Return::Value(wire) | Return::Result { ok: wire, .. } => {
            call_kt(contract, wire, &call, &request, false)?
        }
        Return::Unit => (false, String::new(), guarded(&request, &call)),
        Return::Optional(_) => anyhow::bail!("{at}: Kotlin has no optional return"),
    };
    let held = client.object && export.shape == Shape::Method;
    let body = if held || !objects.is_empty() {
        body.replace(GUARD, GUARD_OBJECT)
    } else {
        body
    };
    let lead = if suspend { "suspend fun" } else { "fun" };
    Ok(Method {
        text: format!("    {lead} {name}({params}){ret} {{\n{body}    }}\n"),
        signature: format!("{lead} {name}({params}){ret}"),
    })
}

/// The companion object that holds the statics of an object class, each
/// indented one level below a member.
fn companion_kt(statics: &[String]) -> String {
    let body: String = statics
        .join("\n")
        .lines()
        .map(|line| match line {
            "" => "\n".to_owned(),
            line => format!("    {line}\n"),
        })
        .collect();
    format!("    companion object {{\n{body}    }}\n")
}

/// `request`, then `statement` inside the guard that turns a failed native
/// call into the typed error of the service.
fn guarded(request: &str, statement: &str) -> String {
    format!("{request}        try {{\n            {statement}\n{GUARD}")
}

/// The return type and body of a call that opens a handle: a list is a
/// `ListCall` opened at once, a batch or a stream a cold `Flow`.
fn handle_kt(
    contract: &Contract,
    kind: &HandleKind,
    item: &Wire,
    call: &str,
    request: &str,
    at: &str,
) -> anyhow::Result<(String, String)> {
    let flow = |adapter: &str, read: &str| {
        format!("{request}        return {adapter}({{ {call} }}, {{ {read} }})\n")
    };
    Ok(match kind {
        HandleKind::List => {
            let class = item_class(contract, item, at)?;
            (
                format!("ListCall<{class}>"),
                guarded(
                    request,
                    &format!("return ListCall({call}, {{ {class}.parseFrom(it) }})"),
                ),
            )
        }
        HandleKind::Batch => {
            let class = item_class(contract, item, at)?;
            (
                format!("Flow<List<BatchItem<{class}>>>"),
                flow("batchesOf", &format!("{class}.parseFrom(it)")),
            )
        }
        HandleKind::Stream => {
            let (ty, read) = decoded(contract, item, "it")?
                .ok_or_else(|| anyhow!("{at}: a stream yields a value"))?;
            (format!("Flow<{ty}>"), flow("itemsOf", &read))
        }
    })
}

/// The suspension, return type and body of a call that answers one value.
fn call_kt(
    contract: &Contract,
    wire: &Wire,
    call: &str,
    request: &str,
    suspend: bool,
) -> anyhow::Result<(bool, String, String)> {
    Ok(match decoded(contract, wire, call)? {
        Some((ty, read)) => (
            suspend,
            format!(": {ty}"),
            guarded(request, &format!("return {read}")),
        ),
        None => (suspend, String::new(), guarded(request, call)),
    })
}

/// The package directory: `com.a.b` is `com/a/b`.
fn directory(package: &str) -> String {
    package.replace('.', "/")
}

/// Where the `open` of the client `ty` goes in its class.
fn opener_mark(ty: &str) -> String {
    format!("@OPEN {ty}@")
}

/// The `open` of the client `ty` and its surface lines: that client alone,
/// with the entry's options `options_ty` when it has options of its own.
fn client_opener_kt(
    ty: &str,
    ffi: &str,
    options_ty: Option<&str>,
    bytes: &str,
) -> (String, String) {
    let options = options_ty.map_or_else(String::new, |options_ty| {
        format!(", options: {options_ty} = {options_ty}()")
    });
    let signature = format!("fun open(host: FfiHost, baseUrl: String?{options}): {ty}");
    let text = format!(
        "\n    companion object {{\n        /** This client alone, opened against `baseUrl` as the entry opens it. */\n        {signature} =\n            try {{ {ty}({ffi}(baseUrl, GuardedHost(host), {bytes})) }} catch (e: FfiException) {{ throw e.toError() }}\n    }}\n"
    );
    (
        text,
        format!("    companion object {{\n        {signature}\n    }}\n"),
    )
}

/// Every file of the package, in path order. An export of a surface that does
/// not list the package, and a client left with no other export, are not part
/// of it.
///
/// # Errors
///
/// A name that cannot be spelled, an export `l2_methods` does not list, a message the descriptor
/// set lacks or declares other than the export's parameters, a symbol the
/// bindings do not declare, and a client whose options message declares a
/// trust, pin, verifier or address field (see [`option_fields`]).
fn generate(
    model: &Model,
    package: &Package,
    contract: &Contract,
    bindings: &Bindings,
) -> anyhow::Result<Vec<File>> {
    // A shape this language cannot hold is named before the listing is held to
    // the exports, so no `l2_methods` entry is asked for an export it refuses.
    let scoped = package.spec.scope(model);
    refuse_credential_objects(&scoped, "Kotlin")?;
    refuse_ffi_unsupported(&scoped, "Kotlin")?;
    package.verify(model)?;
    let model = &scoped;
    option_fields(contract, model)?;
    let document = l2_methods(
        model,
        &package.spec,
        &package.service,
        &package.crate_name,
        &package.name,
    )?;
    let service = service_pascal(&package.service);
    let root = format!("{SOURCE_ROOT}/{}", directory(&package.name));
    let mut imports = BTreeSet::new();
    let mut classes = String::new();
    let mut statics = String::new();
    let mut surface = String::new();
    let mut entry_clients = Vec::new();
    let mut union: Vec<(String, String)> = Vec::new();
    for oneof in exported_oneofs(contract, model, &RESERVED)? {
        let (class, lines) = sealed_class(&oneof)?;
        classes.push_str(&class);
        surface.push_str(&lines);
    }
    for client in &model.clients {
        let mut members = Vec::new();
        let mut signatures = Vec::new();
        let mut companion = Vec::new();
        let mut companion_signatures = String::new();
        for export in &client.exports {
            let method = method_kt(
                contract,
                &package.service,
                bindings,
                client,
                export,
                &mut imports,
            )?;
            if export.shape == Shape::Method {
                members.push(method.text);
                signatures.push(format!("    {}\n", method.signature));
            } else if client.object {
                companion.push(method.text);
                let _ = writeln!(companion_signatures, "        {}", method.signature);
            } else {
                let dedented: String = method
                    .text
                    .lines()
                    .map(|line| format!("{}\n", line.strip_prefix("    ").unwrap_or(line)))
                    .collect();
                let _ = write!(statics, "\n{dedented}");
                let _ = writeln!(surface, "{}", method.signature);
            }
        }
        if client.module || (members.is_empty() && !client.object) {
            continue;
        }
        let ffi = format!("{}Ffi", client.ty);
        if client.object {
            if !companion.is_empty() {
                members.push(companion_kt(&companion));
                signatures.push(format!(
                    "    companion object {{\n{companion_signatures}    }}\n"
                ));
            }
            imports.insert(bindings.import(&ffi)?);
            let _ = write!(
                classes,
                "\n/** A native object an export made. `close` releases it at once and is idempotent; a later call refuses `HANDLE_RELEASED`. */\nclass {} internal constructor(internal val ffi: {ffi}) : AutoCloseable {{\n    override fun close() {{\n        ffi.close()\n    }}\n{}}}\n",
                client.ty,
                members.iter().map(|m| format!("\n{m}")).collect::<String>()
            );
            let _ = write!(
                surface,
                "class {} : AutoCloseable {{\n    override fun close()\n{}}}\n",
                client.ty,
                signatures.concat()
            );
            continue;
        }
        let _ = write!(
            classes,
            "\nclass {} internal constructor(private val ffi: {ffi}) {{\n{}{}}}\n",
            client.ty,
            members.join("\n"),
            opener_mark(&client.ty)
        );
        let _ = write!(
            surface,
            "class {} {{\n{}{}}}\n",
            client.ty,
            signatures.concat(),
            opener_mark(&client.ty)
        );
        let options = match &client.options {
            Some(options) => {
                let message = contract.message(&options.full_name)?;
                let mut sets = String::new();
                for field in message.fields() {
                    let name = ident(field.json_name().to_owned())?;
                    let (ty, conv) = kotlin_type(&field.kind());
                    merge_option(&mut union, name.clone(), ty, &client.ty)?;
                    let _ = write!(
                        sets,
                        " options.{name}?.let {{ b.set{}({}) }}",
                        pascal(&name),
                        conv.to_java("it")
                    );
                }
                let class = message_class(&message);
                Some(format!(
                    "{class}.newBuilder().also {{ b ->{sets} }}.build().toByteArray()"
                ))
            }
            None => None,
        };
        entry_clients.push((lower_first(&client.ty), client.ty.clone(), ffi, options));
    }
    let options_ty = format!("{service}SdkOptions");
    let mut parameters = String::from("baseUrl: String?, host: FfiHost");
    let mut options_class = String::new();
    let mut options_surface = String::new();
    if !union.is_empty() {
        let fields = union
            .iter()
            .map(|(name, ty)| format!("val {name}: {ty}? = null"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(parameters, ", options: {options_ty} = {options_ty}()");
        let _ = writeln!(options_surface, "data class {options_ty}({fields})");
        let _ = write!(
            options_class,
            "\n/** What the entry takes besides the server's address and the host: the options of its clients. */\ndata class {options_ty}({fields})\n"
        );
    }
    let mut entry = format!(
        "{options_class}\n/** Every client of the service, opened from one host. */\nclass {service}Sdk({parameters}) {{\n    private val hostGuard = GuardedHost(host)"
    );
    let mut entry_surface = format!("class {service}Sdk({parameters}) {{\n");
    for (property, ty, ffi, options) in &entry_clients {
        let bytes = options.clone().unwrap_or_else(|| "ByteArray(0)".to_owned());
        let _ = write!(
            entry,
            "\n    val {property}: {ty} = try {{ {ty}({ffi}(baseUrl, hostGuard, {bytes})) }} catch (e: FfiException) {{ throw e.toError() }}"
        );
        let _ = writeln!(entry_surface, "    val {property}: {ty}");
    }
    for (_, ty, ffi, options) in &entry_clients {
        let own = options.as_ref().map(|_| options_ty.as_str());
        let bytes = options.as_deref().unwrap_or("ByteArray(0)");
        let (text, signature) = client_opener_kt(ty, ffi, own, bytes);
        let mark = opener_mark(ty);
        classes = classes.replacen(&mark, &text, 1);
        surface = surface.replacen(&mark, &signature, 1);
    }
    entry_surface.push_str("}\n");
    surface.insert_str(0, &format!("{options_surface}{entry_surface}"));
    entry.push_str("\n}\n");
    let mut client = format!("{}package {}\n\n", header(&package.license), package.name);
    for ffi in entry_clients
        .iter()
        .map(|(_, _, ffi, _)| ffi.as_str())
        .chain(["FfiException", "FfiHost"])
    {
        imports.insert(bindings.import(ffi)?);
    }
    for name in &imports {
        let _ = writeln!(client, "import {name}");
    }
    client.push_str("import kotlinx.coroutines.flow.Flow\n");
    client.push_str(&entry);
    client.push_str(GUARDED_HOST);
    client.push_str(&classes);
    client.push_str(&statics);
    let mut files: Vec<File> = vec![
        ("build.gradle.kts".to_owned(), build_gradle(package)),
        ("buf.gen.yaml".to_owned(), buf_gen(package)),
        ("l2-methods.json".to_owned(), document.to_json()),
        (SURFACE_FILE.to_owned(), surface),
        (format!("{root}/{service}Client.kt"), client),
        (
            format!("{root}/Errors.kt"),
            errors_kt(
                model,
                &error_codes(model, contract, &package.service)?,
                package,
                &service,
                bindings,
            )?,
        ),
        (
            format!("{root}/Pages.kt"),
            pages_kt(&package.license, &package.name, &service, bindings)?,
        ),
    ];
    for (path, text) in &bindings.files {
        files.push((format!("{root}/ffi/{path}"), text.clone()));
    }
    files.sort();
    Ok(files)
}

fn build_gradle(package: &Package) -> String {
    format!(
        "{header}plugins {{\n    kotlin(\"jvm\") version \"{KOTLIN_PLUGIN}\"\n}}\n\ngroup = \"{}\"\nversion = \"{WRAPPER_PLACEHOLDER_VERSION}\"\n\nrepositories {{\n    mavenCentral()\n}}\n\ndependencies {{\n    api(\"{PROTOBUF_KOTLIN}\")\n    api(\"{COROUTINES}\")\n    implementation(\"{JNA}\")\n}}\n\nkotlin {{\n    jvmToolchain(21)\n}}\n",
        package.name,
        header = header(&package.license),
    )
}

/// The protoc plugins that write the messages the package names: the Java
/// classes the generated code builds and parses, and the Kotlin DSL beside
/// them. Running them is the consumer's build step.
fn buf_gen(package: &Package) -> String {
    format!(
        "{}version: v2\nplugins:\n  - protoc_builtin: java\n    out: src/main/java\n  - protoc_builtin: kotlin\n    out: {SOURCE_ROOT}\n",
        yaml_header(&package.license)
    )
}

/// The type of the arguments of `code` and the function that reads them.
pub(crate) fn args_kt(out: &mut String, owner: &str, emitter: &str, code: &Code, service: &str) {
    let name = code.args_type(owner);
    let mut fields = Vec::new();
    let mut reads = String::new();
    let mut values = Vec::new();
    for (at, arg) in code.args.iter().enumerate() {
        let (ty, has, get) = match arg.kind {
            ErrorArgKind::String => ("String", "hasString", "string"),
            ErrorArgKind::Int64 => ("Long", "hasInt64", "int64"),
            ErrorArgKind::Double => ("Double", "hasDouble", "double"),
            ErrorArgKind::Timestamp => {
                ("com.google.protobuf.Timestamp", "hasTimestamp", "timestamp")
            }
        };
        fields.push(format!("val `{}`: {ty}", arg.property()));
        let _ = writeln!(
            reads,
            "    val a{at} = call.argsMap[\"{}\"]?.takeIf {{ it.{has}() }}?.{get} ?: return null",
            arg.name
        );
        values.push(format!("a{at}"));
    }
    let _ = write!(
        out,
        "\n/** The arguments of `{}` of `{owner}`. */\ndata class {name}({})\n\n/** The arguments `error` carries as `{}`; null for another code or emitter, or an argument missing or of another kind. */\nfun {}(error: Throwable): {name}? {{\n    val call = (error as? {service}Error)?.call ?: return null\n    if (call.code != \"{}\" || call.emitter != \"{emitter}\") return null\n{reads}    return {name}({})\n}}\n",
        code.code,
        fields.join(", "),
        code.code,
        lower_first(&name),
        code.code,
        values.join(", ")
    );
}

/// The enum of the codes of `error` and the function that reads which of them a
/// failure carries.
fn code_of_kt(out: &mut String, error: &ErrorCodes, service: &str) {
    let (owner, emitter) = (&error.name, &error.emitter);
    let codes: Vec<&str> = error.codes.iter().map(|code| code.code.as_str()).collect();
    let _ = write!(
        out,
        "\n/** A code `{owner}` declares. */\nenum class {owner}Code {{\n    {};\n\n    companion object\n}}\n\n/** The code of `{owner}` that `error` carries; null for another emitter or an undeclared code. */\nfun {owner}Code.Companion.of(error: Throwable): {owner}Code? {{\n    val call = (error as? {service}Error)?.call ?: return null\n    if (call.emitter != \"{emitter}\") return null\n    return {owner}Code.values().firstOrNull {{ it.name == call.code }}\n}}\n",
        codes.join(", ")
    );
}

/// The answers a host gives to have its own refusal read. `@ERROR@` is replaced.
const SOURCE_REFUSAL_KT: &str = "
/**
 * What `FfiHost.credential` answers to have the caller read `error`: the call
 * ends with it, and nothing is sent, retried or renewed. Anything `credential`
 * throws stays masked.
 */
fun sourceRefusal(error: @ERROR@): ByteArray =
    bones.sdk.v1.Boundary.CredentialAnswer.newBuilder()
        .setRefusal(error.call.toBuilder().clearPage().clearWire())
        .build()
        .toByteArray()

/** [sourceRefusal] for a refusal the host states itself; `connectCode` is a Connect code such as `unauthenticated`. */
fun sourceRefusal(code: String, emitter: String, platform: String, connectCode: String, message: String): ByteArray =
    sourceRefusal(
        @ERROR@.Call(
            bones.sdk.v1.Boundary.CallError.newBuilder()
                .setCode(code)
                .setEmitter(emitter)
                .setPlatform(platform)
                .setConnectCode(connectCode)
                .setMessage(message)
                .build(),
        ),
    )
";

fn errors_kt(
    model: &Model,
    errors: &[ErrorCodes],
    package: &Package,
    service: &str,
    bindings: &Bindings,
) -> anyhow::Result<String> {
    let mut out = format!(
        "{}package {}\n\nimport {}\nimport {} as ffiFormatError\n",
        header(&package.license),
        package.name,
        bindings.import("FfiException")?,
        bindings.import("formatError")?
    );
    let _ = write!(
        out,
        "\n/**\n * A failed call: the core's error, decoded once. The exception text is the\n * error code; the diagnostic message is for logs and is never shown to a person.\n */\nsealed class {service}Error(val call: bones.sdk.v1.Boundary.CallError) : Exception(call.code) {{\n    /** Whether the same call may be made again: the server was unavailable or throttling. A `resource_exhausted` refusal waits `call.retryAfter` first. A refusal carrying a `PlanRequirement` is never retryable. */\n    val retryable: Boolean\n        get() = !call.hasPlanRequirement() && (call.connectCode == \"unavailable\" || call.connectCode == \"resource_exhausted\")\n\n    /** A call that failed. */\n    class Call(call: bones.sdk.v1.Boundary.CallError) : {service}Error(call)\n\n    /** A list that failed after it had delivered pages; `call.page` says how many. */\n    class ListFailed(call: bones.sdk.v1.Boundary.CallError) : {service}Error(call)\n}}\n"
    );
    let _ = write!(
        out,
        "\ninternal fun FfiException.toError(): {service}Error {{\n    val call = bones.sdk.v1.Boundary.CallError.parseFrom(callBytes())\n    return if (call.hasPage()) {service}Error.ListFailed(call) else {service}Error.Call(call)\n}}\n\nprivate fun FfiException.callBytes(): ByteArray = when (this) {{\n    is FfiException.Call -> bytes\n}}\n"
    );
    out.push_str(&SOURCE_REFUSAL_KT.replace("@ERROR@", &format!("{service}Error")));
    if !model.objects.is_empty() {
        let _ = write!(
            out,
            "\n/** The core's `{RELEASED_CODE}`: a call on an object, or with one, that was released. */\ninternal fun releasedError(): {service}Error = {service}Error.Call(\n    bones.sdk.v1.Boundary.CallError.newBuilder()\n        .setCode(\"{RELEASED_CODE}\")\n        .setEmitter(\"bones\")\n        .setPlatform(\"GONE\")\n        .setConnectCode(\"failed_precondition\")\n        .setMessage(\"this object handle was released or never issued\")\n        .build(),\n)\n"
        );
    }
    for error in errors {
        let _ = write!(
            out,
            "\n/** The codes `{}` carries. */\nobject {}Codes {{\n",
            error.name, error.name
        );
        for code in &error.codes {
            let _ = writeln!(
                out,
                "    const val {}: String = \"{}\"",
                code.code, code.code
            );
        }
        out.push_str("}\n");
        code_of_kt(&mut out, error, service);
        for code in error.codes.iter().filter(|code| !code.args.is_empty()) {
            args_kt(&mut out, &error.name, &error.emitter, code, service);
        }
    }
    out.push_str(
        "\n/** An error rendered for a person, in the locale and time zone asked for. */\ndata class FormattedError(val text: String, val hint: String?)\n\n/** The core refused a formatting option, such as an unknown time zone. */\nclass FormatErrorOptionException(val rule: String) : Exception(rule)\n\n/**\n * The text of `error` for a person, rendered by the core in `locale`.\n * `timeZone` defaults to UTC.\n *\n * @throws FormatErrorOptionException when the core refuses `timeZone`.\n */\nfun formatError(error: ",
    );
    let _ = write!(
        out,
        "{service}Error, locale: String, timeZone: String? = null): FormattedError {{\n    val result = bones.sdk.v1.Boundary.FormatResult.parseFrom(\n        ffiFormatError(error.call.toByteArray(), locale, timeZone),\n    )\n    if (result.hasRefusedRule()) throw FormatErrorOptionException(result.refusedRule)\n    val formatted = result.formatted\n    return FormattedError(formatted.text, if (formatted.hasHint()) formatted.hint else null)\n}}\n"
    );
    Ok(out)
}

fn pages_kt(
    license: &str,
    package: &str,
    service: &str,
    bindings: &Bindings,
) -> anyhow::Result<String> {
    let mut out = format!("{}package {package}\n\n", header(license));
    for name in [
        "FfiCallCtx",
        "FfiException",
        "FfiHandle",
        "FfiListCall",
        "ffiBaggageKeys",
    ] {
        let _ = writeln!(out, "import {}", bindings.import(name)?);
    }
    out.push_str(
        "import kotlinx.coroutines.flow.Flow\nimport kotlinx.coroutines.flow.flow\nimport kotlinx.coroutines.flow.transform\n",
    );
    out.push_str(&PAGES_BODY.replace("{ERROR}", &format!("{service}Error")));
    Ok(out)
}

const PAGES_BODY: &str = r#"
/** One page of a list. */
data class Page<T>(
    val items: List<T>,
    val revision: String,
    val fromCache: Boolean,
    val hasNext: Boolean,
    val total: bones.v1.Pagination.Total?,
)

/** The outcome of one requested id of a batch. */
sealed class BatchItem<out T> {
    class Found<T>(val item: T) : BatchItem<T>()

    class Failed(val call: bones.sdk.v1.Boundary.CallError) : BatchItem<Nothing>()
}

/**
 * The caller's W3C trace context and baggage a call carries; with no traceparent the call starts a new trace.
 * Its text form names the baggage keys only.
 */
data class CallTrace(val traceparent: String? = null, val tracestate: String? = null, val baggage: String? = null) {
    override fun toString(): String {
        val keys = ffiBaggageKeys(baggage).joinToString(", ", "[", "]") { "\"$it\"" }
        return "CallTrace(traceparent=$traceparent, tracestate=$tracestate, baggage: $keys)"
    }
}

/** The pages a list fetches ahead, at most 255. */
private fun ahead(pages: UInt): UByte = minOf(pages, 255u).toUByte()

/** What a call tells the core: its trace and, for a list, the pages fetched ahead. */
internal fun callCtx(trace: CallTrace?, prefetch: UInt? = null): FfiCallCtx =
    FfiCallCtx(
        traceparent = trace?.traceparent,
        tracestate = trace?.tracestate,
        baggage = trace?.baggage,
        prefetch = prefetch?.let(::ahead),
    )

/** Runs a native call; a failure leaves as the typed error of the service. */
private suspend fun <T> mapped(block: suspend () -> T): T =
    try {
        block()
    } catch (e: FfiException) {
        throw e.toError()
    }

/** The deliveries of a handle, read until it ends; the handle is released when the flow ends or is cancelled. */
private fun <R> deliveries(open: suspend () -> FfiHandle, decode: (ByteArray) -> R): Flow<R> = flow {
    val handle = mapped { open() }
    try {
        while (true) {
            val bytes = mapped { handle.next() } ?: break
            emit(decode(bytes))
        }
    } finally {
        handle.cancel()
        handle.close()
    }
}

private fun <T> pageOf(bytes: ByteArray, decode: (ByteArray) -> T): Page<T> {
    val page = bones.sdk.v1.Boundary.Page.parseFrom(bytes)
    return Page(
        items = page.itemsList.map { decode(it.toByteArray()) },
        revision = page.revision,
        fromCache = page.fromCache,
        hasNext = page.hasNext,
        total = if (page.hasTotal()) page.total else null,
    )
}

/**
 * A list read page by page. The walk is open as soon as the call returns and
 * sends nothing: its first request is made by the first read. The core decides
 * every rule: a read while another is pending, a read after `cancel`, a first
 * page asked after a read began, and the end of the walk.
 */
class ListCall<T> internal constructor(
    private val ffi: FfiListCall,
    private val decode: (ByteArray) -> T,
) : AutoCloseable {
    /** The `traceparent` of the span covering the walk; null when it is not recording. */
    val span: String? get() = ffi.span()

    /** The next page; null once the walk ended or was cancelled. */
    suspend fun next(): Page<T>? = mapped { ffi.next() }?.let { pageOf(it, decode) }

    /** The first page alone, read with no page ahead; refused once a read began. */
    suspend fun firstPage(): Page<T> = pageOf(mapped { ffi.firstPage() }, decode)

    /** The pages fetched ahead, at most 255; taken at the first read. Returns this list. */
    fun withPrefetch(pages: UInt): ListCall<T> {
        ffi.withPrefetch(ahead(pages))
        return this
    }

    /** Starts at [cursor], empty = the first page; ignored once a read began. Returns this list. */
    fun resumeAt(cursor: String): ListCall<T> {
        ffi.resumeAt(cursor)
        return this
    }

    /**
     * The pages in order. A collector that leaves, is cancelled or fails, or a
     * page that does not decode, leaves the walk. A walk that ran out, or whose
     * read the core refused or failed, is not left.
     */
    fun pages(): Flow<Page<T>> = flow {
        var owned = true
        try {
            while (true) {
                val bytes = try {
                    mapped { ffi.next() }
                } catch (e: {ERROR}) {
                    owned = false
                    throw e
                }
                if (bytes == null) {
                    owned = false
                    break
                }
                emit(pageOf(bytes, decode))
            }
        } finally {
            if (owned) ffi.leave()
        }
    }

    /** Every item of every page, in order; a failed page fails the whole read. */
    suspend fun collectAll(): List<T> {
        val all = mutableListOf<T>()
        items().collect { all.add(it) }
        return all
    }

    /** The items of every page, in order. */
    fun items(): Flow<T> = pages().transform { page -> page.items.forEach { emit(it) } }

    /** Ends the walk and abandons a pending read; idempotent. */
    fun cancel() = ffi.cancel()

    override fun close() = cancel()
}

internal fun <T> itemsOf(open: suspend () -> FfiHandle, decode: (ByteArray) -> T): Flow<T> =
    deliveries(open, decode)

internal fun <T> batchesOf(
    open: suspend () -> FfiHandle,
    decode: (ByteArray) -> T,
): Flow<List<BatchItem<T>>> =
    deliveries(open) { bytes ->
        bones.sdk.v1.Boundary.BatchChunk.parseFrom(bytes).resultsList.map { result ->
            if (result.hasItem()) {
                BatchItem.Found(decode(result.item.toByteArray()))
            } else {
                BatchItem.Failed(result.error)
            }
        }
    }
"#;

#[cfg(test)]
mod tests {
    #[test]
    fn a_code_with_no_arguments_has_a_checked_reader() {
        let error = super::ErrorCodes {
            name: "SeatError".to_owned(),
            emitter: "seats".to_owned(),
            codes: vec![super::Code {
                code: "FULL".to_owned(),
                args: Vec::new(),
            }],
        };
        let mut out = String::new();
        super::code_of_kt(&mut out, &error, "Svc");
        for wanted in [
            "enum class SeatErrorCode {\n    FULL;",
            "fun SeatErrorCode.Companion.of(error: Throwable): SeatErrorCode? {",
            "call.emitter != \"seats\"",
            "firstOrNull { it.name == call.code }",
        ] {
            assert!(out.contains(wanted), "{wanted}\n{out}");
        }
    }

    use super::*;
    use crate::wrapper_common::testkit::{export_of, message_wire, param_of};
    use prost_reflect::DescriptorPool;

    #[test]
    fn a_file_stem_is_camel_cased_the_way_protoc_names_the_outer_class() {
        assert_eq!(camel("events"), "Events");
        assert_eq!(camel("widget_parts"), "WidgetParts");
        assert_eq!(camel("v2_beta"), "V2Beta");
    }

    #[test]
    fn a_package_becomes_a_directory() {
        assert_eq!(directory("com.a.b"), "com/a/b");
    }

    #[test]
    fn a_keyword_or_a_name_the_bodies_own_is_refused() {
        assert!(ident("when".to_owned()).is_err());
        assert!(ident("request".to_owned()).is_err());
        assert!(ident("trace".to_owned()).is_err());
        assert!(ident("prefetch".to_owned()).is_err());
        assert_eq!(ident("widgetId".to_owned()).expect("spelled"), "widgetId");
    }

    #[test]
    fn scalars_map_to_kotlin_and_convert_for_the_java_builder() {
        for (kind, ty, converted) in [
            (Kind::Double, "Double", "v"),
            (Kind::Float, "Float", "v"),
            (Kind::Int32, "Int", "v"),
            (Kind::Sfixed64, "Long", "v"),
            (Kind::Uint32, "UInt", "v.toInt()"),
            (Kind::Fixed64, "ULong", "v.toLong()"),
            (Kind::Bool, "Boolean", "v"),
            (Kind::String, "String", "v"),
            (
                Kind::Bytes,
                "ByteArray",
                "com.google.protobuf.ByteString.copyFrom(v)",
            ),
        ] {
            let (found, conv) = kotlin_type(&kind);
            assert_eq!(found, ty);
            assert_eq!(conv.to_java("v"), converted);
        }
    }

    #[test]
    fn the_names_of_wrappers_are_the_java_wrapper_classes() {
        assert_eq!(
            wkt_class(Wrapper::UInt32),
            "com.google.protobuf.UInt32Value"
        );
        assert_eq!(
            wkt_class(Wrapper::Timestamp),
            "com.google.protobuf.Timestamp"
        );
    }

    #[test]
    fn a_map_field_and_java_options_are_read_from_the_descriptor() {
        let dir =
            std::env::temp_dir().join(format!("api-bones-kotlin-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        std::fs::write(
            dir.join("shapes.proto"),
            "syntax = \"proto3\";\npackage unit.v1;\nmessage Shapes { map<string, string> tags = 1; }\nmessage Plain { string id = 1; }\n",
        )
        .expect("a proto");
        std::fs::write(
            dir.join("named.proto"),
            "syntax = \"proto3\";\npackage unit.v1;\noption java_package = \"org.example\";\noption java_multiple_files = true;\nmessage Named { string id = 1; }\n",
        )
        .expect("a proto");
        std::fs::write(
            dir.join("outer.proto"),
            "syntax = \"proto3\";\npackage unit.v1;\noption java_outer_classname = \"Wrapped\";\nmessage Inner { string id = 1; }\n",
        )
        .expect("a proto");
        std::fs::write(
            dir.join("taken.proto"),
            "syntax = \"proto3\";\npackage unit.v1;\nmessage Taken { string id = 1; }\n",
        )
        .expect("a proto");
        let set = protox::compile(
            ["shapes.proto", "named.proto", "outer.proto", "taken.proto"],
            [&dir],
        )
        .expect("compiles");
        let pool = DescriptorPool::from_file_descriptor_set(set).expect("a pool");
        let shapes = pool.get_message_by_name("unit.v1.Shapes").expect("shapes");
        let tags = shapes.get_field_by_name("tags").expect("tags");
        let refused = arg_of(&tags).err().expect("a map is refused");
        assert!(refused.to_string().contains("is a map"), "{refused}");
        let plain = pool.get_message_by_name("unit.v1.Plain").expect("plain");
        assert_eq!(message_class(&plain), "unit.v1.ShapesOuterClass.Plain");
        let named = pool.get_message_by_name("unit.v1.Named").expect("named");
        assert_eq!(message_class(&named), "org.example.Named");
        let inner = pool.get_message_by_name("unit.v1.Inner").expect("inner");
        assert_eq!(message_class(&inner), "unit.v1.Wrapped.Inner");
        let taken = pool.get_message_by_name("unit.v1.Taken").expect("taken");
        assert_eq!(message_class(&taken), "unit.v1.TakenOuterClass.Taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_export_is_spelled_as_the_scaffolding_names_it_and_as_kotlin_reads_it() {
        assert_eq!(
            ffi_symbol("api-bones", "NumbersClient", "MAX_PAGE_SIZE").expect("a symbol"),
            "api_bones_numbersclient_max_page_size"
        );
        assert_eq!(
            kotlin_name("api_bones_numbersclient_max_page_size"),
            "apiBonesNumbersclientMaxPageSize"
        );
        assert!(ffi_symbol("svc", "T", "a__b").is_err());
    }

    fn contract_of(messages: &str) -> Contract {
        crate::wrapper_common::testkit::compile(&format!(
            "syntax = \"proto3\";\npackage t.v1;\n{messages}\n"
        ))
    }

    #[test]
    fn parameters_become_arguments_of_the_kotlin_types_of_their_fields() {
        let contract = contract_of(
            "message Args { string id = 1; optional uint32 limit = 2; repeated string tags = 3; }",
        );
        let export = export_of(
            "get",
            &["limit", "id", "tags"],
            message_wire("Args"),
            Return::Unit,
        );
        let args = args_of(&contract, &export).expect("bound");
        let found: Vec<(&str, &str, &str, bool, bool)> = args
            .iter()
            .map(|arg| {
                (
                    arg.name.as_str(),
                    arg.member.as_str(),
                    arg.ty.as_str(),
                    arg.optional,
                    arg.list,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("limit", "Limit", "UInt", true, false),
                ("id", "Id", "String", false, false),
                ("tags", "Tags", "String", false, true),
            ]
        );
    }

    #[test]
    fn message_and_enum_fields_are_the_java_classes_protoc_writes_for_them() {
        let contract = contract_of(
            "enum Color { COLOR_UNSPECIFIED = 0; RED = 1; }\n\
             message Inner { string id = 1; }\n\
             message Args { Inner inner = 1; Color color = 2; repeated Color palette = 3; }",
        );
        let export = export_of(
            "paint",
            &["inner", "color", "palette"],
            message_wire("Args"),
            Return::Unit,
        );
        let found: Vec<(String, String, bool)> = args_of(&contract, &export)
            .expect("bound")
            .into_iter()
            .map(|arg| (arg.name, arg.ty, arg.list))
            .collect();
        assert_eq!(
            found,
            [
                ("inner".to_owned(), "t.v1.T.Inner".to_owned(), false),
                ("color".to_owned(), "t.v1.T.Color".to_owned(), false),
                ("palette".to_owned(), "t.v1.T.Color".to_owned(), true),
            ]
        );
        let inner = contract.message("t.v1.Inner").expect("a message");
        assert_eq!(message_class(&inner), "t.v1.T.Inner");
        let args = contract.message("t.v1.Args").expect("a message");
        let held = args.get_field_by_name("color").expect("a field");
        let Kind::Enum(descriptor) = held.kind() else {
            panic!("an enum field");
        };
        assert_eq!(enum_class(&descriptor), "t.v1.T.Color");
    }

    #[test]
    fn a_java_package_and_multiple_files_shorten_the_class() {
        let contract = contract_of(
            "option java_package = \"com.example\";\noption java_multiple_files = true;\n\
             enum Color { COLOR_UNSPECIFIED = 0; }\nmessage Inner { string id = 1; }",
        );
        let inner = contract.message("t.v1.Inner").expect("a message");
        assert_eq!(message_class(&inner), "com.example.Inner");
        assert_eq!(kotlin_type(&Kind::Message(inner)).0, "com.example.Inner");
    }

    #[test]
    fn a_message_parameter_is_every_field_of_the_message() {
        let contract = contract_of("message Args { string id = 1; bool all = 2; }");
        let export = Export {
            input: Input::Message(param_of("args")),
            ..export_of("get", &[], message_wire("Args"), Return::Unit)
        };
        let names: Vec<String> = args_of(&contract, &export)
            .expect("bound")
            .into_iter()
            .map(|arg| arg.name)
            .collect();
        assert_eq!(names, ["id", "all"]);
    }

    #[test]
    fn a_parameter_the_generated_kotlin_cannot_spell_names_its_export() {
        let contract = contract_of(
            "message Args { map<string, string> tags = 1; }\nmessage Named { string when = 1; }",
        );
        let export = Export {
            input: Input::Message(param_of("args")),
            ..export_of("get", &[], message_wire("Args"), Return::Unit)
        };
        let refused = format!("{:#}", args_of(&contract, &export).err().expect("refused"));
        assert!(refused.contains("`get` (args `t.v1.Args`)"), "{refused}");
        assert!(refused.contains("is a map"), "{refused}");
        let export = Export {
            input: Input::Message(param_of("args")),
            ..export_of("get", &[], message_wire("Named"), Return::Unit)
        };
        let refused = format!("{:#}", args_of(&contract, &export).err().expect("refused"));
        assert!(refused.contains("`when` is a Kotlin keyword"), "{refused}");
    }

    const TARGETED: &str = "message Args { string id = 1; oneof grant_target { string delegation_id = 2; uint64 serial = 3; } }";

    fn whole(message: &str) -> Export {
        Export {
            input: Input::Message(param_of("args")),
            ..export_of("get", &[], message_wire(message), Return::Unit)
        }
    }

    #[test]
    fn a_declared_oneof_is_one_parameter_of_a_sealed_class() {
        let contract = contract_of(TARGETED);
        let export = whole("Args");
        let args = args_of(&contract, &export).expect("bound");
        let found: Vec<(&str, &str, &str)> = args
            .iter()
            .map(|arg| (arg.name.as_str(), arg.ty.as_str(), arg.slot.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("id", "String", "id"),
                ("grantTarget", "ArgsGrantTarget", "delegationId"),
            ]
        );
        let cases: Vec<(&str, &str)> = args[1]
            .cases
            .iter()
            .map(|case| (case.member.as_str(), case.constant.as_str()))
            .collect();
        assert_eq!(
            cases,
            [("DelegationId", "DELEGATION_ID"), ("Serial", "SERIAL")]
        );
        let request = request_kt(&contract, &export, &args).expect("a request");
        assert!(
            request.contains("        when (grantTarget) {\n"),
            "{request}"
        );
        assert!(
            request.contains(
                "            is ArgsGrantTarget.DelegationId -> builder.setDelegationId(grantTarget.value)\n"
            ),
            "{request}"
        );
        assert!(
            request.contains("            is ArgsGrantTarget.Serial -> builder.setSerial("),
            "{request}"
        );
        let oneofs = bound_fields(&contract, &export, &RESERVED)
            .expect("bound")
            .1;
        let Some(Binding::Oneof(oneof)) = oneofs.get(1) else {
            panic!("a oneof");
        };
        let (class, surface) = sealed_class(oneof).expect("a class");
        assert_eq!(
            surface,
            "sealed class ArgsGrantTarget {\n    data class DelegationId(val value: String) : ArgsGrantTarget()\n    data class Serial(val value: ULong) : ArgsGrantTarget()\n}\n"
        );
        assert!(
            class.contains("The one member of the oneof `t.v1.Args.grant_target`"),
            "{class}"
        );
    }

    #[test]
    fn a_oneof_case_that_would_hide_a_type_is_refused() {
        let contract = contract_of("message Args { oneof target { string string = 1; } }");
        let refused = format!(
            "{:#}",
            args_of(&contract, &whole("Args")).err().expect("refused")
        );
        assert!(
            refused.contains("the case `String` would hide a type of that name"),
            "{refused}"
        );
    }

    #[test]
    fn an_export_with_no_parameter_sends_the_empty_message() {
        let contract = contract_of("message Args { string id = 1; }");
        let export = export_of("ping", &[], Wire::Empty, Return::Unit);
        let args = args_of(&contract, &export).expect("bound");
        assert!(args.is_empty());
        let request = request_kt(&contract, &export, &args).expect("a request");
        assert!(
            request.contains("com.google.protobuf.Empty.getDefaultInstance().toByteArray()"),
            "{request}"
        );
    }

    #[test]
    fn a_list_or_batch_item_that_is_not_a_message_is_refused() {
        let contract = contract_of("message Args { string id = 1; }");
        for (item, name) in [
            (
                Wire::Wrapper(Wrapper::String),
                "google.protobuf.StringValue",
            ),
            (Wire::Empty, "google.protobuf.Empty"),
        ] {
            let refused = item_class(&contract, &item, "`list`").expect_err("refused");
            assert_eq!(
                refused.to_string(),
                format!("`list`: a list or batch yields a generated message, not `{name}`")
            );
        }
        assert_eq!(
            item_class(&contract, &message_wire("Args"), "`list`").expect("a class"),
            "t.v1.T.Args"
        );
    }

    #[test]
    fn a_stream_that_yields_no_value_is_refused() {
        let contract = contract_of("message Args { string id = 1; }");
        let client = Client {
            ty: "TClient".to_owned(),
            module: false,
            object: false,
            surface: "sdk-call".to_owned(),
            proto: None,
            exports: Vec::new(),
            options: None,
        };
        let export = export_of(
            "watch",
            &[],
            Wire::Empty,
            Return::Handle {
                kind: HandleKind::Stream,
                item: Wire::Empty,
            },
        );
        let function = kotlin_name(&ffi_symbol("svc", "TClient", "watch").expect("a symbol"));
        let bindings = Bindings {
            files: vec![(
                "t.kt".to_owned(),
                format!("package p\nsuspend fun `{function}`(`client`: TClientFfi)\n"),
            )],
        };
        let refused = method_kt(
            &contract,
            "svc",
            &bindings,
            &client,
            &export,
            &mut BTreeSet::new(),
        )
        .err()
        .expect("refused");
        assert_eq!(refused.to_string(), "`watch`: a stream yields a value");
    }

    #[test]
    fn a_value_is_read_as_the_kotlin_type_of_its_wire() {
        let contract = contract_of("message Args { string id = 1; }");
        for (wire, ty, read) in [
            (
                Wrapper::Bool,
                "Boolean",
                "com.google.protobuf.BoolValue.parseFrom(b).value",
            ),
            (
                Wrapper::Int32,
                "Int",
                "com.google.protobuf.Int32Value.parseFrom(b).value",
            ),
            (
                Wrapper::UInt32,
                "UInt",
                "com.google.protobuf.UInt32Value.parseFrom(b).value.toUInt()",
            ),
            (
                Wrapper::Int64,
                "Long",
                "com.google.protobuf.Int64Value.parseFrom(b).value",
            ),
            (
                Wrapper::UInt64,
                "ULong",
                "com.google.protobuf.UInt64Value.parseFrom(b).value.toULong()",
            ),
            (
                Wrapper::Double,
                "Double",
                "com.google.protobuf.DoubleValue.parseFrom(b).value",
            ),
            (
                Wrapper::String,
                "String",
                "com.google.protobuf.StringValue.parseFrom(b).value",
            ),
            (
                Wrapper::Bytes,
                "ByteArray",
                "com.google.protobuf.BytesValue.parseFrom(b).value.toByteArray()",
            ),
            (
                Wrapper::Timestamp,
                "com.google.protobuf.Timestamp",
                "com.google.protobuf.Timestamp.parseFrom(b)",
            ),
        ] {
            let (found, expression) = decoded(&contract, &Wire::Wrapper(wire), "b")
                .expect("decoded")
                .expect("a value");
            assert_eq!((found.as_str(), expression.as_str()), (ty, read));
        }
        assert_eq!(
            decoded(&contract, &message_wire("Args"), "b").expect("decoded"),
            Some((
                "t.v1.T.Args".to_owned(),
                "t.v1.T.Args.parseFrom(b)".to_owned()
            ))
        );
        assert_eq!(
            decoded(&contract, &Wire::Empty, "b").expect("decoded"),
            None
        );
    }

    /// The bindgen name of the function of `method` on the client `T`.
    fn symbol_of(method: &str) -> String {
        kotlin_name(&ffi_symbol("svc", "T", method).expect("a symbol"))
    }

    /// The member of a client `T` whose one export is `export`, over bindings
    /// that declare what it calls.
    fn member_of(contract: &Contract, export: &Export) -> Method {
        let client = Client {
            ty: "T".to_owned(),
            module: false,
            object: false,
            surface: "sdk-call".to_owned(),
            proto: None,
            exports: Vec::new(),
            options: None,
        };
        let function = symbol_of(&export.method);
        let bindings = Bindings {
            files: vec![(
                "t.kt".to_owned(),
                format!("package p\nfun `{function}`(`client`: TFfi)\n"),
            )],
        };
        method_kt(
            contract,
            "svc",
            &bindings,
            &client,
            export,
            &mut BTreeSet::new(),
        )
        .expect("a member")
    }

    #[test]
    fn a_call_that_answers_no_value_is_guarded_and_returns_nothing() {
        let contract = contract_of("message Args { string id = 1; }");
        let unit = member_of(
            &contract,
            &export_of("ping", &[], Wire::Empty, Return::Unit),
        );
        assert_eq!(unit.signature, "fun ping(trace: CallTrace? = null)");
        assert!(
            unit.text.contains(&format!(
                "        try {{\n            {}(ffi, request, callCtx(trace))\n",
                symbol_of("ping")
            )),
            "{}",
            unit.text
        );
        let empty = member_of(
            &contract,
            &export_of(
                "stop",
                &[],
                Wire::Empty,
                Return::Result {
                    ok: Wire::Empty,
                    error: api_bones_sdk_model::ErrorRef::Sdk,
                },
            ),
        );
        assert_eq!(
            empty.signature,
            "suspend fun stop(trace: CallTrace? = null)"
        );
    }

    #[test]
    fn a_sync_result_is_a_plain_call_and_an_async_one_suspends() {
        let contract = contract_of("message Args { string id = 1; }");
        let result = Return::Result {
            ok: Wire::Wrapper(Wrapper::UInt32),
            error: api_bones_sdk_model::ErrorRef::Sdk,
        };
        let asynchronous = member_of(
            &contract,
            &export_of("size", &[], Wire::Empty, result.clone()),
        );
        assert_eq!(
            asynchronous.signature,
            "suspend fun size(trace: CallTrace? = null): UInt"
        );
        let synchronous = member_of(
            &contract,
            &Export {
                sync: true,
                ..export_of("size", &[], Wire::Empty, result)
            },
        );
        assert_eq!(synchronous.signature, "fun size(): UInt");
        assert!(
            synchronous
                .text
                .contains(&format!("{}(ffi, request)", symbol_of("size"))),
            "{}",
            synchronous.text
        );
        assert!(
            !synchronous.text.contains("callCtx"),
            "{}",
            synchronous.text
        );
    }

    /// The member of `ty`, an object class (or a client), whose one export is
    /// `export`.
    fn member_on(contract: &Contract, ty: &str, object: bool, export: &Export) -> Method {
        let client = Client {
            ty: ty.to_owned(),
            module: false,
            object,
            surface: "sdk-call".to_owned(),
            proto: None,
            exports: Vec::new(),
            options: None,
        };
        let function = kotlin_name(&ffi_symbol("svc", ty, &export.method).expect("a symbol"));
        let bindings = Bindings {
            files: vec![(
                "t.kt".to_owned(),
                format!("package p\nfun `{function}`(`client`: {ty}Ffi)\n"),
            )],
        };
        method_kt(
            contract,
            "svc",
            &bindings,
            &client,
            export,
            &mut BTreeSet::new(),
        )
        .expect("a member")
    }

    #[test]
    fn a_static_of_an_object_is_a_member_of_its_companion() {
        let contract = contract_of("message Args { string id = 1; }");
        let made = member_on(
            &contract,
            "WidgetView",
            true,
            &Export {
                shape: Shape::Function,
                sync: true,
                ..export_of(
                    "standard",
                    &[],
                    Wire::Empty,
                    object_return("WidgetView", None),
                )
            },
        );
        assert_eq!(made.signature, "fun standard(): WidgetView");
        assert!(!made.text.contains("ffi,"), "{}", made.text);
        let held = super::companion_kt(&[made.text]);
        assert!(
            held.starts_with("    companion object {\n        fun standard(): WidgetView {\n"),
            "{held}"
        );
        assert!(held.ends_with("        }\n    }\n"), "{held}");
    }

    fn object_return(name: &str, error: Option<api_bones_sdk_model::ErrorRef>) -> Return {
        Return::Object {
            name: name.to_owned(),
            error,
        }
    }

    #[test]
    fn an_export_returning_an_object_wraps_the_ffi_object_in_its_class() {
        let contract = contract_of("message Args { string id = 1; }");
        let opened = member_on(
            &contract,
            "Widgets",
            false,
            &export_of(
                "open_view",
                &["id"],
                message_wire("Args"),
                object_return("WidgetView", Some(api_bones_sdk_model::ErrorRef::Sdk)),
            ),
        );
        assert_eq!(
            opened.signature,
            "suspend fun openView(id: String, trace: CallTrace? = null): WidgetView"
        );
        assert!(
            opened.text.contains(&format!(
                "return WidgetView({}(ffi, request, callCtx(trace)))",
                kotlin_name(&ffi_symbol("svc", "Widgets", "open_view").expect("a symbol"))
            )),
            "{}",
            opened.text
        );
        let sub = member_on(
            &contract,
            "WidgetView",
            true,
            &Export {
                sync: true,
                ..export_of("label", &[], Wire::Empty, object_return("Label", None))
            },
        );
        assert_eq!(sub.signature, "fun label(): Label");
        assert!(sub.text.contains("return Label("), "{}", sub.text);
        assert!(!sub.text.contains("callCtx"), "{}", sub.text);
    }

    #[test]
    fn an_object_parameter_is_the_ffi_object_after_the_request_and_the_context() {
        let contract = contract_of("message Args { string id = 1; }");
        let view = |name: &str| {
            let mut param = param_of(name);
            param.ty = "&WidgetView".to_owned();
            param.by_ref = true;
            param.object = true;
            param
        };
        let same = Export {
            sync: true,
            input: Input::Fields(vec![view("a"), param_of("id"), view("b")]),
            ..export_of(
                "same_widget",
                &[],
                message_wire("Args"),
                Return::Value(Wire::Wrapper(Wrapper::Bool)),
            )
        };
        let member = member_on(&contract, "Widgets", false, &same);
        assert_eq!(
            member.signature,
            "fun sameWidget(a: WidgetView, id: String, b: WidgetView): Boolean"
        );
        assert!(
            member.text.contains(&format!(
                "{}(ffi, request, a.ffi, b.ffi)",
                kotlin_name(&ffi_symbol("svc", "Widgets", "same_widget").expect("a symbol"))
            )),
            "{}",
            member.text
        );
        assert!(member.text.contains("builder.setId(id)"), "{}", member.text);
        let pin = Export {
            input: Input::Fields(vec![view("view")]),
            ..export_of("pin", &[], Wire::Empty, Return::Unit)
        };
        let member = member_on(&contract, "Widgets", false, &pin);
        assert_eq!(
            member.signature,
            "fun pin(view: WidgetView, trace: CallTrace? = null)"
        );
        assert!(
            member
                .text
                .contains("(ffi, request, callCtx(trace), view.ffi)"),
            "{}",
            member.text
        );
    }

    #[test]
    fn a_call_on_or_with_an_object_maps_the_released_check_to_the_typed_error() {
        let contract = contract_of("message Args { string id = 1; }");
        let sync = |name: &str| Export {
            sync: true,
            ..export_of(
                name,
                &[],
                Wire::Empty,
                Return::Value(Wire::Wrapper(Wrapper::String)),
            )
        };
        let on_object = member_on(&contract, "WidgetView", true, &sync("name"));
        assert!(
            on_object.text.contains(
                "        } catch (e: FfiException) {\n            throw e.toError()\n        } catch (e: IllegalStateException) {\n            throw releasedError()\n        }\n"
            ),
            "{}",
            on_object.text
        );
        let mut view = param_of("view");
        view.ty = "&WidgetView".to_owned();
        view.object = true;
        let with_object = member_on(
            &contract,
            "Widgets",
            false,
            &Export {
                input: Input::Fields(vec![view]),
                ..sync("describe")
            },
        );
        assert!(
            with_object.text.contains("throw releasedError()"),
            "{}",
            with_object.text
        );
        let plain = member_on(&contract, "Widgets", false, &sync("size"));
        assert!(!plain.text.contains("releasedError"), "{}", plain.text);
    }

    #[test]
    fn a_stream_first_read_after_its_object_was_released_fails_with_the_typed_error() {
        let contract =
            contract_of("message Args { string id = 1; } message Tick { uint32 n = 1; }");
        let watch = export_of(
            "watch",
            &[],
            Wire::Empty,
            Return::Handle {
                kind: HandleKind::Stream,
                item: message_wire("Tick"),
            },
        );
        let on_object = member_on(&contract, "WidgetView", true, &watch);
        assert!(
            on_object.text.contains("return itemsOf({ try { ")
                && on_object
                    .text
                    .contains(" } catch (e: IllegalStateException) { throw releasedError() } }, "),
            "{}",
            on_object.text
        );
        let plain = member_on(&contract, "Widgets", false, &watch);
        assert!(!plain.text.contains("releasedError"), "{}", plain.text);
    }

    #[test]
    fn the_typed_released_error_is_written_only_for_a_service_with_objects() {
        let package = Package {
            service: "svc".to_owned(),
            crate_name: "svc-l2".to_owned(),
            name: "com.example.svc".to_owned(),
            license: "Apache-2.0".to_owned(),
            spec: api_bones_sdk_model::SpecL2Methods::default(),
            listed: std::collections::BTreeMap::new(),
        };
        let bindings = Bindings {
            files: vec![(
                "ffi.kt".to_owned(),
                "package p\nclass FfiException\nfun `formatError`(a: ByteArray)\n".to_owned(),
            )],
        };
        let without =
            errors_kt(&Model::default(), &[], &package, "Svc", &bindings).expect("errors");
        assert!(!without.contains("releasedError"), "{without}");
        let model = Model {
            objects: vec!["WidgetView".to_owned()],
            ..Model::default()
        };
        let with = errors_kt(&model, &[], &package, "Svc", &bindings).expect("errors");
        assert!(
            with.contains("internal fun releasedError(): SvcError = SvcError.Call("),
            "{with}"
        );
        for line in [
            ".setCode(\"HANDLE_RELEASED\")",
            ".setEmitter(\"bones\")",
            ".setPlatform(\"GONE\")",
            ".setConnectCode(\"failed_precondition\")",
        ] {
            assert!(with.contains(line), "{line}");
        }
    }

    #[test]
    fn a_list_converts_each_item_and_a_scalar_converts_by_its_field() {
        let contract = contract_of(
            "message Args { repeated uint32 ids = 1; repeated string tags = 2; bytes data = 3; uint64 serial = 4; optional uint32 limit = 5; }",
        );
        let export = export_of(
            "put",
            &["ids", "tags", "data", "serial", "limit"],
            message_wire("Args"),
            Return::Unit,
        );
        let args = args_of(&contract, &export).expect("bound");
        let request = request_kt(&contract, &export, &args).expect("a request");
        for line in [
            "builder.addAllIds(ids.map { it.toInt() })",
            "builder.addAllTags(tags)",
            "builder.setData(com.google.protobuf.ByteString.copyFrom(data))",
            "builder.setSerial(serial.toLong())",
            "if (limit != null) builder.setLimit(limit.toInt())",
        ] {
            assert!(request.contains(line), "{line} is not in {request}");
        }
        let member = member_of(&contract, &export);
        assert_eq!(
            member.signature,
            "fun put(ids: List<UInt>, tags: List<String>, data: ByteArray, serial: ULong, limit: UInt? = null, trace: CallTrace? = null)"
        );
    }

    #[test]
    fn a_declaration_is_found_by_its_whole_name() {
        let text = "package p\nopen class FfiHandle: Disposable\nsealed class FfiException: Exception()\npublic interface FfiHost {\nfun `formatError`(`error`: ByteArray)\ninterface FfiHandleInterface\nobject FfiExceptionHandler\n";
        for name in ["FfiHandle", "FfiException", "FfiHost", "formatError"] {
            assert!(declares(text, name), "{name}");
        }
        for name in ["Ffi", "FfiHostImpl", "format", "FfiExceptionHandle"] {
            assert!(!declares(text, name), "{name}");
        }
        assert!(declares("object Handler {", "Handler"));
        assert!(!declares("subclass Handler", "Handler"));
    }

    #[test]
    fn a_call_trace_carries_baggage_and_prints_its_keys_only() {
        assert!(PAGES_BODY.contains(
            "data class CallTrace(val traceparent: String? = null, val tracestate: String? = null, val baggage: String? = null) {"
        ));
        assert!(PAGES_BODY.contains("baggage = trace?.baggage,"));
        assert!(PAGES_BODY.contains("override fun toString(): String {"));
        assert!(PAGES_BODY.contains(
            "return \"CallTrace(traceparent=$traceparent, tracestate=$tracestate, baggage: $keys)\""
        ));
        assert!(!PAGES_BODY.contains("$baggage"));
        assert!(PAGES_BODY.contains("ffiBaggageKeys(baggage)"));
        assert!(!PAGES_BODY.contains("split(','"));
    }

    #[test]
    fn no_emitted_source_prints_the_native_call_context() {
        let client = include_str!("../tests/fixtures/wrapper-kotlin/ApiBonesClient.kt");
        let pages = include_str!("../tests/fixtures/wrapper-kotlin/Pages.kt");
        for line in client.lines().chain(pages.lines()) {
            if line.contains("FfiCallCtx") {
                assert!(
                    line.starts_with("import ")
                        || line.starts_with("internal fun callCtx(")
                        || line.trim() == "FfiCallCtx(",
                    "{line}"
                );
            }
            if line.contains("callCtx(") && !line.starts_with("internal fun callCtx(") {
                assert!(line.contains("(ffi, request, callCtx("), "{line}");
                for printer in ["${", "print", "Log.", "log.", "toString"] {
                    assert!(!line.contains(printer), "{line}");
                }
            }
        }
    }
}

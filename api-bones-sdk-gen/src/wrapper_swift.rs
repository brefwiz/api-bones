// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `wrapper swift`: the Swift package that fronts the uniffi build of a Layer 2
//! crate.
//!
//! Every file is generated from the crate's `#[error]` and `#[client]` items,
//! the SPEC's `l2_methods` and the descriptor set that declares the messages
//! the exports cross as. The package holds no decision logic: a method builds
//! the protobuf message of its arguments, calls the uniffi function with the
//! bytes and decodes the bytes it answers, once, with SwiftProtobuf. The
//! uniffi bindgen output is copied into the package as it is; the package
//! never reinvents the FFI layer.
//!
//! The package takes no root, pin or verifier, and the server's address goes
//! only to the constructor of each client's FFI object.

use api_bones_protos::error_args::ErrorArgKind;
use api_bones_sdk_model::Input;

use crate::wrapper_common::prelude::*;
use crate::wrapper_errors::{Code, ErrorCodes, error_codes};

/// Names the generated bodies use for their own locals and the call's own
/// parameters; a parameter cannot take one.
const LOCALS: &[&str] = &["args", "request", "bytes", "ffi", "trace", "prefetch"];

/// Swift keywords: a parameter cannot take one, and a code that spells one is
/// quoted.
const KEYWORDS: &[&str] = &[
    "Any",
    "Self",
    "as",
    "associatedtype",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "continue",
    "default",
    "defer",
    "deinit",
    "do",
    "else",
    "enum",
    "extension",
    "fallthrough",
    "false",
    "fileprivate",
    "for",
    "func",
    "guard",
    "if",
    "import",
    "in",
    "init",
    "inout",
    "internal",
    "is",
    "let",
    "nil",
    "open",
    "operator",
    "precedencegroup",
    "private",
    "protocol",
    "public",
    "repeat",
    "rethrows",
    "return",
    "self",
    "static",
    "struct",
    "subscript",
    "super",
    "switch",
    "throw",
    "throws",
    "true",
    "try",
    "typealias",
    "var",
    "where",
    "while",
    "some",
    "any",
    "get",
    "set",
    "Type",
    "Protocol",
];

/// Writes the Swift package described by `args`.
///
/// `--bindings` is the directory the uniffi bindgen wrote; every file under it
/// is copied into the FFI target as it is.
///
/// # Errors
///
/// Any refusal of [`package_of`] or [`generate`], a missing or empty bindings
/// directory, and an I/O error.
pub(crate) fn run(args: &crate::WrapperArgs) -> anyhow::Result<()> {
    let package = package_of(&args.spec, &args.krate)?;
    let (model, contract, root) = read_inputs(
        args,
        &package.service,
        "--bindings is required: `wrapper swift` copies the uniffi bindgen output",
    )?;
    let bindings = read_bindings(root)?;
    write(
        &args.out,
        &generate(&model, &package, &contract, &bindings)?,
    )
}

/// What the SPEC front matter and the crate's name say about the package.
///
/// The package is the one `targets.swift.packages` entry the surfaces share:
/// one crate, one wrapper, one package.
///
/// # Errors
///
/// A SPEC without front matter, service or surfaces; zero or several swift
/// packages; a package that is no Swift module name; a manifest that names no
/// crate.
fn package_of(spec: &Path, krate: &Path) -> anyhow::Result<Package> {
    Package::read(spec, krate, FfiLanguage::Swift, |name| {
        ensure!(
            is_module_name(name),
            "`{name}` cannot name a Swift module: it starts with a letter and holds letters, digits and `_`"
        );
        Ok(())
    })
}

fn is_module_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The surfaces that export must list the package, and each endpoint they name
/// must be served: see [`Package::verify`].
fn verify(model: &Model, package: &Package) -> anyhow::Result<()> {
    package.verify(model)
}

/// `Contract_Sdk_V1_` for the package `contract.sdk.v1`: how protoc-gen-swift
/// prefixes the types of a package.
fn swift_prefix(package: &str) -> String {
    if package.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = package
        .split('.')
        .map(|segment| segment.split('_').map(pascal).collect())
        .collect();
    format!("{}_", parts.join("_"))
}

/// Type names Swift keeps for itself: protoc-gen-swift suffixes a type that
/// would take one bare with its kind. A package prefix already sets a top level
/// type apart.
const RESERVED_TYPES: &[&str] = &["Any", "Protocol", "Self", "Type"];

fn swift_type(name: String, kind: &str) -> String {
    if RESERVED_TYPES.contains(&name.as_str()) {
        format!("{name}{kind}")
    } else {
        name
    }
}

/// What protoc-gen-swift puts before the name of a top level type of `file`:
/// its `swift_prefix` option, else the prefix of its package.
fn file_prefix(file: &FileDescriptor) -> String {
    file.file_descriptor_proto()
        .options
        .as_ref()
        .and_then(|options| options.swift_prefix.clone())
        .unwrap_or_else(|| swift_prefix(file.package_name()))
}

/// The Swift type protoc-gen-swift writes for `message`; a nested message is
/// nested in the Swift type of its parent.
fn swift_message(message: &MessageDescriptor) -> String {
    match message.parent_message() {
        Some(parent) => format!(
            "{}.{}",
            swift_message(&parent),
            swift_type(message.name().to_owned(), "Message")
        ),
        None => swift_type(
            format!("{}{}", file_prefix(&message.parent_file()), message.name()),
            "Message",
        ),
    }
}

fn swift_enum(value: &EnumDescriptor) -> String {
    match value.parent_message() {
        Some(parent) => format!(
            "{}.{}",
            swift_message(&parent),
            swift_type(value.name().to_owned(), "Enum")
        ),
        None => swift_type(
            format!("{}{}", file_prefix(&value.parent_file()), value.name()),
            "Enum",
        ),
    }
}

/// The words protoc-gen-swift writes in one case.
const INITIALISMS: &[&str] = &["http", "https", "id", "url"];

/// Property names the generated message already has a use for.
const RESERVED_PROPERTIES: &[&str] = &[
    "debugDescription",
    "description",
    "dynamicType",
    "hashValue",
    "isInitialized",
    "unknownFields",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Start,
    Digit,
    Lower,
    Upper,
    Underscore,
}

/// Appends `word`, which is lower case, to the camel case `name`: the first
/// word stays as it is, an initialism is upper-cased whole and any other word
/// is capitalized.
fn push_word(name: &mut String, word: &mut String) {
    if name.is_empty() {
        name.push_str(word);
    } else if INITIALISMS.contains(&word.as_str()) {
        name.push_str(&word.to_ascii_uppercase());
    } else {
        name.push_str(&pascal(word));
    }
    word.clear();
}

/// The lower camel case protoc-gen-swift gives a proto name. A word ends at an
/// underscore, where digits start or stop, and before a capital that follows a
/// small letter. It is not the JSON name: `widget_id` is `widgetID`.
fn swift_camel(proto_name: &str) -> String {
    let mut name = String::new();
    let mut word = String::new();
    let mut last = CharClass::Start;
    for c in proto_name.chars() {
        let class = match c {
            '_' => CharClass::Underscore,
            '0'..='9' => CharClass::Digit,
            'A'..='Z' => CharClass::Upper,
            _ => CharClass::Lower,
        };
        let starts_word = match class {
            CharClass::Lower => !matches!(last, CharClass::Lower | CharClass::Upper),
            _ => class != last,
        };
        if starts_word {
            push_word(&mut name, &mut word);
        }
        if class == CharClass::Underscore {
            if last == CharClass::Underscore {
                name.push('_');
            }
        } else {
            word.push(c.to_ascii_lowercase());
        }
        last = class;
    }
    push_word(&mut name, &mut word);
    if last == CharClass::Underscore {
        name.push('_');
    }
    name
}

/// The property protoc-gen-swift writes for the proto field `field_name`. A
/// name its message uses itself is suffixed `_p`, as is one spelled like the
/// `has…` or `clear…` member of another field: `has_next` is `hasNext_p`.
fn swift_property(field_name: &str) -> String {
    let name = swift_camel(field_name);
    let spelled_as_accessor = ["has", "clear"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
    });
    if spelled_as_accessor || RESERVED_PROPERTIES.contains(&name.as_str()) {
        format!("{name}_p")
    } else {
        name
    }
}

fn swift_ident(name: &str) -> String {
    if KEYWORDS.contains(&name) {
        format!("`{name}`")
    } else {
        name.to_owned()
    }
}

fn kind_swift(kind: &Kind) -> String {
    match kind {
        Kind::Bool => "Bool".to_owned(),
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 => "Int32".to_owned(),
        Kind::Uint32 | Kind::Fixed32 => "UInt32".to_owned(),
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 => "Int64".to_owned(),
        Kind::Uint64 | Kind::Fixed64 => "UInt64".to_owned(),
        Kind::Float => "Float".to_owned(),
        Kind::Double => "Double".to_owned(),
        Kind::String => "String".to_owned(),
        Kind::Bytes => "Data".to_owned(),
        Kind::Message(message) => swift_message(message),
        Kind::Enum(value) => swift_enum(value),
    }
}

/// The Swift type of the property protoc-gen-swift writes for `field`.
fn field_swift(field: &FieldDescriptor) -> String {
    if let (true, Kind::Message(entry)) = (field.is_map(), field.kind()) {
        return format!(
            "[{}: {}]",
            kind_swift(&entry.map_entry_key_field().kind()),
            kind_swift(&entry.map_entry_value_field().kind())
        );
    }
    let ty = kind_swift(&field.kind());
    if field.is_list() {
        format!("[{ty}]")
    } else {
        ty
    }
}

/// One parameter of a method, bound to the field of the args message it
/// travels in.
struct Arg {
    /// The field's JSON name, which is the Swift label.
    name: String,
    /// The property of the args message the value is set on.
    property: String,
    ty: String,
    /// A field declared `optional` in proto: the parameter defaults to nil and
    /// the field is set only when it is given.
    optional: bool,
    /// The field parameter whose position it takes: its own, or a oneof's
    /// first member's.
    slot: String,
    /// The members of a oneof parameter, whose `ty` is its enum; none for a
    /// field.
    cases: Vec<Arg>,
}

/// The argument `field` binds as.
fn field_arg(field: &FieldDescriptor) -> Arg {
    let name = field.json_name().to_owned();
    Arg {
        ty: field_swift(field),
        optional: field
            .field_descriptor_proto()
            .proto3_optional
            .unwrap_or(false),
        property: swift_property(field.name()),
        slot: name.clone(),
        cases: Vec::new(),
        name,
    }
}

/// The enum a oneof parameter is taken as, and its surface lines.
fn oneof_enum(oneof: &Oneof) -> (String, String) {
    let mut cases = String::new();
    for member in &oneof.members {
        let _ = writeln!(
            cases,
            "    case {}({})",
            swift_ident(member.json_name()),
            field_swift(member)
        );
    }
    let header = format!("public enum {}: Sendable", oneof.type_name);
    (
        format!(
            "\n/// The one member of the oneof `{}` a call sets.\n{header} {{\n{cases}}}\n",
            oneof.full_name
        ),
        format!("{header} {{\n{cases}}}\n"),
    )
}

/// The Swift type of the args message of `export` and its parameters bound to
/// the fields of that message, in parameter order.
///
/// # Errors
///
/// An args message the descriptor set lacks, one whose field names are not
/// exactly the parameter names, a zero-parameter export whose args are not
/// `google.protobuf.Empty`, or a parameter that cannot be spelled safely.
fn args_of(contract: &Contract, export: &Export) -> anyhow::Result<(String, Vec<Arg>)> {
    let (message, bindings) = bound_fields(contract, export, LOCALS)?;
    let mut bound = Vec::new();
    for binding in &bindings {
        let arg = match binding {
            Binding::Field(field) => field_arg(field),
            Binding::Oneof(oneof) => Arg {
                name: oneof.name.clone(),
                property: String::new(),
                ty: oneof.type_name.clone(),
                optional: false,
                slot: oneof.slot.clone(),
                cases: oneof.members.iter().map(field_arg).collect(),
            },
        };
        ensure!(
            !KEYWORDS.contains(&arg.name.as_str()),
            "`{}` (args `{}`): parameter `{}` is a Swift keyword",
            export.method,
            export.args.full_name(),
            arg.name
        );
        bound.push(arg);
    }
    Ok((swift_message(&message), bound))
}

/// The Swift type and the expression that reads a value out of the message
/// bytes `bytes` of `wire`: a scalar wrapper is unwrapped to its value,
/// `Timestamp` and `Duration` stay the SwiftProtobuf well-known messages, and
/// `Empty` is no value.
fn decoded(
    contract: &Contract,
    wire: &Wire,
    bytes: &str,
) -> anyhow::Result<Option<(String, String)>> {
    if matches!(wire, Wire::Empty) {
        return Ok(None);
    }
    let name = swift_message(&contract.message(wire.full_name())?);
    let read = format!("try {name}(serializedBytes: {bytes})");
    Ok(Some(match wire {
        Wire::Wrapper(wrapper) => {
            let scalar = match wrapper {
                Wrapper::Bool => "Bool",
                Wrapper::Int32 => "Int32",
                Wrapper::UInt32 => "UInt32",
                Wrapper::Int64 => "Int64",
                Wrapper::UInt64 => "UInt64",
                Wrapper::Double => "Double",
                Wrapper::String => "String",
                Wrapper::Bytes => "Data",
                Wrapper::Timestamp | Wrapper::Duration => return Ok(Some((name, read))),
            };
            (scalar.to_owned(), format!("{read}.value"))
        }
        _ => (name, read),
    }))
}

/// The message `item` of a list, batch or stream: those handles decode through
/// the item's message, so the item is a generated message.
fn item_of(contract: &Contract, item: &Wire, at: &str) -> anyhow::Result<String> {
    ensure!(
        matches!(item, Wire::Message(_)),
        "{at}: a list, batch or stream yields a generated message, not `{}`",
        item.full_name()
    );
    Ok(swift_message(&contract.message(item.full_name())?))
}

/// What the methods are rendered against.
struct Ctx<'a> {
    contract: &'a Contract,
    /// The SPEC `service`.
    service: &'a str,
    /// The name of the error type every call throws.
    error: String,
    /// The header of every generated source file.
    header: String,
}

/// One method of a generated client.
struct Method {
    /// The member, indented as in a type body.
    text: String,
    /// The declaration, as the surface lists it.
    signature: String,
}

/// The lines that build `request` from the parameters, at indentation `ind`.
fn request_lines(message: &str, args: &[Arg], ind: &str) -> String {
    if args.is_empty() {
        return format!("{ind}let request = try {message}().serializedData()\n");
    }
    let mut out = format!("{ind}var args = {message}()\n");
    for arg in args {
        let Arg { name, property, .. } = arg;
        if !arg.cases.is_empty() {
            let _ = writeln!(out, "{ind}switch {name} {{");
            for case in &arg.cases {
                let _ = writeln!(
                    out,
                    "{ind}case .{}(let value): args.{} = value",
                    swift_ident(&case.name),
                    case.property
                );
            }
            let _ = writeln!(out, "{ind}}}");
        } else if arg.optional {
            let _ = writeln!(out, "{ind}if let {name} {{ args.{property} = {name} }}");
        } else {
            let _ = writeln!(out, "{ind}args.{property} = {name}");
        }
    }
    let _ = writeln!(out, "{ind}let request = try args.serializedData()");
    out
}

/// The `do` block that makes `call` and answers what it reads, with the
/// error mapped, at indentation `ind`.
fn guarded(ind: &str, error: &str, call: &str, read: Option<&str>) -> String {
    let body = match read {
        Some(expr) => format!("{ind}    let bytes = {call}\n{ind}    return {expr}\n"),
        None => format!("{ind}    _ = {call}\n"),
    };
    format!("{ind}do {{\n{body}{ind}}} catch {{\n{ind}    throw {error}.mapped(error)\n{ind}}}\n")
}

/// Whether `export` returns a list, whose walk has a `prefetch`.
fn is_list(export: &Export) -> bool {
    matches!(
        export.ret,
        Return::Handle {
            kind: HandleKind::List,
            ..
        }
    )
}

/// The uniffi function of an export as the bindgen declares it, and the call
/// the package makes: one description serves the call and the check against
/// the bindings.
struct FfiCall {
    /// The function's name in the Swift bindings.
    name: String,
    /// The labels of the call's arguments and the expression each takes.
    arguments: Vec<(String, String)>,
    asynchronous: bool,
    throwing: bool,
}

impl FfiCall {
    /// The function the macros expand for `export`: the lower case of the wasm
    /// export name with single underscores, in the lower camel case of the
    /// bindgen. A method takes its client and the arguments, a call that is
    /// not sync and no constant takes the call's context, which carries its
    /// trace (and a list's prefetch), and a constant takes nothing and cannot
    /// fail.
    ///
    /// # Errors
    ///
    /// A part of the name that cannot be spelled.
    fn of(service: &str, client: &Client, export: &Export) -> anyhow::Result<Self> {
        let mut symbol = export_name(service, &client.ty, &export.method)?.to_lowercase();
        while symbol.contains("__") {
            symbol = symbol.replace("__", "_");
        }
        let constant = export.shape == Shape::Constant;
        let mut arguments: Vec<(String, String)> = Vec::new();
        if !constant {
            if export.shape == Shape::Method {
                arguments.push(("client".to_owned(), "ffi".to_owned()));
            }
            arguments.push(("args".to_owned(), "request".to_owned()));
            if !export.sync {
                let context = if is_list(export) {
                    "callCtx(trace: trace, prefetch: prefetch)"
                } else {
                    "callCtx(trace: trace)"
                };
                arguments.push(("ctx".to_owned(), context.to_owned()));
            }
            // An object parameter follows the context, labelled the way the
            // bindgen spells `__obj_<name>`, and crosses as its FFI object.
            for object in object_params(export) {
                arguments.push((
                    typescript_name(&format!("obj_{}", object.name)),
                    format!("{}.ffi", object.json_name()),
                ));
            }
        }
        let asynchronous = !constant
            && match &export.ret {
                Return::Handle { kind, .. } => kind.is_async(),
                _ => !export.sync,
            };
        Ok(Self {
            name: typescript_name(&symbol),
            arguments,
            asynchronous,
            throwing: !constant,
        })
    }

    /// Whether the call carries a context, which gives its method a `trace`
    /// parameter.
    fn traced(&self) -> bool {
        self.arguments.iter().any(|(label, _)| label == "ctx")
    }

    /// The call, with the `try` and `await` it needs.
    fn invocation(&self) -> String {
        let arguments: Vec<String> = self
            .arguments
            .iter()
            .map(|(label, value)| format!("{label}: {value}"))
            .collect();
        let prefix = match (self.throwing, self.asynchronous) {
            (true, true) => "try await ",
            (true, false) => "try ",
            (false, _) => "",
        };
        format!("{prefix}{}({})", self.name, arguments.join(", "))
    }

    /// The declaration the bindings must hold, as the generator names it.
    fn declaration(&self) -> Declaration {
        let labels: Vec<&str> = self
            .arguments
            .iter()
            .map(|(label, _)| label.as_str())
            .collect();
        Declaration::function(&self.name, &labels, self.asynchronous, self.throwing)
    }
}

/// The Swift member for `export`, indented as in a type body.
///
/// # Errors
///
/// As [`args_of`], a list, batch or stream item that is not a generated
/// message, and a constant that yields no value.
fn method_swift(ctx: &Ctx<'_>, client: &Client, export: &Export) -> anyhow::Result<Method> {
    let contract = ctx.contract;
    let name = swift_ident(&typescript_name(&export.method));
    let (message, args) = args_of(contract, export)?;
    let ffi_call = FfiCall::of(ctx.service, client, export)?;
    let call = ffi_call.invocation();
    let data = |arg: &Arg| {
        if arg.optional {
            format!("{}: {}? = nil", arg.name, arg.ty)
        } else {
            format!("{}: {}", arg.name, arg.ty)
        }
    };
    let mut params: Vec<String> = Vec::new();
    match &export.input {
        Input::Fields(all) => {
            for param in all {
                if param.object {
                    let name = param.json_name();
                    ensure!(
                        !KEYWORDS.contains(&name.as_str()) && !LOCALS.contains(&name.as_str()),
                        "`{}`: parameter `{name}` is a Swift keyword or a name the generated body owns",
                        export.method
                    );
                    params.push(format!("{name}: {}", object_type(param)));
                } else if let Some(arg) = args.iter().find(|arg| arg.slot == param.json_name()) {
                    params.push(data(arg));
                }
            }
        }
        Input::Message(_) => params.extend(args.iter().map(data)),
    }
    if is_list(export) {
        params.push("prefetch: UInt8? = nil".to_owned());
    }
    if ffi_call.traced() {
        params.push("trace: CallTrace? = nil".to_owned());
    }
    let params = params.join(", ");
    let qualifier = if export.shape == Shape::Method {
        ""
    } else {
        "static "
    };
    let at = format!("`{}`", export.method);
    let request = request_lines(&message, &args, "        ");
    if let Return::Handle { kind, item } = &export.ret {
        let item_ty = item_of(contract, item, &at)?;
        let (out, decode) = match kind {
            HandleKind::List => (
                item_ty.clone(),
                format!("try decodePage(bytes, as: {item_ty}.self)"),
            ),
            HandleKind::Stream => (
                item_ty.clone(),
                format!("try {item_ty}(serializedBytes: bytes)"),
            ),
            HandleKind::Batch => (
                format!("[BatchItem<{item_ty}>]"),
                format!("try decodeBatchChunk(bytes, as: {item_ty}.self)"),
            ),
        };
        let (returns, adapter) = if matches!(kind, HandleKind::List) {
            (format!("ListCall<{out}>"), "ListCall")
        } else {
            (format!("AsyncThrowingStream<{out}, Error>"), "streamOf")
        };
        let header = format!("public {qualifier}func {name}({params}) -> {returns}");
        let open_request = request_lines(&message, &args, "                ");
        let capture = if export.shape == Shape::Method {
            "        let ffi = self.ffi\n"
        } else {
            ""
        };
        let text = format!(
            "    {header} {{\n{capture}        return {adapter}(\n            open: {{\n{open_request}                return {call}\n            }},\n            decode: {{ bytes in {decode} }}\n        )\n    }}\n"
        );
        return Ok(Method {
            text,
            signature: format!("    {header}\n"),
        });
    }
    let wire = match &export.ret {
        Return::Value(wire) | Return::Result { ok: wire, .. } => Some(wire),
        Return::Unit | Return::Handle { .. } | Return::Object { .. } => None,
        Return::Optional(_) => anyhow::bail!("{at}: Swift has no optional return"),
    };
    let is_async = !export.sync;
    let read = match (&export.ret, wire) {
        // The FFI object the call answered, wrapped in the class of its type.
        (Return::Object { name: object, .. }, _) => {
            Some((object.clone(), format!("{object}(ffi: bytes)")))
        }
        (_, Some(wire)) => decoded(contract, wire, "bytes")?,
        (_, None) => None,
    };
    let expr = read.as_ref().map(|(_, expr)| expr.as_str());
    if export.shape == Shape::Constant {
        let (ty, _) = read
            .as_ref()
            .ok_or_else(|| anyhow!("{at}: a constant yields a value"))?;
        let guard = guarded("            ", &ctx.error, &call, expr);
        let header = format!("public static var {name}: {ty} {{ get throws }}");
        let text = format!(
            "    public static var {name}: {ty} {{\n        get throws {{\n{guard}        }}\n    }}\n"
        );
        return Ok(Method {
            text,
            signature: format!("    {header}\n"),
        });
    }
    let effects = if is_async { "async throws" } else { "throws" };
    let ret = read
        .as_ref()
        .map(|(ty, _)| format!(" -> {ty}"))
        .unwrap_or_default();
    let header = format!("public {qualifier}func {name}({params}) {effects}{ret}");
    let guard = guarded("        ", &ctx.error, &call, expr);
    Ok(Method {
        text: format!("    {header} {{\n{request}{guard}    }}\n"),
        signature: format!("    {header}\n"),
    })
}

/// The options the clients' options messages declare, as one list in order of
/// first appearance: the name, its Swift type.
///
/// # Errors
///
/// An options message the descriptor set lacks, one that
/// [`option_fields`] refuses (transport trust or the server's address, at any
/// depth), a name that is a Swift keyword, or one name with two types.
fn client_options(contract: &Contract, model: &Model) -> anyhow::Result<Vec<(String, String)>> {
    let mut union: Vec<(String, String)> = Vec::new();
    for (client, field) in option_fields(contract, model)? {
        let name = field.json_name().to_owned();
        ensure!(
            !KEYWORDS.contains(&name.as_str()),
            "option `{name}` of `{}` is a Swift keyword",
            client.ty
        );
        merge_option(&mut union, name, field_swift(&field), &client.ty)?;
    }
    Ok(union)
}

/// What the client file is made of, and the surface lists.
struct Rendered {
    /// `<Svc>Client.swift`.
    client: String,
    /// The declarations of the surface, in file order.
    surface: String,
}

/// The names the generated package declares itself, which a client cannot
/// take.
fn taken(service: &str) -> [String; 10] {
    [
        "CallTrace".to_owned(),
        "ListCall".to_owned(),
        format!("{service}Error"),
        format!("{service}Sdk"),
        format!("{service}SdkOptions"),
        "Page".to_owned(),
        "Total".to_owned(),
        "BatchItem".to_owned(),
        "FormattedError".to_owned(),
        "FormatErrorOptionError".to_owned(),
    ]
}

/// `<Svc>Client.swift`, with the surface of what it declares.
///
/// # Errors
///
/// As [`method_swift`] and [`client_options`], an async export `l2-methods`
/// does not list, and a client named as a type the package declares.
fn client_swift(
    ctx: &Ctx<'_>,
    model: &Model,
    document: &api_bones_sdk_model::L2Methods,
    module: &str,
) -> anyhow::Result<Rendered> {
    let listed: BTreeSet<&str> = document.methods.iter().map(|m| m.export.as_str()).collect();
    let service = service_pascal(ctx.service);
    let sdk = format!("{service}Sdk");
    let options_ty = format!("{sdk}Options");
    let reserved = taken(&service);
    if let Some(client) = model.clients.iter().find(|c| reserved.contains(&c.ty)) {
        anyhow::bail!(
            "the client `{}` takes a name the package declares",
            client.ty
        );
    }
    let union = client_options(ctx.contract, model)?;
    let mut classes: Vec<String> = Vec::new();
    let mut surface_classes: Vec<String> = Vec::new();
    let mut fields = String::new();
    let mut construct = String::new();
    for oneof in exported_oneofs(ctx.contract, model, LOCALS)? {
        let (declared, lines) = oneof_enum(&oneof);
        classes.push(declared);
        surface_classes.push(lines);
    }
    for client in &model.clients {
        let ty = &client.ty;
        let mut blocks: Vec<String> = Vec::new();
        let mut surface = String::new();
        if client.object {
            blocks.push(format!(
                "    init(ffi: {ty}Ffi) {{\n        self.ffi = ffi\n    }}\n"
            ));
        } else if !client.module {
            blocks.push(init_swift(ctx, client, &options_ty)?);
            let (text, signature) = opener_swift(client, &options_ty);
            blocks.push(text);
            surface.push_str(&signature);
        }
        for export in &client.exports {
            let wasm_name = export_name(ctx.service, ty, &export.method)?;
            if !export.sync && !listed.contains(wasm_name.as_str()) {
                return Err(anyhow!("`{wasm_name}` is not in l2-methods"));
            }
            let method = method_swift(ctx, client, export)?;
            blocks.push(method.text);
            surface.push_str(&method.signature);
        }
        let body = blocks.join("\n");
        if client.module {
            classes.push(format!("public enum {ty} {{\n{body}}}\n"));
            surface_classes.push(format!("public enum {ty} {{\n{surface}}}\n"));
            continue;
        }
        // An object class has no constructor of its own and no member that
        // releases it: the FFI object lives as long as the class does.
        let access = if client.object { "" } else { "private " };
        classes.push(format!(
            "public final class {ty}: Sendable {{\n    {access}let ffi: {ty}Ffi\n\n{body}}}\n"
        ));
        surface_classes.push(format!(
            "public final class {ty}: Sendable {{\n{surface}}}\n"
        ));
        if client.object {
            continue;
        }
        let property = lower_first(ty);
        let _ = writeln!(fields, "    public let {property}: {ty}");
        let options = if client.options.is_some() {
            ", options: options"
        } else {
            ""
        };
        let _ = writeln!(
            construct,
            "        {property} = try {ty}(baseUrl: baseUrl, host: host{options})"
        );
    }
    let entry_params = if union.is_empty() {
        String::new()
    } else {
        format!(", options: {options_ty} = {options_ty}()")
    };
    let entry_header = format!("public init(baseUrl: String?, host: FfiHost{entry_params}) throws");
    let sdk_decl = format!(
        "/// Every client of the service, opened from one host.\npublic struct {sdk}: Sendable {{\n{fields}\n    /// Opens every client of the service against `baseUrl`; `host` answers the credential, anonymous and span requests of their calls.\n    {entry_header} {{\n{construct}    }}\n}}\n"
    );
    let surface_sdk = format!("public struct {sdk}: Sendable {{\n{fields}    {entry_header}\n}}\n");
    let mut blocks: Vec<String> = Vec::new();
    let mut surface_blocks: Vec<String> = Vec::new();
    if !union.is_empty() {
        let mut declared = String::new();
        let mut inits = Vec::new();
        let mut assigns = String::new();
        for (name, ty) in &union {
            let _ = writeln!(declared, "    public var {name}: {ty}?");
            inits.push(format!("{name}: {ty}? = nil"));
            let _ = writeln!(assigns, "        self.{name} = {name}");
        }
        let inits = inits.join(", ");
        blocks.push(format!(
            "/// What the entry takes besides the server's address and the host: the options of its clients.\npublic struct {options_ty}: Sendable {{\n{declared}\n    public init({inits}) {{\n{assigns}    }}\n}}\n"
        ));
        surface_blocks.push(format!(
            "public struct {options_ty}: Sendable {{\n{declared}    public init({inits})\n}}\n"
        ));
    }
    blocks.push(sdk_decl);
    surface_blocks.push(surface_sdk);
    blocks.extend(classes);
    surface_blocks.extend(surface_classes);
    let error = &ctx.error;
    surface_blocks.push(format!(
        "public func formatError(_ error: {error}, locale: String, timeZone: String? = nil) throws -> FormattedError\n"
    ));
    let mut client = ctx.header.clone();
    let _ = write!(
        client,
        "import Foundation\nimport {module}FFI\nimport SwiftProtobuf\n\n{}",
        blocks.join("\n")
    );
    let mut surface = ctx.header.clone();
    let _ = write!(surface, "\n{}", surface_blocks.join("\n"));
    Ok(Rendered { client, surface })
}

/// The static `open` of a client and its surface line: that client alone, with
/// the entry's options `options_ty` when it has options of its own.
fn opener_swift(client: &Client, options_ty: &str) -> (String, String) {
    let ty = &client.ty;
    let (param, argument) = if client.options.is_some() {
        (
            format!(", options: {options_ty} = {options_ty}()"),
            ", options: options",
        )
    } else {
        (String::new(), "")
    };
    let header =
        format!("public static func open(host: FfiHost, baseUrl: String?{param}) throws -> {ty}");
    let text = format!(
        "    /// This client alone, opened against `baseUrl` as the entry opens it.\n    {header} {{\n        try {ty}(baseUrl: baseUrl, host: host{argument})\n    }}\n"
    );
    (text, format!("    {header}\n"))
}

/// The constructor of a client: the server's address and the host go to the
/// FFI object's constructor, with the options the client's options message
/// declares.
///
/// # Errors
///
/// An options message the descriptor set lacks.
fn init_swift(ctx: &Ctx<'_>, client: &Client, options_ty: &str) -> anyhow::Result<String> {
    let ty = &client.ty;
    let error = &ctx.error;
    let Some(options) = &client.options else {
        return Ok(format!(
            "    init(baseUrl: String?, host: FfiHost) throws {{\n        do {{\n            ffi = try {ty}Ffi(baseUrl: baseUrl, host: host, options: Data())\n        }} catch {{\n            throw {error}.mapped(error)\n        }}\n    }}\n"
        ));
    };
    let message = ctx.contract.message(&options.full_name)?;
    let mut sets = String::new();
    for field in message.fields() {
        let name = field.json_name();
        let property = swift_property(field.name());
        let _ = writeln!(
            sets,
            "        if let {name} = options.{name} {{ message.{property} = {name} }}"
        );
    }
    Ok(format!(
        "    init(baseUrl: String?, host: FfiHost, options: {options_ty}) throws {{\n        var message = {}()\n{sets}        do {{\n            ffi = try {ty}Ffi(baseUrl: baseUrl, host: host, options: try message.serializedData())\n        }} catch {{\n            throw {error}.mapped(error)\n        }}\n    }}\n",
        swift_message(&message)
    ))
}

/// The module that holds what every file of the package shares: the error a
/// call throws and the text of an error for a person. `@ERROR@` and `@FFI@`
/// are replaced.
const ERRORS_SWIFT: &str = r#"
/// What a call of the service throws: the `bones.sdk.v1.CallError` the native layer answered, decoded once.
public enum @ERROR@: Error, Sendable {
    /// The call failed; `code` and `platform` say why. The `message` is never shown to a person: `formatError` renders the text.
    case call(Bones_Sdk_V1_CallError, bytes: Data)
    /// The native layer answered bytes that are no `CallError`.
    case undecodable(bytes: Data)

    /// The bytes the native layer answered, which `formatError` takes.
    public var bytes: Data {
        switch self {
        case let .call(_, bytes), let .undecodable(bytes):
            return bytes
        }
    }

    /// Whether the same call may be made again: the server was unavailable or throttling. A `resource_exhausted` refusal waits `retryAfter` first. A refusal carrying a `PlanRequirement` is never retryable.
    public var retryable: Bool {
        guard case let .call(error, _) = self else {
            return false
        }
        return !error.hasPlanRequirement
            && (error.connectCode == "unavailable" || error.connectCode == "resource_exhausted")
    }

    /// `error` as the call failure it is, or `error` itself when it did not come from the native layer.
    static func mapped(_ error: Error) -> Error {
        guard let failure = error as? FfiError else {
            return error
        }
        switch failure {
        case let .Call(bytes):
            if let decoded = try? Bones_Sdk_V1_CallError(serializedBytes: bytes) {
                return @ERROR@.call(decoded, bytes: bytes)
            }
            return @ERROR@.undecodable(bytes: bytes)
        }
    }
}

/// A call error as text for a person.
public struct FormattedError: Sendable {
    /// The text, in the locale negotiated.
    public let text: String
    /// What the person can do about it, when the catalog has a hint.
    public let hint: String?
}

/// `formatError` refused an option; `rule` names which, such as `unknown_time_zone`.
public struct FormatErrorOptionError: Error, Sendable {
    public let rule: String
}

/// `error` rendered in `locale` with times in `timeZone` (UTC when nil). The only error it throws is `FormatErrorOptionError`.
public func formatError(_ error: @ERROR@, locale: String, timeZone: String? = nil) throws -> FormattedError {
    let answer = @FFI@.formatError(error: error.bytes, locale: locale, timeZone: timeZone)
    guard let result = try? Bones_Sdk_V1_FormatResult(serializedBytes: answer), let outcome = result.outcome else {
        throw FormatErrorOptionError(rule: "unreadable_result")
    }
    switch outcome {
    case let .formatted(formatted):
        return FormattedError(text: formatted.text, hint: formatted.hasHint ? formatted.hint : nil)
    case let .refusedRule(rule):
        throw FormatErrorOptionError(rule: rule)
    }
}

/// What `FfiHost.credential` answers to have the caller read `error`: the call ends with it, and nothing is sent, retried or renewed. Anything `credential` throws stays masked; an `error` that holds no `CallError` is thrown back.
public func sourceRefusal(_ error: @ERROR@) throws -> Data {
    guard case let .call(call, _) = error else {
        throw error
    }
    var refusal = call
    refusal.clearPage()
    refusal.clearWire()
    var answer = Bones_Sdk_V1_CredentialAnswer()
    answer.refusal = refusal
    return try answer.serializedData()
}

/// `sourceRefusal` for a refusal the host states itself; `connectCode` is a Connect code such as `unauthenticated`.
public func sourceRefusal(code: String, emitter: String, platform: String, connectCode: String, message: String) throws -> Data {
    var call = Bones_Sdk_V1_CallError()
    call.code = code
    call.emitter = emitter
    call.platform = platform
    call.connectCode = connectCode
    call.message = message
    return try sourceRefusal(.call(call, bytes: Data()))
}
"#;

/// `Errors.swift`: the template and one code enum per `#[error]` type.
fn errors_swift(errors: &[ErrorCodes], module: &str, error: &str, license: &str) -> String {
    let mut out = header(license);
    let _ = write!(
        out,
        "import Foundation\nimport {module}FFI\nimport SwiftProtobuf\n"
    );
    out.push_str(
        &ERRORS_SWIFT
            .replace("@ERROR@", error)
            .replace("@FFI@", &format!("{module}FFI")),
    );
    for declared in errors {
        let _ = write!(
            out,
            "\n/// The codes `{}` carries.\npublic enum {}Code: String, Sendable {{\n",
            declared.name, declared.name
        );
        for code in &declared.codes {
            let _ = writeln!(
                out,
                "    case {} = \"{}\"",
                swift_ident(&typescript_name(&code.code)),
                code.code
            );
        }
        out.push_str("}\n");
        code_of_swift(&mut out, &declared.name, &declared.emitter, error);
        for code in declared.codes.iter().filter(|code| !code.args.is_empty()) {
            args_swift(&mut out, &declared.name, &declared.emitter, code, error);
        }
    }
    out
}

/// The initializer that reads which code of `owner` an error carries.
fn code_of_swift(out: &mut String, owner: &str, emitter: &str, error: &str) {
    let _ = write!(
        out,
        "\nextension {owner}Code {{\n    /// `nil` for another emitter or a code `{owner}` does not declare.\n    public init?(_ error: Error) {{\n        guard let failure = error as? {error},\n            case let .call(call, _) = failure,\n            call.emitter == \"{emitter}\"\n        else {{\n            return nil\n        }}\n        self.init(rawValue: call.code)\n    }}\n}}\n"
    );
}

/// The type of the arguments of `code`, made from the error that carries them.
pub(crate) fn args_swift(out: &mut String, owner: &str, emitter: &str, code: &Code, error: &str) {
    let name = code.args_type(owner);
    let mut fields = String::new();
    let mut matches = String::new();
    let mut sets = String::new();
    for (at, arg) in code.args.iter().enumerate() {
        let (ty, case, value) = match arg.kind {
            ErrorArgKind::String => ("String", "string", ""),
            ErrorArgKind::Int64 => ("Int64", "int64", ""),
            ErrorArgKind::Double => ("Double", "double", ""),
            ErrorArgKind::Timestamp => ("Date", "timestamp", ".date"),
        };
        let property = swift_ident(&arg.property());
        let _ = writeln!(fields, "    public let {property}: {ty}");
        let _ = write!(
            matches,
            ",\n            case let .{case}(a{at})? = call.args[\"{}\"]?.value",
            arg.name
        );
        let _ = writeln!(sets, "        self.{property} = a{at}{value}");
    }
    let _ = write!(
        out,
        "\n/// The arguments of `{}` of `{owner}`.\npublic struct {name}: Sendable {{\n{fields}\n    /// `nil` for another code or emitter, or an argument missing or of another kind.\n    public init?(_ error: Error) {{\n        guard let failure = error as? {error},\n            case let .call(call, _) = failure,\n            call.code == \"{}\",\n            call.emitter == \"{emitter}\"{matches}\n        else {{\n            return nil\n        }}\n{sets}    }}\n}}\n",
        code.code, code.code
    );
}

/// What a list, batch or stream hands the caller, and how the bytes the native
/// layer delivers become it. `@ERROR@` and `@FFI@` are replaced.
const PAGES_SWIFT: &str = r#"
/// One page of a list: its items, the revision they were read at and whether another page follows.
public struct Page<Item: Sendable>: Sendable {
    public let items: [Item]
    public let revision: String
    public let fromCache: Bool
    public let hasNext: Bool
    public let total: Total?
}

/// The size of a list, as the server states it.
public struct Total: Sendable {
    public enum Kind: Sendable {
        case estimate
        case exact
    }

    public let value: UInt64
    public let kind: Kind
}

/// One result of a batch chunk, in request order.
public enum BatchItem<Item: Sendable>: Sendable {
    case ok(Item)
    case failed(@ERROR@)
}

/// The caller's W3C trace context and baggage a call carries; with no `traceparent` the call starts a new trace.
/// Its descriptions and mirror name the baggage keys only.
public struct CallTrace: Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public let traceparent: String?
    public let tracestate: String?
    public let baggage: String?

    public init(traceparent: String? = nil, tracestate: String? = nil, baggage: String? = nil) {
        self.traceparent = traceparent
        self.tracestate = tracestate
        self.baggage = baggage
    }

    public var description: String {
        "CallTrace(traceparent: \(String(describing: traceparent)), tracestate: \(String(describing: tracestate)), baggage: \(ffiBaggageKeys(baggage: baggage)))"
    }

    public var debugDescription: String { description }

    public var customMirror: Mirror {
        Mirror(
            self,
            children: [
                "traceparent": traceparent as Any,
                "tracestate": tracestate as Any,
                "baggage": ffiBaggageKeys(baggage: baggage),
            ],
            displayStyle: .struct)
    }
}

/// What a call tells the core: its trace and, for a list, the pages fetched ahead.
func callCtx(trace: CallTrace?, prefetch: UInt8? = nil) -> FfiCallCtx {
    FfiCallCtx(
        traceparent: trace?.traceparent, tracestate: trace?.tracestate, baggage: trace?.baggage,
        prefetch: prefetch)
}

/// One walk of a list: its pages in order, read one at a time or as a sequence.
///
/// The walk is open as soon as the list call returns and sends nothing: its first request is made by the first read. Every rule of a walk is the native layer's: a read made while another is pending is refused `HANDLE_BUSY`, `firstPage` is refused `READ_STARTED` once a read began, and `cancel` ends the walk. A list the native layer refused to open fails its first read with that refusal.
public final class ListCall<Item: Sendable>: @unchecked Sendable {
    private let walk: Result<FfiListCall, Error>
    private let decode: @Sendable (Data) throws -> Page<Item>

    init(open: () throws -> FfiListCall, decode: @escaping @Sendable (Data) throws -> Page<Item>) {
        walk = Result {
            do {
                return try open()
            } catch {
                throw @ERROR@.mapped(error)
            }
        }
        self.decode = decode
    }

    deinit {
        cancel()
    }

    private var ffi: FfiListCall? {
        try? walk.get()
    }

    /// The `traceparent` of the span covering the walk; `nil` when the tracer does not record.
    public var span: String? {
        ffi?.span()
    }

    /// The next page; `nil` once the walk ended or was canceled.
    public func next() async throws -> Page<Item>? {
        guard let bytes = try await read({ try await $0.next() }) else {
            return nil
        }
        return try decode(bytes)
    }

    /// The first page alone, read with no page fetched ahead; the walk then ends. Refused once a read began.
    public func firstPage() async throws -> Page<Item> {
        try decode(try await read { try await $0.firstPage() })
    }

    /// The pages fetched ahead of the reader: 0 reads only the pages asked for, any larger value one ahead. Taken at the first read.
    @discardableResult
    public func withPrefetch(_ pages: UInt8) -> ListCall<Item> {
        ffi?.withPrefetch(pages: pages)
        return self
    }

    /// Starts the walk at `cursor`, as a former page named it; empty = the first page. Ignored once a read began.
    @discardableResult
    public func resumeAt(_ cursor: String) -> ListCall<Item> {
        ffi?.resumeAt(cursor: cursor)
        return self
    }

    /// The pages in order, each read when it is asked for. A reader that leaves or is cancelled, or a page that does not decode, leaves the walk. A walk that ran out, or whose read the native layer refused or failed, is not left.
    public func pages() -> AsyncThrowingStream<Page<Item>, Error> {
        let reader = Reader(self)
        return AsyncThrowingStream(unfolding: { try await reader.page() })
    }

    /// The items of every page, in order; the walk is read and left as `pages` does.
    public func items() -> AsyncThrowingStream<Item, Error> {
        let reader = Reader(self)
        return AsyncThrowingStream(unfolding: { try await reader.item() })
    }

    /// Every item of every page, in order; a failed page fails the whole read.
    public func collectAll() async throws -> [Item] {
        var all: [Item] = []
        for try await item in items() {
            all.append(item)
        }
        return all
    }

    /// Ends the walk and abandons a pending read; idempotent.
    public func cancel() {
        ffi?.cancel()
    }

    /// One read of the walk: cancelling the task abandons it.
    private func read<Output>(_ call: (FfiListCall) async throws -> Output) async throws -> Output {
        let ffi = try walk.get()
        do {
            return try await withTaskCancellationHandler {
                try await call(ffi)
            } onCancel: {
                ffi.cancel()
            }
        } catch {
            throw @ERROR@.mapped(error)
        }
    }

    /// What one sequence over the walk holds. The sequence drops it when its consumer leaves, which leaves a walk it still reads.
    private final class Reader: @unchecked Sendable {
        private let list: ListCall<Item>
        private var reading = false
        private var buffered: ArraySlice<Item> = []

        init(_ list: ListCall<Item>) {
            self.list = list
        }

        deinit {
            leave()
        }

        func page() async throws -> Page<Item>? {
            reading = true
            let bytes: Data?
            do {
                bytes = try await list.read { try await $0.next() }
            } catch let error as @ERROR@ {
                reading = false
                throw error
            }
            guard let bytes else {
                reading = false
                return nil
            }
            do {
                return try list.decode(bytes)
            } catch {
                leave()
                throw @ERROR@.mapped(error)
            }
        }

        func item() async throws -> Item? {
            while buffered.isEmpty {
                guard let page = try await page() else {
                    return nil
                }
                buffered = page.items[...]
            }
            return buffered.popFirst()
        }

        private func leave() {
            if reading {
                reading = false
                list.ffi?.leave()
            }
        }
    }
}

func decodePage<Item: SwiftProtobuf.Message & Sendable>(_ bytes: Data, as type: Item.Type) throws -> Page<Item> {
    let page = try Bones_Sdk_V1_Page(serializedBytes: bytes)
    let total: Total? = page.hasTotal ? Total(value: page.total.value, kind: page.total.kind == .exact ? .exact : .estimate) : nil
    return Page(
        items: try page.items.map { try Item(serializedBytes: $0) },
        revision: page.revision,
        fromCache: page.fromCache,
        hasNext: page.hasNext_p,
        total: total
    )
}

func decodeBatchChunk<Item: SwiftProtobuf.Message & Sendable>(_ bytes: Data, as type: Item.Type) throws -> [BatchItem<Item>] {
    try Bones_Sdk_V1_BatchChunk(serializedBytes: bytes).results.map { result -> BatchItem<Item> in
        switch result.outcome {
        case let .item(item):
            return .ok(try Item(serializedBytes: item))
        case let .error(error):
            return .failed(@ERROR@.call(error, bytes: try error.serializedData()))
        case nil:
            var missing = Bones_Sdk_V1_CallError()
            missing.code = "PRECONDITION_FAILED"
            missing.emitter = "bones"
            missing.platform = "PRECONDITION_FAILED"
            missing.connectCode = "failed_precondition"
            missing.message = "the batch outcome named neither an item nor an error"
            return .failed(@ERROR@.call(missing, bytes: try missing.serializedData()))
        }
    }
}

/// A stream of what `decode` reads of each message the handle `open` opens delivers. A failure ends it with the call error; ending it cancels the handle.
func streamOf<Output: Sendable>(
    open: @escaping @Sendable () async throws -> FfiHandle,
    decode: @escaping @Sendable (Data) throws -> Output
) -> AsyncThrowingStream<Output, Error> {
    AsyncThrowingStream { continuation in
        let task = Task {
            do {
                let handle = try await open()
                try await withTaskCancellationHandler {
                    while let bytes = try await handle.next() {
                        continuation.yield(try decode(bytes))
                    }
                } onCancel: {
                    handle.cancel()
                }
                continuation.finish()
            } catch {
                continuation.finish(throwing: @ERROR@.mapped(error))
            }
        }
        continuation.onTermination = { _ in
            task.cancel()
        }
    }
}
"#;

fn pages_swift(module: &str, error: &str, license: &str) -> String {
    let mut out = header(license);
    let _ = write!(
        out,
        "import Foundation\nimport {module}FFI\nimport SwiftProtobuf\n"
    );
    out.push_str(&PAGES_SWIFT.replace("@ERROR@", error));
    out
}

/// `Package.swift`: the package, its FFI target holding the uniffi output and
/// its wrapper target holding the generated sources.
fn package_swift(module: &str, license: &str) -> String {
    format!(
        "// swift-tools-version:5.9\n// SPDX-License-Identifier: {license}\n// Generated by api-bones-sdk-gen; do not edit.\nimport PackageDescription\n\nlet package = Package(\n    name: \"{module}\",\n    platforms: [.iOS(.v15), .macOS(.v12)],\n    products: [\n        .library(name: \"{module}\", targets: [\"{module}\"]),\n    ],\n    dependencies: [\n        .package(url: \"https://github.com/apple/swift-protobuf.git\", from: \"1.26.0\"),\n    ],\n    targets: [\n        .target(name: \"{module}FFI\"),\n        .target(\n            name: \"{module}\",\n            dependencies: [\n                \"{module}FFI\",\n                .product(name: \"SwiftProtobuf\", package: \"swift-protobuf\"),\n            ]\n        ),\n    ]\n)\n"
    )
}

/// `buf.gen.yaml`: the protoc-gen-swift line that writes the messages the
/// wrapper decodes into. Running it is the consumer's step.
fn buf_gen(module: &str, license: &str) -> String {
    let header = yaml_header(license);
    format!(
        "{header}version: v2\nplugins:\n  - local: protoc-gen-swift\n    out: Sources/{module}/Generated\n    opt:\n      - Visibility=Public\n      - FileNaming=PathToUnderscores\n"
    )
}

/// What a declaration of a function says about its parameters and effects.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    labels: Vec<String>,
    asynchronous: bool,
    throwing: bool,
}

impl std::fmt::Display for Signature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "(")?;
        for label in &self.labels {
            write!(f, "{label}:")?;
        }
        write!(f, ")")?;
        if self.asynchronous {
            write!(f, " async")?;
        }
        if self.throwing {
            write!(f, " throws")?;
        }
        Ok(())
    }
}

/// A uniffi function or type the package names.
struct Declaration {
    keyword: &'static str,
    name: String,
    /// Set for a function: its labels, `async` and `throws`.
    signature: Option<Signature>,
}

impl Declaration {
    fn of(keyword: &'static str, name: &str) -> Self {
        Self {
            keyword,
            name: name.to_owned(),
            signature: None,
        }
    }

    /// A function the bindings must declare with exactly `labels`, `async`
    /// as `asynchronous` says and `throws` as `throwing` says.
    fn function(name: &str, labels: &[&str], asynchronous: bool, throwing: bool) -> Self {
        Self {
            keyword: "func",
            name: name.to_owned(),
            signature: Some(Signature {
                labels: labels.iter().map(|label| (*label).to_owned()).collect(),
                asynchronous,
                throwing,
            }),
        }
    }

    fn named(&self) -> String {
        match &self.signature {
            Some(signature) => format!("{} {}{signature}", self.keyword, self.name),
            None => format!("{} {}", self.keyword, self.name),
        }
    }
}

/// The methods of `FfiListCall` the package's `ListCall` calls: the name, the
/// labels of the call, whether it is `async` and whether it `throws`.
const LIST_CALL_METHODS: &[(&str, &[&str], bool, bool)] = &[
    ("next", &[], true, true),
    ("firstPage", &[], true, true),
    ("withPrefetch", &["pages"], false, false),
    ("resumeAt", &["cursor"], false, false),
    ("cancel", &[], false, false),
    ("leave", &[], false, false),
    ("span", &[], false, false),
];

/// The uniffi functions and types the package names.
fn declarations(model: &Model, service: &str) -> anyhow::Result<Vec<Declaration>> {
    let mut needed = vec![
        Declaration::of("protocol", "FfiHost"),
        Declaration::of("enum", "FfiError"),
        Declaration::function(
            "formatError",
            &["error", "locale", "timeZone"],
            false,
            false,
        ),
        Declaration::function("ffiBaggageKeys", &["baggage"], false, false),
    ];
    let mut handle = false;
    let mut list = false;
    for client in &model.clients {
        if !client.module {
            needed.push(Declaration::of("class", &format!("{}Ffi", client.ty)));
        }
        for export in &client.exports {
            if let Return::Handle { kind, .. } = &export.ret {
                if matches!(kind, HandleKind::List) {
                    list = true;
                } else {
                    handle = true;
                }
            }
            needed.push(FfiCall::of(service, client, export)?.declaration());
        }
    }
    if handle {
        needed.push(Declaration::of("class", "FfiHandle"));
    }
    if list {
        needed.push(Declaration::of("class", "FfiListCall"));
        needed.extend(
            LIST_CALL_METHODS
                .iter()
                .map(|&(name, labels, asynchronous, throwing)| {
                    Declaration::function(name, labels, asynchronous, throwing)
                }),
        );
    }
    Ok(needed)
}

/// The offsets in `text` just after each `keyword name` that declares the whole
/// name.
fn declared_at(text: &str, keyword: &str, name: &str) -> Vec<usize> {
    let needle = format!("{keyword} {name}");
    text.match_indices(needle.as_str())
        .map(|(at, hit)| at + hit.len())
        .filter(|end| {
            text[*end..]
                .chars()
                .next()
                .is_none_or(|next| !(next.is_alphanumeric() || next == '_'))
        })
        .collect()
}

/// The labels of the parameter list that opens at the start of `text`, and
/// what follows its closing parenthesis up to the body or the end of the line;
/// none when `text` does not open a parameter list.
fn parameters(text: &str) -> Option<(Vec<String>, &str)> {
    let rest = text.strip_prefix('(')?;
    let mut depth = 1_usize;
    let mut labels = Vec::new();
    let mut item = String::new();
    for (at, c) in rest.char_indices() {
        match c {
            '(' | '[' | '<' => depth += 1,
            ')' | ']' | '>' if depth > 1 => depth -= 1,
            ')' => {
                if !item.trim().is_empty() {
                    labels.push(label_of(&item));
                }
                let tail = &rest[at + 1..];
                let end = tail.find(['{', '\n']).unwrap_or(tail.len());
                return Some((labels, &tail[..end]));
            }
            ',' if depth == 1 => {
                labels.push(label_of(&item));
                item.clear();
                continue;
            }
            _ => {}
        }
        item.push(c);
    }
    None
}

/// The label of one parameter or argument: what precedes its first `:`.
fn label_of(item: &str) -> String {
    item.split(':')
        .next()
        .and_then(|label| label.split_whitespace().next())
        .unwrap_or_default()
        .to_owned()
}

/// Whether `text` declares `declaration`: the keyword and name, and for a
/// function the labels and effects the package's call relies on.
fn declares(text: &str, declaration: &Declaration) -> bool {
    declared_at(text, declaration.keyword, &declaration.name)
        .into_iter()
        .any(|end| {
            let Some(expected) = &declaration.signature else {
                return true;
            };
            parameters(&text[end..]).is_some_and(|(labels, tail)| {
                *expected
                    == Signature {
                        labels,
                        asynchronous: tail.contains("async"),
                        throwing: tail.contains("throws"),
                    }
            })
        })
}

/// Every uniffi function and type the package calls is declared by the
/// bindings, with the labels and effects the call has, so a rename in the
/// bindgen output fails here and not in a consumer's build.
///
/// # Errors
///
/// The declarations the bindings do not hold.
fn check_bindings(model: &Model, service: &str, bindings: &[File]) -> anyhow::Result<()> {
    let text: String = bindings.iter().map(|(_, text)| text.as_str()).collect();
    let missing: Vec<String> = declarations(model, service)?
        .into_iter()
        .filter(|declaration| !declares(&text, declaration))
        .map(|declaration| declaration.named())
        .collect();
    ensure!(
        missing.is_empty(),
        "the uniffi bindings do not declare what the package calls: {}",
        missing.join(", ")
    );
    Ok(())
}

/// Every file of the package, in path order. An export of a surface that does
/// not list the package, and a client left with no other export, are not part
/// of it.
///
/// # Errors
///
/// A surface that lists the package and names an endpoint no export serves, a name that cannot be spelled, an export no `l2_methods` entry
/// lists, a client option that carries trust or an address, a
/// message the descriptor set lacks or declares other than the export's
/// parameters, and a call the bindings do not declare.
fn generate(
    model: &Model,
    package: &Package,
    contract: &Contract,
    bindings: &[File],
) -> anyhow::Result<Vec<File>> {
    // A shape this language cannot hold is named before the listing is held to
    // the exports, so no `l2_methods` entry is asked for an export it refuses.
    let scoped = package.spec.scope(model);
    refuse_credential_objects(&scoped, "Swift")?;
    refuse_ffi_unsupported(&scoped, "Swift")?;
    verify(model, package)?;
    let model = &scoped;
    let document = l2_methods(
        model,
        &package.spec,
        &package.service,
        &package.crate_name,
        &package.name,
    )?;
    check_bindings(model, &package.service, bindings)?;
    let module = package.name.as_str();
    let error = format!("{}Error", service_pascal(&package.service));
    let ctx = Ctx {
        contract,
        service: &package.service,
        error: error.clone(),
        header: header(&package.license),
    };
    let rendered = client_swift(&ctx, model, &document, module)?;
    let sources = format!("Sources/{module}");
    let mut files = vec![
        (
            "Package.swift".to_owned(),
            package_swift(module, &package.license),
        ),
        ("buf.gen.yaml".to_owned(), buf_gen(module, &package.license)),
        ("l2-methods.json".to_owned(), document.to_json()),
        ("api-surface.swift.txt".to_owned(), rendered.surface),
        (
            format!("{sources}/{}Client.swift", service_pascal(&package.service)),
            rendered.client,
        ),
        (
            format!("{sources}/Errors.swift"),
            errors_swift(
                &error_codes(model, contract, &package.service)?,
                module,
                &error,
                &package.license,
            ),
        ),
        (
            format!("{sources}/Pages.swift"),
            pages_swift(module, &error, &package.license),
        ),
    ];
    for (path, text) in bindings {
        files.push((format!("Sources/{module}FFI/{path}"), text.clone()));
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_code_with_no_arguments_has_a_checked_reader() {
        let mut out = String::new();
        super::code_of_swift(&mut out, "SeatError", "seats", "SvcError");
        for wanted in [
            "extension SeatErrorCode {",
            "error as? SvcError",
            "call.emitter == \"seats\"",
            "self.init(rawValue: call.code)",
        ] {
            assert!(out.contains(wanted), "{wanted}\n{out}");
        }
    }

    use super::*;
    use crate::wrapper_common::testkit::{compile, scratch};
    use api_bones_sdk_model::{Input, Param, ProtoRef};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    const SOURCE: &str = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl Widgets {
    #[export]
    pub async fn get_widget(&self, id: String) -> Result<generated::t::v1::Widget, Error> { body() }
}
"#;

    const SERVICE: &str = r#"
#[client(surface = "s", proto = generated::t::v1)]
impl NumbersClient {
    #[export]
    pub fn list(&self, limit: u32) -> ListCall<generated::t::v1::Number> { body() }
    #[export(args = generated::t::v1::WatchRequest)]
    pub async fn watch(&self, ticks: u32) -> Stream<generated::t::v1::Tick> { body() }
    #[export(sync)]
    pub fn clamp(value: u32) -> u32 { body() }
    #[export(sync)]
    pub const MAX_PAGE_SIZE: u32 = 10;
}
"#;

    fn model() -> Model {
        Model::from_source(SOURCE).expect("a model")
    }

    fn spec(surfaces: &str) -> String {
        format!("---\nservice: svc\nsdk_surfaces:\n{surfaces}---\n")
    }

    fn surface(id: &str, packages: &str, endpoint: &str) -> String {
        format!(
            "  {id}:\n    l2_methods:\n      {endpoint}:\n        rust: [get_widget]\n    targets:\n      swift:\n        packages: {packages}\n"
        )
    }

    /// A crate directory named `c` and the SPEC `text` beside it.
    fn crate_with(text: &str) -> (PathBuf, PathBuf) {
        let dir = scratch("swift-package");
        std::fs::write(dir.join("SPEC.md"), text).expect("a SPEC");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"c\"\nlicense = \"MIT\"\n",
        )
        .expect("a manifest");
        (dir.join("SPEC.md"), dir)
    }

    fn package(text: &str) -> anyhow::Result<Package> {
        let (spec, dir) = crate_with(text);
        let package = package_of(&spec, &dir);
        std::fs::remove_dir_all(&dir).expect("cleaned");
        package
    }

    fn refused(text: &str) -> String {
        let error = package(text)
            .and_then(|package| verify(&model(), &package))
            .expect_err("refused");
        format!("{error:#}")
    }

    #[test]
    fn the_package_is_the_one_swift_package_the_surfaces_list() {
        let text = spec(&surface("s", "[Widgets]", "t.v1.W/GetWidget"));
        let package = package(&text).expect("a package");
        assert_eq!(package.name, "Widgets");
        assert_eq!(package.service, "svc");
        assert_eq!(package.crate_name, "c");
        assert_eq!(package.license, "MIT");
        assert_eq!(
            package.listed,
            BTreeMap::from([("s".to_owned(), vec!["t.v1.W/GetWidget".to_owned()])])
        );
    }

    #[test]
    fn no_swift_package_or_two_of_them_is_refused() {
        let none = spec(&surface("s", "[]", "t.v1.W/GetWidget"));
        assert!(refused(&none).contains("no sdk_surfaces entry lists a swift target package"));
        let two = spec(&format!(
            "{}{}",
            surface("s", "[A]", "t.v1.W/GetWidget"),
            surface("u", "[B]", "t.v1.W/GetWidget")
        ));
        assert_eq!(
            refused(&two),
            "the SPEC declares more than one swift package; a wrapper is one package"
        );
    }

    #[test]
    fn a_package_that_is_no_module_name_is_refused() {
        for name in ["1x", "a-b", "a.b"] {
            let text = spec(&surface("s", &format!("[\"{name}\"]"), "t.v1.W/GetWidget"));
            assert!(
                refused(&text).contains("cannot name a Swift module"),
                "{name}"
            );
        }
        assert!(is_module_name("ApiBones_2"));
        assert!(!is_module_name(""));
    }

    #[test]
    fn an_exporting_surface_the_spec_does_not_declare_is_refused() {
        let text = spec(&surface("u", "[Widgets]", "t.v1.W/GetWidget"));
        assert!(
            refused(&text).contains("names surface `s`, which `sdk_surfaces` does not list"),
            "{}",
            refused(&text)
        );
    }

    #[test]
    fn an_export_of_a_surface_that_does_not_list_the_package_is_left_out() {
        let text = spec(&format!(
            "  s:\n    targets:\n      swift:\n        packages: []\n{}",
            "  u:\n    targets:\n      swift:\n        packages: [Widgets]\n"
        ));
        let package = package(&text).expect("a package");
        verify(&model(), &package).expect("`get_widget` belongs to another package");
        let scoped = package.spec.scope(&model());
        assert!(scoped.clients.is_empty());
    }

    #[test]
    fn an_endpoint_no_export_serves_is_refused() {
        let text = spec(
            "  s:\n    l2_methods:\n      t.v1.W/GetWidget:\n        rust: [get_widget]\n      t.v1.W/Missing:\n        rust: [missing]\n    targets:\n      swift:\n        packages: [Widgets]\n",
        );
        assert!(
            refused(&text)
                .contains("names endpoint `t.v1.W/Missing`, which no export of `c` serves"),
            "{}",
            refused(&text)
        );
    }

    #[test]
    fn a_spec_without_front_matter_is_refused() {
        assert!(refused("# no front matter").contains("no front matter"));
    }

    #[test]
    fn proto_names_follow_protoc_gen_swift() {
        assert_eq!(swift_prefix("contract.sdk.v1"), "Contract_Sdk_V1_");
        assert_eq!(swift_prefix("google.protobuf"), "Google_Protobuf_");
        assert_eq!(swift_prefix(""), "");
        assert_eq!(service_pascal("api-bones"), "ApiBones");
    }

    #[test]
    fn proto_fields_are_spelled_as_protoc_gen_swift_properties() {
        for (field, property) in [
            ("id", "id"),
            ("ids", "ids"),
            ("url", "url"),
            ("widget_id", "widgetID"),
            ("widgetId", "widgetID"),
            ("widget_ids", "widgetIds"),
            ("id_token", "idToken"),
            ("home_url", "homeURL"),
            ("http_status", "httpStatus"),
            ("use_http", "useHTTP"),
            ("use_https", "useHTTPS"),
            ("identity", "identity"),
            ("grid", "grid"),
            ("page_size", "pageSize"),
            ("connect_code", "connectCode"),
            ("address_line2", "addressLine2"),
            ("sha256_digest", "sha256Digest"),
            ("utf8text", "utf8Text"),
            ("key_2_id", "key2ID"),
            ("HTTPServer", "httpserver"),
            ("trailing_", "trailing_"),
            ("double__under", "double_Under"),
            ("_leading", "leading"),
            ("has_next", "hasNext_p"),
            ("clear_cache", "clearCache_p"),
            ("hash", "hash"),
            ("clearance", "clearance"),
            ("description", "description_p"),
            ("debug_description", "debugDescription_p"),
            ("hash_value", "hashValue_p"),
        ] {
            assert_eq!(swift_property(field), property, "{field}");
        }
    }

    #[test]
    fn a_type_that_would_take_a_name_swift_keeps_is_suffixed_with_its_kind() {
        let contract = compile(
            "syntax = \"proto3\"; package t.v1; message Type { message Protocol {} message Inner {} }",
        );
        for (full_name, spelled) in [
            ("t.v1.Type", "T_V1_Type"),
            ("t.v1.Type.Protocol", "T_V1_Type.ProtocolMessage"),
            ("t.v1.Type.Inner", "T_V1_Type.Inner"),
        ] {
            let message = contract.message(full_name).expect("declared");
            assert_eq!(swift_message(&message), spelled);
        }
        assert_eq!(swift_type("Type".to_owned(), "Enum"), "TypeEnum");
    }

    #[test]
    fn the_swift_prefix_option_of_a_file_replaces_the_prefix_of_its_package() {
        let contract = compile(
            "syntax = \"proto3\"; package t.v1; option swift_prefix = \"Acme\"; message Args {} enum Mode { MODE_UNSPECIFIED = 0; }",
        );
        let message = contract.message("t.v1.Args").expect("declared");
        assert_eq!(swift_message(&message), "AcmeArgs");
        let mode = message
            .parent_file()
            .enums()
            .next()
            .expect("a declared enum");
        assert_eq!(swift_enum(&mode), "AcmeMode");
    }

    #[test]
    fn an_option_that_is_a_swift_keyword_is_refused() {
        let contract = options_contract("string default = 1;");
        let error = client_options(&contract, &options_model()).expect_err("refused");
        assert_eq!(
            error.to_string(),
            "option `default` of `Gadgets` is a Swift keyword"
        );
    }

    #[test]
    fn an_option_is_set_on_the_swift_property_of_its_field() {
        let contract = options_contract("string tenant_id = 1;");
        let model = options_model();
        let ctx = Ctx {
            contract: &contract,
            service: "svc",
            error: "SvcError".to_owned(),
            header: header("MIT"),
        };
        let init = init_swift(&ctx, &model.clients[1], "SvcSdkOptions").expect("rendered");
        assert!(
            init.contains("if let tenantId = options.tenantId { message.tenantID = tenantId }"),
            "{init}"
        );
    }

    #[test]
    fn a_value_is_labelled_by_its_json_name_and_set_on_the_swift_property() {
        let contract = compile(
            "syntax = \"proto3\"; package t.v1; message Args { string widget_id = 1; optional string home_url = 2; }",
        );
        let (message, args) = args_of(&contract, &message_export("Args")).expect("bound");
        let lines = request_lines(&message, &args, "");
        assert!(lines.contains("args.widgetID = widgetId\n"), "{lines}");
        assert!(
            lines.contains("if let homeUrl { args.homeURL = homeUrl }\n"),
            "{lines}"
        );
    }

    #[test]
    fn the_fixed_templates_read_the_swift_properties_of_the_boundary_messages() {
        for (template, read, field) in [
            (ERRORS_SWIFT, "formatted.", "text"),
            (ERRORS_SWIFT, "formatted.", "hint"),
            (ERRORS_SWIFT, "result.", "outcome"),
            (PAGES_SWIFT, "page.", "items"),
            (PAGES_SWIFT, "page.", "revision"),
            (PAGES_SWIFT, "page.", "from_cache"),
            (PAGES_SWIFT, "page.", "has_next"),
            (PAGES_SWIFT, "missing.", "connect_code"),
        ] {
            let access = format!("{read}{}", swift_property(field));
            assert!(template.contains(&access), "{access}");
        }
    }

    fn call_of(export: &str) -> FfiCall {
        let model = Model::from_source(SERVICE).expect("a model");
        let client = &model.clients[0];
        let export = client
            .exports
            .iter()
            .find(|candidate| candidate.method == export)
            .expect("an export");
        FfiCall::of("api-bones", client, export).expect("a call")
    }

    #[test]
    fn ffi_functions_are_the_bindgen_names_of_the_lowercased_export() {
        for (export, name) in [
            ("list", "apiBonesNumbersclientList"),
            ("MAX_PAGE_SIZE", "apiBonesNumbersclientMaxPageSize"),
            ("clamp", "apiBonesNumbersclientClamp"),
            ("watch", "apiBonesNumbersclientWatch"),
        ] {
            assert_eq!(call_of(export).name, name, "{export}");
        }
    }

    #[test]
    fn a_method_takes_its_client_the_arguments_and_the_context_of_its_call() {
        assert_eq!(
            call_of("list").invocation(),
            "try apiBonesNumbersclientList(client: ffi, args: request, ctx: callCtx(trace: trace, prefetch: prefetch))"
        );
        assert_eq!(
            call_of("watch").invocation(),
            "try await apiBonesNumbersclientWatch(client: ffi, args: request, ctx: callCtx(trace: trace))"
        );
    }

    #[test]
    fn only_a_call_with_a_context_takes_a_trace() {
        assert!(call_of("list").traced());
        assert!(call_of("watch").traced());
        assert!(!call_of("clamp").traced());
        assert!(!call_of("MAX_PAGE_SIZE").traced());
    }

    #[test]
    fn a_sync_function_takes_no_context_and_a_constant_takes_nothing_and_cannot_fail() {
        assert_eq!(
            call_of("clamp").invocation(),
            "try apiBonesNumbersclientClamp(args: request)"
        );
        assert_eq!(
            call_of("MAX_PAGE_SIZE").invocation(),
            "apiBonesNumbersclientMaxPageSize()"
        );
    }

    #[test]
    fn a_keyword_is_quoted_where_it_names_a_member() {
        assert_eq!(swift_ident("default"), "`default`");
        assert_eq!(swift_ident("notFound"), "notFound");
    }

    #[test]
    fn a_declaration_matches_whole_names_only() {
        let text = "public func formatErrors(error: Data)\npublic func formatError(error: Data)";
        let wanted = Declaration::function("formatError", &["error"], false, false);
        assert!(declares(text, &wanted));
        assert!(!declares("public func formatErrors(error: Data)", &wanted));
        assert!(!declares(text, &Declaration::of("class", "formatError")));
    }

    #[test]
    fn a_function_is_declared_with_the_labels_and_effects_the_call_has() {
        let text = "public func get(client: WidgetsFfi, args: Data, ctx: FfiCallCtx)async throws  -> Data  {";
        let labels = ["client", "args", "ctx"];
        assert!(declares(
            text,
            &Declaration::function("get", &labels, true, true)
        ));
        assert!(!declares(
            text,
            &Declaration::function("get", &["client", "req", "ctx"], true, true)
        ));
        assert!(!declares(
            text,
            &Declaration::function("get", &["client", "args"], true, true)
        ));
        assert!(!declares(
            text,
            &Declaration::function("get", &labels, false, true)
        ));
        assert!(!declares(
            text,
            &Declaration::function("get", &labels, true, false)
        ));
    }

    #[test]
    fn a_nested_parenthesis_does_not_end_the_parameters() {
        let (labels, tail) =
            parameters("(a: (Int, Int), ctx: Ctx = Ctx()) throws -> Data {").expect("a list");
        assert_eq!(labels, ["a", "ctx"]);
        assert_eq!(tail, " throws -> Data ");
        assert!(parameters("(unclosed: Int").is_none());
        assert!(parameters("not a list").is_none());
    }

    fn files(text: &str) -> Vec<File> {
        vec![("b.swift".to_owned(), text.to_owned())]
    }

    #[test]
    fn a_call_the_bindings_do_not_declare_is_named() {
        let error = check_bindings(&model(), "svc", &files("")).expect_err("refused");
        let text = error.to_string();
        for missing in [
            "protocol FfiHost",
            "enum FfiError",
            "func formatError(error:locale:timeZone:)",
            "func ffiBaggageKeys(baggage:)",
            "class WidgetsFfi",
            "func svcWidgetsGetWidget(client:args:ctx:) async throws",
        ] {
            assert!(text.contains(missing), "{missing}: {text}");
        }
    }

    #[test]
    fn bindings_that_declare_every_call_pass() {
        let text = "protocol FfiHost\nenum FfiError\nfunc formatError(error: Data, locale: String, timeZone: String?) -> Data {\nfunc ffiBaggageKeys(baggage: String?) -> [String] {\nclass WidgetsFfi:\nfunc svcWidgetsGetWidget(client: WidgetsFfi, args: Data, ctx: FfiCallCtx) async throws -> Data {\n";
        check_bindings(&model(), "svc", &files(text)).expect("declared");
    }

    #[test]
    fn a_list_and_a_stream_are_read_through_their_own_objects() {
        let model = Model::from_source(SERVICE).expect("a model");
        let error = check_bindings(&model, "api-bones", &files("")).expect_err("refused");
        let text = error.to_string();
        for missing in [
            "class FfiHandle",
            "class FfiListCall",
            "func next() async throws",
            "func firstPage() async throws",
            "func withPrefetch(pages:)",
            "func resumeAt(cursor:)",
            "func cancel()",
            "func leave()",
            "func span()",
        ] {
            assert!(text.contains(missing), "{missing}: {text}");
        }
    }

    #[test]
    fn bindings_whose_function_takes_other_labels_are_refused() {
        let text = "protocol FfiHost\nenum FfiError\nfunc formatError(error: Data, locale: String, timeZone: String?) -> Data {\nfunc ffiBaggageKeys(baggage: String?) -> [String] {\nclass WidgetsFfi:\nfunc svcWidgetsGetWidget(client: WidgetsFfi, req: Data) async throws -> Data {\n";
        let error = check_bindings(&model(), "svc", &files(text)).expect_err("refused");
        assert!(
            error
                .to_string()
                .ends_with(": func svcWidgetsGetWidget(client:args:ctx:) async throws"),
            "{error}"
        );
    }

    /// Two clients whose options messages are `t.v1.Opts` and `t.v1.Other`.
    fn options_model() -> Model {
        Model::from_source(
            "#[client(surface = \"s\", proto = generated::t::v1)]\n\
             impl Widgets { pub fn from_host(base_url: String, host: Host, \
             options: generated::t::v1::Opts) -> Result<Self, Error> { body() } }\n\
             #[client(surface = \"s\", proto = generated::t::v1)]\n\
             impl Gadgets { pub fn from_host(base_url: String, host: Host, \
             options: generated::t::v1::Other) -> Result<Self, Error> { body() } }",
        )
        .expect("a model")
    }

    fn options_contract(other: &str) -> Contract {
        compile(&format!(
            "syntax = \"proto3\";\npackage t.v1;\nmessage Opts {{ uint32 page_size = 1; repeated string tags = 2; }}\nmessage Other {{ {other} }}\n"
        ))
    }

    #[test]
    fn the_options_of_every_client_are_listed_once_with_their_swift_type() {
        let contract = options_contract("uint32 page_size = 1; string tenant = 2;");
        let options = client_options(&contract, &options_model()).expect("listed");
        assert_eq!(
            options,
            [
                ("pageSize".to_owned(), "UInt32".to_owned()),
                ("tags".to_owned(), "[String]".to_owned()),
                ("tenant".to_owned(), "String".to_owned()),
            ]
        );
    }

    #[test]
    fn an_option_two_clients_take_with_two_types_is_refused() {
        let contract = options_contract("string page_size = 1;");
        let error = client_options(&contract, &options_model()).expect_err("refused");
        assert_eq!(
            error.to_string(),
            "option `pageSize` of `Gadgets` is `String` but another client takes it as `UInt32`"
        );
    }

    #[test]
    fn an_option_that_carries_transport_trust_is_refused() {
        let contract = options_contract("string ca_pem = 1;");
        let error = client_options(&contract, &options_model()).expect_err("refused");
        assert!(
            format!("{error:#}").contains("option `Other.ca_pem`"),
            "{error:#}"
        );
    }

    /// The export of `model()` taking the message `t.v1.<message>` as its one
    /// parameter.
    fn message_export(message: &str) -> Export {
        let mut export = model().clients[0].exports[0].clone();
        export.input = Input::Message(Param {
            name: "args".to_owned(),
            ty: message.to_owned(),
            by_ref: false,
            object: false,
            host: false,
        });
        export.args = Wire::Message(ProtoRef {
            path: format!("t::{message}"),
            full_name: format!("t.v1.{message}"),
        });
        export
    }

    #[test]
    fn a_parameter_that_is_a_swift_keyword_or_a_local_is_refused() {
        let contract = compile(
            "syntax = \"proto3\"; package t.v1; message Args { string default = 1; }\nmessage Locals { string request = 1; }\nmessage Traced { string trace = 1; }\nmessage Ahead { uint32 prefetch = 1; }",
        );
        let keyword = args_of(&contract, &message_export("Args"))
            .err()
            .expect("a keyword");
        assert!(
            keyword.to_string().contains("`default` is a Swift keyword"),
            "{keyword}"
        );
        let local = args_of(&contract, &message_export("Locals"))
            .err()
            .expect("a local");
        assert!(
            local
                .to_string()
                .contains("takes a name the generated body owns"),
            "{local}"
        );
        for (message, name) in [("Traced", "trace"), ("Ahead", "prefetch")] {
            let refused = args_of(&contract, &message_export(message))
                .err()
                .expect("a call parameter");
            let owned = format!("parameter `{name}` takes a name the generated body owns");
            assert!(refused.to_string().contains(&owned), "{refused}");
        }
    }

    #[test]
    fn a_message_parameter_takes_every_field_as_one_parameter() {
        let contract = compile(
            "syntax = \"proto3\"; package t.v1; message Args { string id = 1; optional uint32 limit = 2; }",
        );
        let (message, args) = args_of(&contract, &message_export("Args")).expect("bound");
        assert_eq!(message, "T_V1_Args");
        let spelled: Vec<(&str, &str, bool)> = args
            .iter()
            .map(|arg| (arg.name.as_str(), arg.ty.as_str(), arg.optional))
            .collect();
        assert_eq!(
            spelled,
            [("id", "String", false), ("limit", "UInt32", true)]
        );
    }

    #[test]
    fn a_declared_oneof_is_one_parameter_of_an_enum() {
        let contract = compile(
            "syntax = \"proto3\"; package t.v1; message Args { string id = 1; oneof grant_target { string delegation_id = 2; uint64 serial = 3; } }",
        );
        let export = message_export("Args");
        let (_, args) = args_of(&contract, &export).expect("bound");
        let spelled: Vec<(&str, &str, &str)> = args
            .iter()
            .map(|arg| (arg.name.as_str(), arg.ty.as_str(), arg.slot.as_str()))
            .collect();
        assert_eq!(
            spelled,
            [
                ("id", "String", "id"),
                ("grantTarget", "ArgsGrantTarget", "delegationId"),
            ]
        );
        let request = request_lines("M", &args, "  ");
        assert!(
            request.contains(
                "  switch grantTarget {\n  case .delegationId(let value): args.delegationID = value\n  case .serial(let value): args.serial = value\n  }\n"
            ),
            "{request}"
        );
        let bound = bound_fields(&contract, &export, LOCALS).expect("bound").1;
        let Some(Binding::Oneof(oneof)) = bound.get(1) else {
            panic!("a oneof");
        };
        let (declared, surface) = oneof_enum(oneof);
        assert_eq!(
            surface,
            "public enum ArgsGrantTarget: Sendable {\n    case delegationId(String)\n    case serial(UInt64)\n}\n"
        );
        assert!(declared.contains(&surface), "{declared}");
    }

    #[test]
    fn options_that_declare_a_oneof_are_refused() {
        let contract = options_contract("oneof scope { string tenant = 1; }");
        let error = client_options(&contract, &options_model()).expect_err("refused");
        assert!(
            format!("{error:#}")
                .contains("declare the oneof `t.v1.Other.scope`, which options cannot spell"),
            "{error:#}"
        );
    }

    #[test]
    fn a_list_or_batch_item_that_is_not_a_message_is_refused() {
        let contract =
            compile("syntax = \"proto3\"; package t.v1; message Args { string id = 1; }");
        for (item, name) in [
            (
                Wire::Wrapper(Wrapper::String),
                "google.protobuf.StringValue",
            ),
            (Wire::Empty, "google.protobuf.Empty"),
        ] {
            let refused = item_of(&contract, &item, "`list`").expect_err("refused");
            assert_eq!(
                refused.to_string(),
                format!("`list`: a list, batch or stream yields a generated message, not `{name}`")
            );
        }
        let message = Wire::Message(ProtoRef {
            path: "t::Args".to_owned(),
            full_name: "t.v1.Args".to_owned(),
        });
        assert_eq!(
            item_of(&contract, &message, "`list`").expect("a message"),
            "T_V1_Args"
        );
    }

    fn objects_source() -> String {
        crate::wrapper_common::testkit::objects_source(
            "",
            "    #[export]\n    pub async fn reload(&self) -> Result<WidgetView, Error> { body() }\n    #[export]\n    pub async fn pin(&self, other: &WidgetView, tag: String) -> Result<(), Error> { body() }\n",
        )
    }

    const OBJECT_PROTO: &str = "syntax = \"proto3\"; package t.v1;\nmessage OpenViewArgs { string id = 1; }\nmessage PinArgs { string tag = 1; }\n";

    fn objects_model() -> Model {
        Model::from_source(&objects_source()).expect("a model")
    }

    fn objects_ctx(contract: &Contract) -> Ctx<'_> {
        Ctx {
            contract,
            service: "svc",
            error: "SvcError".to_owned(),
            header: header("MIT"),
        }
    }

    fn object_export<'a>(model: &'a Model, ty: &str, method: &str) -> (&'a Client, &'a Export) {
        let client = model
            .clients
            .iter()
            .find(|client| client.ty == ty)
            .expect("a client");
        let export = client
            .exports
            .iter()
            .find(|export| export.method == method)
            .expect("an export");
        (client, export)
    }

    fn object_method(ty: &str, method: &str) -> Method {
        let model = objects_model();
        let (client, export) = object_export(&model, ty, method);
        let contract = compile(OBJECT_PROTO);
        method_swift(&objects_ctx(&contract), client, export).expect("a method")
    }

    fn object_call(ty: &str, method: &str) -> FfiCall {
        let model = objects_model();
        let (client, export) = object_export(&model, ty, method);
        FfiCall::of("svc", client, export).expect("a call")
    }

    #[test]
    fn a_static_of_an_object_is_a_static_func_and_a_fluent_method_is_not() {
        let model = Model::from_source(&crate::wrapper_common::testkit::objects_source(
            "",
            "    #[export(sync)]\n    pub fn standard() -> Self { body() }\n    #[export(sync)]\n    pub fn refreshed(&self) -> Self { body() }\n",
        ))
        .expect("a model");
        let contract = compile(OBJECT_PROTO);
        let signature = |name: &str| {
            let (client, export) = object_export(&model, "WidgetView", name);
            method_swift(&objects_ctx(&contract), client, export)
                .expect("a method")
                .signature
        };
        let made = signature("standard");
        assert!(
            made.starts_with("    public static func standard("),
            "{made}"
        );
        assert!(made.ends_with("-> WidgetView\n"), "{made}");
        let fluent = signature("refreshed");
        assert!(fluent.starts_with("    public func refreshed("), "{fluent}");
        assert!(fluent.ends_with("-> WidgetView\n"), "{fluent}");
    }

    #[test]
    fn an_object_method_returns_the_class_of_the_object_it_answers() {
        assert_eq!(
            object_method("Widgets", "open_view").signature,
            "    public func openView(id: String, trace: CallTrace? = nil) async throws -> WidgetView\n"
        );
        assert_eq!(
            object_method("WidgetView", "reload").signature,
            "    public func reload(trace: CallTrace? = nil) async throws -> WidgetView\n"
        );
        assert_eq!(
            object_method("WidgetView", "label").signature,
            "    public func label() throws -> Label\n"
        );
        assert_eq!(
            object_method("WidgetView", "name").signature,
            "    public func name() throws -> String\n"
        );
        let opened = object_method("Widgets", "open_view").text;
        assert!(opened.contains("return WidgetView(ffi: bytes)"), "{opened}");
        let label = object_method("WidgetView", "label").text;
        assert!(label.contains("return Label(ffi: bytes)"), "{label}");
    }

    #[test]
    fn an_object_parameter_is_taken_by_its_class_and_passed_as_its_ffi_object() {
        let same = object_method("Widgets", "same_widget");
        assert_eq!(
            same.signature,
            "    public func sameWidget(a: WidgetView, b: WidgetView) throws -> Bool\n"
        );
        let name = object_call("Widgets", "same_widget").name;
        assert!(
            same.text.contains(&format!(
                "try {name}(client: ffi, args: request, objA: a.ffi, objB: b.ffi)"
            )),
            "{}",
            same.text
        );
        let pin = object_method("WidgetView", "pin");
        assert_eq!(
            pin.signature,
            "    public func pin(other: WidgetView, tag: String, trace: CallTrace? = nil) async throws\n"
        );
        assert!(
            pin.text.contains(
                "client: ffi, args: request, ctx: callCtx(trace: trace), objOther: other.ffi)"
            ),
            "{}",
            pin.text
        );
        assert!(pin.text.contains("args.tag = tag"), "{}", pin.text);
    }

    #[test]
    fn the_bindings_must_declare_the_object_functions_with_their_object_labels() {
        let model = objects_model();
        let named: Vec<String> = declarations(&model, "svc")
            .expect("declarations")
            .iter()
            .map(Declaration::named)
            .collect();
        let same = object_call("Widgets", "same_widget").name;
        assert!(
            named.contains(&format!("func {same}(client:args:objA:objB:) throws")),
            "{named:?}"
        );
        let pin = object_call("WidgetView", "pin").name;
        assert!(
            named.contains(&format!(
                "func {pin}(client:args:ctx:objOther:) async throws"
            )),
            "{named:?}"
        );
        assert!(
            named.contains(&"class WidgetViewFfi".to_owned()),
            "{named:?}"
        );
        assert!(named.contains(&"class LabelFfi".to_owned()), "{named:?}");
    }

    #[test]
    fn an_object_class_has_no_constructor_for_the_caller_and_no_member_that_releases_it() {
        let model = objects_model();
        let contract = compile(OBJECT_PROTO);
        let method = |export: &str, ty: &str, rust: &str, kind| api_bones_sdk_model::L2Method {
            export: export.to_owned(),
            ty: ty.to_owned(),
            rust: rust.to_owned(),
            typescript: typescript_name(rust),
            surface: "s".to_owned(),
            kind,
            endpoints: Vec::new(),
        };
        let unary = api_bones_sdk_model::L2Kind::Unary;
        let document = api_bones_sdk_model::L2Methods {
            schema: String::new(),
            service: "svc".to_owned(),
            crate_name: "c".to_owned(),
            package: "Widgets".to_owned(),
            methods: vec![
                method("svc__Widgets__open_view", "Widgets", "open_view", unary),
                method("svc__WidgetView__reload", "WidgetView", "reload", unary),
                method("svc__WidgetView__pin", "WidgetView", "pin", unary),
            ],
        };
        let rendered =
            client_swift(&objects_ctx(&contract), &model, &document, "Widgets").expect("rendered");
        assert!(
            rendered.client.contains(
                "public final class WidgetView: Sendable {\n    let ffi: WidgetViewFfi\n\n    init(ffi: WidgetViewFfi) {\n        self.ffi = ffi\n    }\n"
            ),
            "{}",
            rendered.client
        );
        assert!(
            rendered.client.contains(
                "public final class Widgets: Sendable {\n    private let ffi: WidgetsFfi\n"
            ),
            "{}",
            rendered.client
        );
        // An object is no field of the entry and the entry never builds one.
        assert!(!rendered.client.contains("public let widgetView"));
        assert!(!rendered.client.contains("try WidgetView(baseUrl"));
        assert!(!rendered.client.contains("try Label(baseUrl"));
        // No member of any class releases an object (the drift check compares
        // this surface).
        for text in [&rendered.client, &rendered.surface] {
            for line in text.lines() {
                let member = line
                    .trim_start()
                    .strip_prefix("public func ")
                    .or_else(|| line.trim_start().strip_prefix("func "))
                    .map(|rest| rest.split('(').next().unwrap_or_default());
                if let Some(member) = member {
                    for banned in ["close", "release", "free", "destroy"] {
                        assert!(
                            !member.to_lowercase().contains(banned),
                            "`{member}` releases: {line}"
                        );
                    }
                }
            }
        }
        assert!(
            rendered.surface.contains(
                "public final class Label: Sendable {\n    public func text() throws -> String\n}\n"
            ),
            "{}",
            rendered.surface
        );
    }

    #[test]
    fn a_client_named_as_a_type_the_package_declares_is_refused() {
        let contract =
            compile("syntax = \"proto3\"; package t.v1; message Args { string id = 1; }");
        let ctx = Ctx {
            contract: &contract,
            service: "svc",
            error: "SvcError".to_owned(),
            header: header("MIT"),
        };
        let document = api_bones_sdk_model::L2Methods {
            schema: String::new(),
            service: "svc".to_owned(),
            crate_name: "c".to_owned(),
            package: "Widgets".to_owned(),
            methods: Vec::new(),
        };
        let mut model = model();
        model.clients[0].ty = "Page".to_owned();
        let refused = client_swift(&ctx, &model, &document, "Widgets")
            .err()
            .expect("refused");
        assert_eq!(
            refused.to_string(),
            "the client `Page` takes a name the package declares"
        );
    }

    #[test]
    fn a_call_trace_carries_baggage_and_describes_its_keys_only() {
        for part in [
            "public struct CallTrace: Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {",
            "public init(traceparent: String? = nil, tracestate: String? = nil, baggage: String? = nil) {",
            "baggage: trace?.baggage,",
            "baggage: \\(ffiBaggageKeys(baggage: baggage)))\"",
            "public var debugDescription: String { description }",
            "\"baggage\": ffiBaggageKeys(baggage: baggage),",
        ] {
            assert!(PAGES_SWIFT.contains(part), "{part}");
        }
        assert!(!PAGES_SWIFT.contains("\\(baggage)"));
        assert!(!PAGES_SWIFT.contains("split(separator:"));
    }

    #[test]
    fn no_emitted_source_prints_the_native_call_context() {
        let client = include_str!(
            "../tests/fixtures/wrapper-swift/golden/Sources/ApiBonesTestService/ApiBonesClient.swift"
        );
        let pages = include_str!(
            "../tests/fixtures/wrapper-swift/golden/Sources/ApiBonesTestService/Pages.swift"
        );
        for line in client.lines().chain(pages.lines()) {
            if line.contains("FfiCallCtx") {
                assert!(
                    line.starts_with("func callCtx(") || line.trim() == "FfiCallCtx(",
                    "{line}"
                );
            }
            if line.contains("callCtx(") && !line.starts_with("func callCtx(") {
                assert!(line.contains("ctx: callCtx("), "{line}");
                for printer in ["\\(", "print", "NSLog", "os_log", "describing"] {
                    assert!(!line.contains(printer), "{line}");
                }
            }
        }
    }
}

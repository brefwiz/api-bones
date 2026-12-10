// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What every wrapper generator reads the same way: the descriptor set that
//! declares the messages the exports cross as, the parameters of an export
//! bound to the fields of its args message, the options of the clients, the
//! uniffi output a native wrapper carries and the spelling of the names.
//!
//! A wrapper maps a field to its own language's type and nothing else; the
//! rules that decide which fields there are, and which are refused, live here
//! once.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, ensure};
use api_bones_sdk_model::{
    Client, Export, FfiUnsupported, HandleKind, Input, Model, Param, Return,
};
use prost_reflect::{DescriptorPool, FieldDescriptor, MessageDescriptor, OneofDescriptor};

use crate::wrapper_files::File;

/// What the generators of the native packages (Kotlin, Swift) both import.
pub(crate) mod prelude {
    pub(crate) use std::collections::BTreeSet;
    pub(crate) use std::fmt::Write as _;
    pub(crate) use std::path::Path;

    pub(crate) use anyhow::{anyhow, ensure};
    pub(crate) use api_bones_sdk_model::{
        Client, Export, HandleKind, Model, Return, Shape, Wire, Wrapper, export_name, l2_methods,
        typescript_name,
    };
    pub(crate) use prost_reflect::{
        EnumDescriptor, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor,
    };

    pub(crate) use super::{
        Binding, Contract, Oneof, bound_fields, exported_oneofs, header, lower_first, merge_option,
        object_params, object_type, option_fields, pascal, read_bindings, read_inputs,
        refuse_credential_objects, refuse_ffi_unsupported, service_pascal, yaml_header,
    };
    pub(crate) use crate::wrapper_files::{File, write};
    pub(crate) use crate::wrapper_package::{FfiLanguage, FfiWrapper as Package};
}

/// The file descriptor set that declares every message the exports cross as.
#[derive(Debug)]
pub struct Contract {
    pool: DescriptorPool,
}

impl Contract {
    /// Reads the descriptor set at `path`.
    ///
    /// # Errors
    ///
    /// A file that cannot be read, or one [`Contract::decode`] refuses.
    pub fn read(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("cannot read the descriptor set {}", path.display()))?;
        Self::decode(&bytes).with_context(|| format!("invalid descriptor set {}", path.display()))
    }

    /// The contract of an encoded `FileDescriptorSet`.
    ///
    /// # Errors
    ///
    /// Bytes that are not a descriptor set, or a set that holds no file.
    pub fn decode(bytes: &[u8]) -> anyhow::Result<Self> {
        let pool = DescriptorPool::decode(bytes)?;
        ensure!(pool.files().next().is_some(), "the descriptor set is empty");
        Ok(Self { pool })
    }

    /// Every descriptor of the set, for a rule that reads options of its own.
    #[must_use]
    pub fn pool(&self) -> &DescriptorPool {
        &self.pool
    }

    pub fn message(&self, full_name: &str) -> anyhow::Result<MessageDescriptor> {
        // A set built from the contract protos alone leaves out a well-known
        // type no proto imports, such as the `Empty` of a zero-argument export.
        self.pool
            .get_message_by_name(full_name)
            .or_else(|| DescriptorPool::global().get_message_by_name(full_name))
            .ok_or_else(|| anyhow!("message `{full_name}` is missing from the descriptor set"))
    }
}

/// What one parameter of a method binds to in the args message.
#[derive(Debug)]
pub(crate) enum Binding {
    /// A singular, `repeated`, map or proto `optional` field.
    Field(FieldDescriptor),
    /// A declared oneof: one discriminated parameter.
    Oneof(Oneof),
}

/// A declared oneof of an args message, bound as one parameter.
#[derive(Debug)]
pub(crate) struct Oneof {
    /// The parameter's name: the oneof's name in lower camel case.
    pub(crate) name: String,
    /// The oneof's name as proto declares it.
    pub(crate) proto_name: String,
    /// The oneof's full proto name.
    pub(crate) full_name: String,
    /// The name of the type a native language declares for it: the message
    /// names it is nested in, then the oneof's.
    pub(crate) type_name: String,
    /// The name of the first member in parameter order, at whose position the
    /// parameter stands.
    pub(crate) slot: String,
    /// The members, in proto declaration order.
    pub(crate) members: Vec<FieldDescriptor>,
}

/// The declared oneof `field` is a member of. The synthetic oneof of a proto
/// `optional` field is none.
pub(crate) fn declared_oneof(field: &FieldDescriptor) -> Option<OneofDescriptor> {
    field
        .containing_oneof()
        .filter(|oneof| !oneof.is_synthetic())
}

/// `name` as protoc spells it in lower camel case.
pub(crate) fn proto_camel(name: &str) -> String {
    let mut out = String::new();
    let mut raise = false;
    for c in name.chars() {
        if c == '_' {
            raise = true;
        } else if raise {
            out.push(c.to_ascii_uppercase());
            raise = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The one parameter `oneof` of `message` binds as, standing where the member
/// `slot` does.
///
/// # Errors
///
/// A list whose page size is a member, and a oneof whose parameter name another
/// field, oneof or parameter of `export` already takes.
fn oneof_of(
    message: &MessageDescriptor,
    export: &Export,
    oneof: &OneofDescriptor,
    slot: String,
) -> anyhow::Result<Oneof> {
    let at = format!("`{}` (oneof `{}`)", export.method, oneof.full_name());
    let members: Vec<FieldDescriptor> = oneof.fields().collect();
    let list = matches!(
        export.ret,
        Return::Handle {
            kind: HandleKind::List,
            ..
        }
    );
    ensure!(
        !(list && members.iter().any(|f| f.json_name() == "pageSize")),
        "{at}: the page size of a list cannot be a member of a oneof"
    );
    let name = proto_camel(oneof.name());
    let field = message.fields().any(|f| f.json_name() == name);
    let other = message
        .oneofs()
        .any(|o| !o.is_synthetic() && o.name() != oneof.name() && proto_camel(o.name()) == name);
    let param = export
        .input
        .params()
        .iter()
        .any(|p| !p.is_field() && p.json_name() == name);
    ensure!(
        !(field || other || param),
        "{at}: another parameter is already named `{name}`"
    );
    let full = message.full_name();
    let nested = full.strip_prefix(message.package_name()).unwrap_or(full);
    let type_name = nested
        .split('.')
        .filter(|segment| !segment.is_empty())
        .chain([name.as_str()])
        .map(pascal)
        .collect();
    Ok(Oneof {
        proto_name: oneof.name().to_owned(),
        full_name: oneof.full_name().to_owned(),
        type_name,
        slot,
        members,
        name,
    })
}

/// Every declared oneof the exports of `model` take, once each, in the order
/// first taken.
///
/// # Errors
///
/// As [`bound_fields`], and two oneofs, or a oneof and a client, that would
/// declare one type name.
pub(crate) fn exported_oneofs(
    contract: &Contract,
    model: &Model,
    reserved: &[&str],
) -> anyhow::Result<Vec<Oneof>> {
    let mut found: Vec<Oneof> = Vec::new();
    for export in model.clients.iter().flat_map(|client| &client.exports) {
        for binding in bound_fields(contract, export, reserved)?.1 {
            let Binding::Oneof(oneof) = binding else {
                continue;
            };
            ensure!(
                model.clients.iter().all(|c| c.ty != oneof.type_name),
                "oneof `{}` and a client would both declare `{}`",
                oneof.full_name,
                oneof.type_name
            );
            match found.iter().find(|seen| seen.type_name == oneof.type_name) {
                Some(seen) => ensure!(
                    seen.full_name == oneof.full_name,
                    "oneofs `{}` and `{}` would both declare `{}`",
                    seen.full_name,
                    oneof.full_name,
                    oneof.type_name
                ),
                None => found.push(oneof),
            }
        }
    }
    Ok(found)
}

/// The args message of `export` and what its parameters bind to, in parameter
/// order: each field as itself, and the members of a declared oneof together as
/// one parameter at the first member's position. A language maps each binding
/// to its own type.
///
/// A message that takes the parameters one by one must declare exactly those
/// fields; a message that is the parameter itself contributes every field it
/// declares. A name in `reserved` is one the generated body owns.
///
/// # Errors
///
/// An args message the descriptor set lacks, one whose field names are not
/// exactly the parameter names, a zero-parameter export whose args are not
/// `google.protobuf.Empty`, a parameter named as a reserved name, and a oneof
/// that cannot be one parameter.
pub(crate) fn bound_fields(
    contract: &Contract,
    export: &Export,
    reserved: &[&str],
) -> anyhow::Result<(MessageDescriptor, Vec<Binding>)> {
    let args = export.args.full_name();
    let message = contract.message(args)?;
    let at = || format!("`{}` (args `{args}`)", export.method);
    let names: Vec<String> = match &export.input {
        Input::Fields(all) => {
            // An object parameter crosses as a handle and a host parameter as
            // the host's value, neither as a field.
            let params: Vec<&Param> = all.iter().filter(|param| param.is_field()).collect();
            if params.is_empty() {
                ensure!(
                    args == "google.protobuf.Empty",
                    "{} takes no parameter, so its args are `google.protobuf.Empty`",
                    at()
                );
            }
            let wanted: BTreeSet<String> = params.iter().map(|param| param.json_name()).collect();
            let declared: BTreeSet<String> =
                message.fields().map(|f| f.json_name().to_owned()).collect();
            ensure!(
                wanted == declared,
                "{}: the message declares fields {declared:?} but the parameters are {wanted:?}",
                at()
            );
            params.iter().map(|param| param.json_name()).collect()
        }
        // The parameter is the message itself: every declared field is an
        // argument, whatever the Rust signature spells.
        Input::Message(_) => message.fields().map(|f| f.json_name().to_owned()).collect(),
    };
    let mut bound: Vec<Binding> = Vec::new();
    for name in names {
        let field = message
            .fields()
            .find(|f| f.json_name() == name)
            .ok_or_else(|| anyhow!("{}: no field `{name}`", at()))?;
        let binding = match declared_oneof(&field) {
            None => Binding::Field(field),
            Some(oneof) => {
                let taken = bound.iter().any(
                    |seen| matches!(seen, Binding::Oneof(seen) if seen.proto_name == oneof.name()),
                );
                if taken {
                    continue;
                }
                Binding::Oneof(oneof_of(&message, export, &oneof, name.clone())?)
            }
        };
        let spelled = match &binding {
            Binding::Field(_) => name.as_str(),
            Binding::Oneof(oneof) => oneof.name.as_str(),
        };
        ensure!(
            !reserved.contains(&spelled),
            "{}: parameter `{spelled}` takes a name the generated body owns ({})",
            at(),
            reserved.join(", ")
        );
        bound.push(binding);
    }
    Ok((message, bound))
}

/// Refuses a model with a `#[client(object, credential)]` type for a wrapper
/// of `language`, which has no way to hand the object to a session: the
/// object is never generated without it.
///
/// # Errors
///
/// A model that has such a type, named in the error.
pub(crate) fn refuse_credential_objects(model: &Model, language: &str) -> anyhow::Result<()> {
    ensure!(
        model.credential_objects.is_empty(),
        "`{}` is a `#[client(object, credential)]` type, and the {language} wrapper does not \
         generate a credential object: {language} is not a declared target of it",
        model.credential_objects.join("`, `")
    );
    Ok(())
}

/// Refuses a model with an export that has no native binding, for a wrapper of
/// `language`: the export is never skipped or stubbed. `model` is the one scoped to the package, so an
/// export of a surface that does not list the package refuses nothing.
///
/// # Errors
///
/// A model that has such an export, naming the export and the reason.
pub(crate) fn refuse_ffi_unsupported(model: &Model, language: &str) -> anyhow::Result<()> {
    if let Some(held) = model.statics.first() {
        anyhow::bail!(
            "static object {}: the {language} wrapper does not generate an exported static, and \
             {language} is not a declared target of it",
            held.name
        );
    }
    if let Some(field) = model.object_fields.first() {
        anyhow::bail!(
            "object property {} of `{}`: the {language} wrapper does not generate a property, and \
             {language} is not a declared target of it",
            field.name,
            field.ty
        );
    }
    for client in &model.clients {
        if let Some(export) = client.exports.iter().find(|e| e.js_name.is_some()) {
            anyhow::bail!(
                "`js_name` on {}: the {language} wrapper does not rename an export, and \
                 {language} is not a declared target of it",
                export.method
            );
        }
        if model.roots.contains(&client.ty)
            && let Some(export) = client.exports.first()
        {
            anyhow::bail!(
                "root member {}: the {language} wrapper has no generated entry to hold it, and \
                 {language} is not a declared target of it",
                export.method
            );
        }
        if let Some((_, method)) = model.env_exports.iter().find(|(ty, method)| {
            *ty == client.ty && client.exports.iter().any(|export| export.method == *method)
        }) {
            anyhow::bail!(
                "`CallEnv` parameter of {method}: the {language} wrapper has no env to pass it, \
                 and {language} is not a declared target of it"
            );
        }
        for export in &client.exports {
            if export.ffi_unsupported() == Some(FfiUnsupported::AsyncFunction) {
                anyhow::bail!(
                    "async function {} of `{}`: the {language} wrapper does not generate an async \
                     function with no receiver, and {language} is not a declared target of it",
                    export.method,
                    client.ty
                );
            }
            if export.ffi_unsupported() == Some(FfiUnsupported::OptionalReturn) {
                anyhow::bail!(
                    "optional return of {} of `{}`: the {language} wrapper does not generate an \
                     optional return, and {language} is not a declared target of it",
                    export.method,
                    client.ty
                );
            }
            if let Some(host) = export.input.params().iter().find_map(Param::host_name) {
                anyhow::bail!(
                    "host interface {host} on {} of `{}`: the {language} wrapper does not generate \
                     a host interface, and {language} is not a declared target of it",
                    export.method,
                    client.ty
                );
            }
        }
    }
    Ok(())
}

/// The host interface parameters of `export` (`&dyn T` of a `#[client(host)]`
/// trait), in signature order. Each crosses as the host's value beside the args
/// message.
pub(crate) fn host_params(export: &Export) -> Vec<&Param> {
    export
        .input
        .params()
        .iter()
        .filter(|param| param.host)
        .collect()
}

/// The object parameters of `export` (`&T` of a `#[client(object)]` type), in
/// signature order. Each crosses as a handle beside the args message.
pub(crate) fn object_params(export: &Export) -> Vec<&Param> {
    export
        .input
        .params()
        .iter()
        .filter(|param| param.object)
        .collect()
}

/// The type an object parameter `&T` is taken as: `T`.
pub(crate) fn object_type(param: &Param) -> String {
    param.ty.trim_start_matches('&').trim().to_owned()
}

/// One argument of a call, in the position its parameter has.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    /// The parameter's name as the Rust signature spells it, which is the
    /// proto field name the program keys its arguments by.
    pub name: String,
    /// The value the program passes.
    pub value: serde_json::Value,
    /// The parameter is `Option<_>`: a wrapper carries it as an option, not
    /// as a required parameter.
    pub optional: bool,
}

/// The arguments `args` of `client::method`, in the order the wrappers
/// declare the parameters: the order of `Export::input`, the one
/// `bound_fields` binds fields in.
///
/// # Errors
///
/// A client or method the model lacks, an export that takes its message
/// whole, an argument that is no parameter, and a required parameter the
/// arguments lack.
pub fn ordered_args(
    model: &Model,
    client: &str,
    method: &str,
    args: &serde_json::Value,
) -> anyhow::Result<Vec<Bound>> {
    let export = model
        .clients
        .iter()
        .filter(|c| c.ty == client)
        .flat_map(|c| &c.exports)
        .find(|e| e.method == method)
        .ok_or_else(|| anyhow!("the model has no export `{client}::{method}`"))?;
    let at = format!("`{client}::{method}`");
    ensure!(
        matches!(export.input, Input::Fields(_)),
        "{at} takes its message whole, so it has no positional order"
    );
    let params: Vec<(String, bool)> = export
        .input
        .params()
        .iter()
        .map(|p| {
            let ty: String = p.ty.split_whitespace().collect();
            (p.name.clone(), ty.starts_with("Option<"))
        })
        .collect();
    bind(&at, &params, args)
}

/// The arguments `args` of the static export `at`, whose parameters are the
/// required `names` in order.
///
/// # Errors
///
/// An argument that is no parameter, and a parameter the arguments lack.
pub fn ordered_names(
    at: &str,
    names: &[&str],
    args: &serde_json::Value,
) -> anyhow::Result<Vec<Bound>> {
    let params: Vec<(String, bool)> = names.iter().map(|n| ((*n).to_owned(), false)).collect();
    bind(at, &params, args)
}

fn bind(
    at: &str,
    params: &[(String, bool)],
    args: &serde_json::Value,
) -> anyhow::Result<Vec<Bound>> {
    let empty = serde_json::Map::new();
    let given = match args {
        serde_json::Value::Object(map) => map,
        serde_json::Value::Null => &empty,
        other => anyhow::bail!("{at}: the arguments are not an object: {other}"),
    };
    for key in given.keys() {
        ensure!(
            params.iter().any(|(name, _)| name == key),
            "{at}: `{key}` is no parameter; the parameters are {:?}",
            params
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
        );
    }
    let mut bound = Vec::new();
    for (name, optional) in params {
        match given.get(name) {
            Some(value) => bound.push(Bound {
                name: name.clone(),
                value: value.clone(),
                optional: *optional,
            }),
            None => ensure!(
                *optional,
                "{at}: the required parameter `{name}` has no argument"
            ),
        }
    }
    Ok(bound)
}

/// The fields of the options message of every client that has one, each with
/// its client, in client order.
///
/// # Errors
///
/// An options message the descriptor set lacks, and an option that carries
/// transport trust or names the server, however deeply nested (see
/// [`crate::option_guard::check_options`]).
pub(crate) fn option_fields<'m>(
    contract: &Contract,
    model: &'m Model,
) -> anyhow::Result<Vec<(&'m Client, FieldDescriptor)>> {
    let mut found = Vec::new();
    for client in &model.clients {
        let Some(options) = &client.options else {
            continue;
        };
        let message = contract.message(&options.full_name)?;
        crate::option_guard::check_options(&message)
            .with_context(|| format!("the options of `{}`", client.ty))?;
        if let Some(oneof) = message.fields().find_map(|f| declared_oneof(&f)) {
            return Err(anyhow!(
                "the options of `{}` declare the oneof `{}`, which options cannot spell",
                client.ty,
                oneof.full_name()
            ));
        }
        found.extend(message.fields().map(|field| (client, field)));
    }
    Ok(found)
}

/// Adds the option `name` of type `ty`, taken by the client `client`, to the
/// union of the options of every client, in order of first appearance.
///
/// # Errors
///
/// An option another client already takes with a different type.
pub(crate) fn merge_option(
    union: &mut Vec<(String, String)>,
    name: String,
    ty: String,
    client: &str,
) -> anyhow::Result<()> {
    match union.iter().find(|(seen, _)| *seen == name) {
        Some((_, seen)) if *seen != ty => Err(anyhow!(
            "option `{name}` of `{client}` is `{ty}` but another client takes it as `{seen}`"
        )),
        Some(_) => Ok(()),
        None => {
            union.push((name, ty));
            Ok(())
        }
    }
}

/// `name` with its first character upper-cased.
pub(crate) fn pascal(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `name` with its first character lower-cased.
pub fn lower_first(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `Svc` of the service `svc`, as a type-name prefix.
pub fn service_pascal(service: &str) -> String {
    service
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(pascal)
        .collect()
}

/// The `name` of the `[package]` table of the manifest in `krate`.
///
/// # Errors
///
/// A manifest that cannot be read or names no crate.
pub(crate) fn crate_name(krate: &Path) -> anyhow::Result<String> {
    package_string(krate, "name", "names no crate")
}

/// The SPDX `license` of the `[package]` table of the manifest in `krate`,
/// which every generated file of the package states in its header. A
/// `license.workspace = true` crate spells the license in its own manifest
/// for the generator.
///
/// # Errors
///
/// A manifest that cannot be read or declares no literal license.
pub fn crate_license(krate: &Path) -> anyhow::Result<String> {
    package_string(krate, "license", "declares no literal license")
}

/// The `//` header of a generated source file of a package licensed `license`.
pub(crate) fn header(license: &str) -> String {
    format!(
        "// SPDX-License-Identifier: {license}\n// Generated by api-bones-sdk-gen; do not edit.\n"
    )
}

/// The `#` header of a generated YAML file of a package licensed `license`.
pub(crate) fn yaml_header(license: &str) -> String {
    format!(
        "# SPDX-License-Identifier: {license}\n# Generated by api-bones-sdk-gen; do not edit.\n"
    )
}

/// The string `key` of the `[package]` table of the manifest in `krate`;
/// `missing` finishes the refusal when the table has none.
fn package_string(krate: &Path, key: &str, missing: &str) -> anyhow::Result<String> {
    let path = krate.join("Cargo.toml");
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    text.lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .find_map(|line| {
            let value = line.strip_prefix(key)?.trim_start().strip_prefix('=')?;
            Some(value.trim().trim_matches('"').to_owned())
        })
        .ok_or_else(|| anyhow!("{} {missing}", path.display()))
}

/// The model of the crate, the contract of the descriptor set and the
/// bindings directory `args` name; `missing_bindings` is the refusal when
/// `--bindings` is absent. Bindings that name a gated export are refused, as
/// every native wrapper publishes them as they are.
///
/// # Errors
///
/// A crate, descriptor set or bindings directory that cannot be read, a
/// missing `--bindings`, and a bindings file that names a gated export.
pub(crate) fn read_inputs<'a>(
    args: &'a crate::WrapperArgs,
    service: &str,
    missing_bindings: &'static str,
) -> anyhow::Result<(Model, Contract, &'a Path)> {
    let model = crate::features::read_supported_model(&args.krate)?;
    let contract = Contract::read(&args.descriptor)?;
    let root = args
        .bindings
        .as_deref()
        .ok_or_else(|| anyhow!(missing_bindings))?;
    refuse_bound_leak(&model, service, &read_bindings(root)?)?;
    Ok((model, contract, root))
}

/// Refuses uniffi bindings that declare a gated export of `model`: its native
/// symbol, the C symbol that ends in it, or the name the bindgen gives it.
pub(crate) fn refuse_bound_leak(
    model: &Model,
    service: &str,
    bindings: &[File],
) -> anyhow::Result<()> {
    for client in &model.clients {
        for export in &client.exports {
            let Some(gate) = &export.gate else { continue };
            let mut symbol = api_bones_sdk_model::export_name(service, &client.ty, &export.method)?
                .to_lowercase();
            while symbol.contains("__") {
                symbol = symbol.replace("__", "_");
            }
            let bound = api_bones_sdk_model::typescript_name(&symbol);
            let c_symbol = format!("_func_{symbol}");
            let leaked = bindings.iter().find(|(_, text)| {
                text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .any(|word| word == symbol || word == bound || word.ends_with(&c_symbol))
            });
            if let Some((path, _)) = leaked {
                return Err(anyhow!(
                    "the bindings file `{path}` declares `{}::{}`, an export gated by the \
                     feature `{gate}`: build the published bindings without it",
                    client.ty,
                    export.method
                ));
            }
        }
    }
    Ok(())
}

/// Every file under `root`: its path relative to `root`, with `/` separators,
/// and its text, in path order.
///
/// # Errors
///
/// A root that is missing or holds no file, and a file that is not text.
pub(crate) fn read_bindings(root: &Path) -> anyhow::Result<Vec<File>> {
    let mut paths = Vec::new();
    collect(root, &mut paths)?;
    ensure!(
        !paths.is_empty(),
        "the bindings directory {} holds no file",
        root.display()
    );
    paths.sort();
    let mut files = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let relative = path.strip_prefix(root).expect("under the root");
        files.push((relative.to_string_lossy().replace('\\', "/"), text));
    }
    Ok(files)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let entries =
        std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn kotlin_and_swift_refuse_an_async_module_function_naming_it() {
        let model = api_bones_sdk_model::Model::from_source(
            "#[client(surface = \"s\")] mod m { #[export] pub async fn go() -> Result<(), Error> { body() } }",
        )
        .expect("a model");
        for language in ["Kotlin", "Swift"] {
            let refused = super::refuse_ffi_unsupported(&model, language)
                .expect_err("refused")
                .to_string();
            assert!(
                refused.contains("async function go of `m`") && refused.contains(language),
                "{refused}"
            );
        }
    }

    #[test]
    fn kotlin_and_swift_refuse_a_host_interface_naming_it_and_the_export() {
        for language in ["Kotlin", "Swift"] {
            super::refuse_ffi_unsupported(&api_bones_sdk_model::Model::default(), language)
                .expect("a model with no host interface");
            let model = api_bones_sdk_model::Model::from_source(
                r#"
                #[client(host)]
                pub trait Claims {}
                #[client(surface = "s", proto = t::v1)]
                impl C { #[export(sync)] pub fn take(&self, claims: &dyn Claims) -> bool { body() } }
                "#,
            )
            .expect("a model");
            let refused = super::refuse_ffi_unsupported(&model, language)
                .expect_err("refused")
                .to_string();
            assert!(
                refused.contains("host interface Claims on take of `C`")
                    && refused.contains(language),
                "{refused}"
            );
        }
    }

    #[test]
    fn kotlin_and_swift_refuse_a_credential_object_by_name() {
        for language in ["Kotlin", "Swift"] {
            super::refuse_credential_objects(&api_bones_sdk_model::Model::default(), language)
                .expect("a model with no credential object");
            let model = api_bones_sdk_model::Model::from_source(
                "#[client(object, credential)]\npub struct Held;",
            )
            .expect("a model");
            let refused = super::refuse_credential_objects(&model, language)
                .expect_err("refused")
                .to_string();
            assert!(refused.contains("`Held`"), "{refused}");
            assert!(refused.contains(language), "{refused}");
        }
    }

    #[test]
    fn kotlin_and_swift_refuse_a_credential_object_that_names_its_peers() {
        let model = api_bones_sdk_model::Model::from_source(
            r#"
            #[client(object, credential)]
            pub struct Pinned;
            impl CredentialSource for Pinned {
                fn peers(&self) -> Option<BTreeSet<String>> {
                    Some(["spiffe://td/svc/a".to_owned()].into())
                }
            }
            "#,
        )
        .expect("a model");
        for language in ["Kotlin", "Swift"] {
            let refused = super::refuse_credential_objects(&model, language)
                .expect_err("refused")
                .to_string();
            assert_eq!(
                refused,
                format!(
                    "`Pinned` is a `#[client(object, credential)]` type, and the {language} \
                     wrapper does not generate a credential object: {language} is not a declared \
                     target of it"
                )
            );
        }
    }

    use super::testkit::{compile, descriptor_file, scratch};
    use super::*;
    use api_bones_sdk_model::{ProtoRef, Return, Shape, Wire};

    fn contract_of(messages: &str) -> Contract {
        compile(&format!(
            "syntax = \"proto3\";\npackage t.v1;\n{messages}\n"
        ))
    }

    fn message_wire(name: &str) -> Wire {
        Wire::Message(ProtoRef {
            path: format!("t::{name}"),
            full_name: format!("t.v1.{name}"),
        })
    }

    fn param(name: &str) -> Param {
        Param {
            name: name.to_owned(),
            ty: "String".to_owned(),
            by_ref: false,
            object: false,
            host: false,
        }
    }

    fn export_of(input: Input, args: Wire) -> Export {
        Export {
            method: "get".to_owned(),
            shape: Shape::Method,
            sync: false,
            local: false,
            surface: "sdk-call".to_owned(),
            input,
            args,
            ret: Return::Unit,
            gate: None,
            js_name: None,
        }
    }

    fn fields_of(params: &[&str], args: Wire) -> Export {
        export_of(
            Input::Fields(params.iter().map(|name| param(name)).collect()),
            args,
        )
    }

    fn json_names(bound: &[Binding]) -> Vec<String> {
        bound
            .iter()
            .map(|binding| match binding {
                Binding::Field(field) => field.json_name().to_owned(),
                Binding::Oneof(oneof) => oneof.name.clone(),
            })
            .collect()
    }

    const TARGETED: &str = "message Args { string id = 1; oneof grant_target { string delegation_id = 2; uint64 serial = 3; } optional uint32 limit = 4; }";

    #[test]
    fn a_declared_oneof_is_one_parameter_at_its_first_members_position() {
        let contract = contract_of(TARGETED);
        let export = fields_of(
            &["serial", "id", "delegationId", "limit"],
            message_wire("Args"),
        );
        let (_, bound) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(json_names(&bound), ["grantTarget", "id", "limit"]);
        let Binding::Oneof(oneof) = &bound[0] else {
            panic!("a oneof");
        };
        assert_eq!(oneof.slot, "serial");
        assert_eq!(oneof.type_name, "ArgsGrantTarget");
        let members: Vec<&str> = oneof
            .members
            .iter()
            .map(FieldDescriptor::json_name)
            .collect();
        assert_eq!(members, ["delegationId", "serial"]);
        assert!(matches!(&bound[2], Binding::Field(field) if field.json_name() == "limit"));
        let whole = export_of(Input::Message(param("args")), message_wire("Args"));
        let (_, bound) = bound_fields(&contract, &whole, &[]).expect("bound");
        assert_eq!(json_names(&bound), ["id", "grantTarget", "limit"]);
        let refused = bound_fields(&contract, &whole, &["grantTarget"]).expect_err("refused");
        assert!(refused.to_string().contains("`grantTarget`"), "{refused}");
    }

    #[test]
    fn a_oneof_that_cannot_be_one_parameter_is_refused() {
        let contract =
            contract_of("message Args { oneof by_page { uint32 page_size = 1; string id = 2; } }");
        let mut export = export_of(Input::Message(param("args")), message_wire("Args"));
        export.ret = Return::Handle {
            kind: api_bones_sdk_model::HandleKind::List,
            item: Wire::Empty,
        };
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert!(refused.to_string().contains("page size"), "{refused}");
        let contract = contract_of(
            "message Args { string aB = 1 [json_name = \"grantTarget\"]; oneof grant_target { string id = 2; } }",
        );
        let export = export_of(Input::Message(param("args")), message_wire("Args"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert!(refused.to_string().contains("already named"), "{refused}");
    }

    #[test]
    fn a_oneof_named_as_another_oneof_or_a_parameter_that_is_no_field_is_refused() {
        let contract = contract_of(
            "message Args { oneof grant_target { string a = 1; } oneof grantTarget { string b = 2; } }",
        );
        let export = export_of(Input::Message(param("args")), message_wire("Args"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert!(refused.to_string().contains("already named"), "{refused}");
        let contract = contract_of("message Args { oneof grant_target { string id = 1; } }");
        let mut export = fields_of(&["id", "grant_target"], message_wire("Args"));
        let Input::Fields(params) = &mut export.input else {
            unreachable!("fields_of builds fields");
        };
        params[1].object = true;
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert!(refused.to_string().contains("already named"), "{refused}");
    }

    /// A model of the one client `ty` with `exports`.
    fn model_of(ty: &str, exports: Vec<Export>) -> api_bones_sdk_model::Model {
        let mut model = api_bones_sdk_model::Model::from_source(&format!(
            "#[client(surface = \"s\", proto = t::v1)] impl {ty} {{ #[export(sync)] pub fn label(&self) -> String {{ body() }} }}"
        ))
        .expect("a model");
        model.clients[0].exports = exports;
        model
    }

    #[test]
    fn a_oneof_and_a_client_that_would_declare_one_type_are_refused() {
        let contract = contract_of("message Args { oneof target { string id = 1; } }");
        let export = export_of(Input::Message(param("args")), message_wire("Args"));
        let model = model_of("ArgsTarget", vec![export]);
        let refused = exported_oneofs(&contract, &model, &[])
            .expect_err("refused")
            .to_string();
        assert!(
            refused
                .contains("oneof `t.v1.Args.target` and a client would both declare `ArgsTarget`"),
            "{refused}"
        );
    }

    #[test]
    fn two_oneofs_that_would_declare_one_type_are_refused() {
        let contract = contract_of(
            "message A { message B { oneof c { string id = 1; } } } message AB { oneof c { string id = 1; } }",
        );
        let exports = ["A.B", "AB"]
            .map(|message| export_of(Input::Message(param("args")), message_wire(message)));
        let model = model_of("Widgets", exports.to_vec());
        let refused = exported_oneofs(&contract, &model, &[])
            .expect_err("refused")
            .to_string();
        assert!(
            refused.contains("oneofs `t.v1.A.B.c` and `t.v1.AB.c` would both declare `ABC`"),
            "{refused}"
        );
    }

    #[test]
    fn a_well_known_type_no_proto_imports_still_resolves() {
        let contract = compile("syntax = \"proto3\"; package t.v1; message A { uint32 a = 1; }");
        assert_eq!(
            contract
                .message("google.protobuf.Empty")
                .expect("well-known")
                .full_name(),
            "google.protobuf.Empty"
        );
        assert!(contract.message("t.v1.Missing").is_err());
    }

    #[test]
    fn a_descriptor_set_must_hold_a_file_and_be_readable() {
        assert!(
            Contract::decode(&[])
                .expect_err("empty")
                .to_string()
                .contains("empty")
        );
        assert!(Contract::decode(&[0xff, 0xff]).is_err());
        let missing = Contract::read(Path::new("/nonexistent/contract.fds")).expect_err("refused");
        assert!(format!("{missing:#}").contains("cannot read the descriptor set"));
        let dir = scratch("fds-invalid");
        std::fs::write(dir.join("c.fds"), [0xff, 0xff]).expect("file");
        let invalid = Contract::read(&dir.join("c.fds")).expect_err("refused");
        assert!(format!("{invalid:#}").contains("invalid descriptor set"));
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_descriptor_set_on_disk_is_read_back() {
        let path = descriptor_file("read-back");
        let contract = Contract::read(&path).expect("read");
        assert!(contract.message("contract.v1.Widget").is_ok());
        std::fs::remove_file(path).expect("cleaned");
    }

    #[test]
    fn parameters_bind_to_the_fields_in_parameter_order() {
        let contract = contract_of("message Args { string id = 1; optional uint32 limit = 2; }");
        let export = fields_of(&["limit", "id"], message_wire("Args"));
        let (message, fields) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(message.full_name(), "t.v1.Args");
        assert_eq!(json_names(&fields), ["limit", "id"]);
    }

    #[test]
    fn an_object_parameter_is_no_field_of_the_args_message() {
        let contract = contract_of("message Args { string id = 1; }");
        let mut export = fields_of(&["a", "id", "b"], message_wire("Args"));
        let Input::Fields(params) = &mut export.input else {
            unreachable!("fields_of builds fields");
        };
        params[0].object = true;
        params[2].object = true;
        let (_, fields) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(json_names(&fields), ["id"]);
        assert_eq!(
            object_params(&export)
                .iter()
                .map(|param| param.name.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        let mut alone = fields_of(&["a", "b"], Wire::Empty);
        let Input::Fields(params) = &mut alone.input else {
            unreachable!("fields_of builds fields");
        };
        params.iter_mut().for_each(|param| param.object = true);
        let (message, fields) = bound_fields(&contract, &alone, &[]).expect("bound");
        assert_eq!(message.full_name(), "google.protobuf.Empty");
        assert!(fields.is_empty());
    }

    #[test]
    fn an_export_with_no_parameter_binds_no_field_to_the_empty_message() {
        let contract = contract_of("message Args { string id = 1; }");
        let export = fields_of(&[], Wire::Empty);
        let (message, fields) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(message.full_name(), "google.protobuf.Empty");
        assert!(fields.is_empty());
    }

    #[test]
    fn an_export_with_no_parameter_whose_args_are_not_empty_is_refused() {
        let contract = contract_of("message Args { string id = 1; }");
        let export = fields_of(&[], message_wire("Args"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert_eq!(
            refused.to_string(),
            "`get` (args `t.v1.Args`) takes no parameter, so its args are `google.protobuf.Empty`"
        );
    }

    #[test]
    fn an_args_message_whose_fields_are_not_the_parameters_is_refused() {
        let contract = contract_of("message Args { string name = 1; }");
        let export = fields_of(&["id"], message_wire("Args"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert_eq!(
            refused.to_string(),
            "`get` (args `t.v1.Args`): the message declares fields {\"name\"} but the parameters are {\"id\"}"
        );
    }

    #[test]
    fn an_args_message_the_descriptor_set_lacks_is_refused() {
        let contract = contract_of("message Args { string id = 1; }");
        let export = fields_of(&["id"], message_wire("Absent"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert!(refused.to_string().contains("t.v1.Absent"), "{refused}");
    }

    #[test]
    fn a_message_parameter_takes_every_declared_field_in_proto_order() {
        let contract = contract_of("message Args { string id = 1; uint32 limit = 2; }");
        let export = export_of(Input::Message(param("args")), message_wire("Args"));
        let (_, fields) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(json_names(&fields), ["id", "limit"]);
    }

    #[test]
    fn a_parameter_may_not_take_a_reserved_name_by_either_input() {
        let contract = contract_of("message Args { string request = 1; }");
        for export in [
            fields_of(&["request"], message_wire("Args")),
            export_of(Input::Message(param("args")), message_wire("Args")),
        ] {
            let refused =
                bound_fields(&contract, &export, &["request", "ctx"]).expect_err("refused");
            assert_eq!(
                refused.to_string(),
                "`get` (args `t.v1.Args`): parameter `request` takes a name the generated body owns (request, ctx)"
            );
            assert!(bound_fields(&contract, &export, &[]).is_ok());
        }
    }

    fn model_with(contract: &str, message: &str) -> (Contract, Model) {
        let model = Model {
            clients: vec![Client {
                ty: "NumbersClient".to_owned(),
                module: false,
                object: false,
                surface: "sdk-call".to_owned(),
                proto: None,
                exports: Vec::new(),
                options: Some(ProtoRef {
                    path: format!("t::{message}"),
                    full_name: format!("t.v1.{message}"),
                }),
            }],
            ..Model::default()
        };
        (contract_of(contract), model)
    }

    #[test]
    fn a_native_wrapper_refuses_a_call_env_parameter() {
        let model = Model::from_source(
            "#[client(surface = \"s\", proto = generated::c::v1)] mod m { \
             #[export(sync)] pub fn ready(env: CallEnv) -> bool { body() } }",
        )
        .expect("model");
        for language in ["Kotlin", "Swift"] {
            let refused = refuse_ffi_unsupported(&model, language).expect_err("refused");
            assert!(refused.to_string().contains("`CallEnv` parameter of ready"));
        }
    }

    fn refusal(contract: &str, message: &str) -> String {
        let (contract, model) = model_with(contract, message);
        format!(
            "{:#}",
            option_fields(&contract, &model).expect_err("refused")
        )
    }

    #[test]
    fn the_options_of_every_client_come_with_their_client() {
        let (contract, mut model) = model_with(
            "message Options { uint32 page_size = 1; string tenant = 2; }",
            "Options",
        );
        let mut bare = model.clients[0].clone();
        bare.ty = "BareClient".to_owned();
        bare.options = None;
        model.clients.push(bare);
        let found = option_fields(&contract, &model).expect("allowed");
        let named: Vec<(&str, &str)> = found
            .iter()
            .map(|(client, field)| (client.ty.as_str(), field.json_name()))
            .collect();
        assert_eq!(
            named,
            [("NumbersClient", "pageSize"), ("NumbersClient", "tenant")]
        );
    }

    #[test]
    fn an_option_naming_a_root_pin_verifier_or_address_is_refused() {
        for (field, name) in [
            ("string ca_pem = 1;", "ca_pem"),
            ("string host = 1;", "host"),
            ("string base_url = 1;", "base_url"),
            ("string spki_pin = 1;", "spki_pin"),
        ] {
            let refused = refusal(&format!("message Options {{ {field} }}"), "Options");
            assert!(
                refused.contains(&format!("option `Options.{name}`")),
                "{refused}"
            );
            assert!(
                refused.contains("the options of `NumbersClient`"),
                "{refused}"
            );
        }
    }

    #[test]
    fn trust_nested_in_a_message_typed_option_is_refused() {
        let refused = refusal(
            "message TransportSettings { string ca_pem = 1; }\nmessage Options { TransportSettings transport = 1; }",
            "Options",
        );
        assert!(
            refused.contains("option `Options.transport.ca_pem`"),
            "{refused}"
        );
    }

    #[test]
    fn a_message_typed_option_named_for_tls_is_refused() {
        let refused = refusal(
            "message TlsSettings { uint32 level = 1; }\nmessage Options { TlsSettings settings = 1; }",
            "Options",
        );
        assert!(refused.contains("holds `t.v1.TlsSettings`"), "{refused}");
    }

    #[test]
    fn an_options_message_the_descriptor_set_lacks_is_refused() {
        let (contract, mut model) =
            model_with("message Options { uint32 page_size = 1; }", "Options");
        model.clients[0].options = Some(ProtoRef {
            path: "t::Absent".to_owned(),
            full_name: "t.v1.Absent".to_owned(),
        });
        let refused = option_fields(&contract, &model).expect_err("refused");
        assert!(refused.to_string().contains("t.v1.Absent"), "{refused}");
    }

    #[test]
    fn one_option_with_two_types_is_refused_and_the_union_keeps_first_appearance() {
        let mut union = Vec::new();
        merge_option(&mut union, "tenant".into(), "string".into(), "A").expect("first");
        merge_option(&mut union, "retries".into(), "bigint".into(), "A").expect("second");
        merge_option(&mut union, "tenant".into(), "string".into(), "B").expect("same type");
        let refused =
            merge_option(&mut union, "tenant".into(), "bigint".into(), "B").expect_err("refused");
        assert_eq!(
            refused.to_string(),
            "option `tenant` of `B` is `bigint` but another client takes it as `string`"
        );
        assert_eq!(
            union,
            [
                ("tenant".to_owned(), "string".to_owned()),
                ("retries".to_owned(), "bigint".to_owned())
            ]
        );
    }

    fn numbers() -> Model {
        Model::from_source(
            r#"
            #[client(surface = "s", proto = generated::contract::sdk::v1)]
            impl NumbersClient {
                #[export]
                pub fn list_numbers(
                    &self, limit: u32, since: Option<SystemTime>,
                ) -> ListCall<generated::contract::sdk::v1::Number> { body() }
                #[export(sync, args = generated::contract::v1::Eight)]
                pub fn echo(request: generated::contract::v1::Eight) -> String { body() }
            }
            "#,
        )
        .expect("model")
    }

    fn names(bound: &[Bound]) -> Vec<&str> {
        bound.iter().map(|b| b.name.as_str()).collect()
    }

    #[test]
    fn arguments_come_in_parameter_order_whatever_order_the_program_keys_them() {
        let args = serde_json::json!({"since": "t", "limit": 3});
        let bound = ordered_args(&numbers(), "NumbersClient", "list_numbers", &args).expect("ok");
        assert_eq!(names(&bound), ["limit", "since"]);
        assert_eq!(bound[0].value, serde_json::json!(3));
        assert!(!bound[0].optional && bound[1].optional);
    }

    #[test]
    fn an_optional_parameter_may_be_left_out_and_a_required_one_may_not() {
        let model = numbers();
        let bound = ordered_args(
            &model,
            "NumbersClient",
            "list_numbers",
            &serde_json::json!({"limit": 1}),
        )
        .expect("ok");
        assert_eq!(names(&bound), ["limit"]);
        let refused = ordered_args(
            &model,
            "NumbersClient",
            "list_numbers",
            &serde_json::json!({}),
        )
        .expect_err("refused");
        assert_eq!(
            refused.to_string(),
            "`NumbersClient::list_numbers`: the required parameter `limit` has no argument"
        );
    }

    #[test]
    fn an_argument_that_is_no_parameter_is_refused() {
        let refused = ordered_args(
            &numbers(),
            "NumbersClient",
            "list_numbers",
            &serde_json::json!({"limit": 1, "page": 2}),
        )
        .expect_err("refused");
        assert!(
            refused.to_string().contains("`page` is no parameter"),
            "{refused}"
        );
    }

    #[test]
    fn arguments_that_are_not_an_object_are_refused_and_null_is_none() {
        let model = numbers();
        let refused = ordered_args(
            &model,
            "NumbersClient",
            "list_numbers",
            &serde_json::json!([1]),
        )
        .expect_err("refused");
        assert!(refused.to_string().contains("not an object"), "{refused}");
        let bound = ordered_names("`f`", &[], &serde_json::Value::Null).expect("none");
        assert!(bound.is_empty());
    }

    #[test]
    fn an_export_the_model_lacks_or_that_takes_its_message_whole_is_refused() {
        let model = numbers();
        let args = serde_json::json!({});
        let missing = ordered_args(&model, "NumbersClient", "absent", &args).expect_err("refused");
        assert!(
            missing
                .to_string()
                .contains("no export `NumbersClient::absent`"),
            "{missing}"
        );
        let whole = ordered_args(&model, "NumbersClient", "echo", &args).expect_err("refused");
        assert!(
            whole.to_string().contains("takes its message whole"),
            "{whole}"
        );
    }

    #[test]
    fn a_static_export_binds_its_names_in_order_and_refuses_the_rest() {
        let args = serde_json::json!({"high": 5, "value": 9, "low": 1});
        let bound = ordered_names("`clamp`", &["value", "low", "high"], &args).expect("ok");
        assert_eq!(names(&bound), ["value", "low", "high"]);
        let extra = serde_json::json!({"value": 1, "low": 0, "high": 2, "x": 1});
        assert!(ordered_names("`clamp`", &["value", "low", "high"], &extra).is_err());
        let short = serde_json::json!({"value": 1});
        assert!(ordered_names("`clamp`", &["value", "low", "high"], &short).is_err());
    }

    #[test]
    fn a_service_and_a_type_become_names() {
        assert_eq!(service_pascal("api-bones test"), "ApiBonesTest");
        assert_eq!(service_pascal("api-bones"), "ApiBones");
        assert_eq!(lower_first("ApiBonesTest"), "apiBonesTest");
        assert_eq!(pascal("widgetId"), "WidgetId");
        assert_eq!(lower_first(""), "");
        assert_eq!(pascal(""), "");
    }

    #[test]
    fn the_crate_name_is_the_name_of_the_package_table() {
        let dir = scratch("crate-name");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nname = \"not-this\"\n\n[package]\nversion = \"1.0.0\"\nname = \"widgets-l2\"\n\n[dependencies]\nname = \"nor-this\"\n",
        )
        .expect("manifest");
        assert_eq!(crate_name(&dir).expect("a name"), "widgets-l2");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_manifest_that_is_missing_or_names_no_crate_is_refused() {
        let dir = scratch("crate-name-refused");
        let missing = crate_name(&dir).expect_err("no manifest");
        assert!(missing.to_string().contains("cannot read"), "{missing}");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nversion = \"1.0.0\"\n\n[dependencies]\nname = \"nope\"\n",
        )
        .expect("manifest");
        let unnamed = crate_name(&dir).expect_err("no name");
        assert!(unnamed.to_string().contains("names no crate"), "{unnamed}");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_license_is_the_literal_of_the_package_table() {
        let dir = scratch("crate-license");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"c\"\nlicense = \"LicenseRef-Brefwiz-Proprietary\"\n\n[dependencies]\nlicense = \"nor-this\"\n",
        )
        .expect("manifest");
        assert_eq!(
            crate_license(&dir).expect("a license"),
            "LicenseRef-Brefwiz-Proprietary"
        );
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"c\"\nlicense.workspace = true\n",
        )
        .expect("manifest");
        let inherited = crate_license(&dir).expect_err("no literal");
        assert!(
            inherited
                .to_string()
                .contains("declares no literal license"),
            "{inherited}"
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_headers_state_the_license_of_the_package() {
        assert_eq!(
            header("Apache-2.0"),
            "// SPDX-License-Identifier: Apache-2.0\n// Generated by api-bones-sdk-gen; do not edit.\n"
        );
        assert_eq!(
            yaml_header("Apache-2.0"),
            "# SPDX-License-Identifier: Apache-2.0\n# Generated by api-bones-sdk-gen; do not edit.\n"
        );
    }

    #[test]
    fn the_bindings_are_read_in_path_order_with_relative_paths() {
        let dir = scratch("bindings");
        std::fs::create_dir_all(dir.join("b/c")).expect("nested");
        std::fs::write(dir.join("z.kt"), "z").expect("file");
        std::fs::write(dir.join("b/c/y.kt"), "y").expect("file");
        std::fs::write(dir.join("a.kt"), "a").expect("file");
        let files = read_bindings(&dir).expect("read");
        assert_eq!(
            files,
            [
                ("a.kt".to_owned(), "a".to_owned()),
                ("b/c/y.kt".to_owned(), "y".to_owned()),
                ("z.kt".to_owned(), "z".to_owned()),
            ]
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_bindings_directory_that_is_missing_empty_or_not_text_is_refused() {
        let dir = scratch("bindings-refused");
        let empty = read_bindings(&dir).expect_err("empty");
        assert!(empty.to_string().contains("holds no file"), "{empty}");
        let missing = read_bindings(&dir.join("absent")).expect_err("missing");
        assert!(missing.to_string().contains("cannot read"), "{missing}");
        std::fs::write(dir.join("blob.bin"), [0xff, 0xfe]).expect("file");
        let binary = read_bindings(&dir).expect_err("not text");
        assert!(binary.to_string().contains("cannot read"), "{binary}");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }
}

#[cfg(test)]
#[path = "wrapper_common_fixtures.rs"]
mod fixtures;

/// What the tests build contracts from, and the runtime packages they place
/// beside a SPEC.
#[cfg(test)]
pub(crate) mod testkit {
    use std::path::Path;

    pub(crate) use super::fixtures::*;

    pub(crate) const TEST_REGISTRY: &str = "https://registry.example.test/npm/";

    /// Has cargo write the `Cargo.lock` of the fixture at `dir`. A manifest
    /// cargo rejects gets none, and the code under test reports it.
    pub(crate) fn lock(dir: &Path) {
        std::process::Command::new(env!("CARGO"))
            .args(["generate-lockfile", "--offline", "--manifest-path"])
            .arg(dir.join("Cargo.toml"))
            .output()
            .expect("cargo runs");
    }

    /// A runtime package beside the SPEC in `spec_dir`, with `package_json`.
    pub(crate) fn runtime_at(spec_dir: &Path, package_json: &str) {
        let home = spec_dir.join("api-bones-sdk-runtime-ts");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::write(home.join("package.json"), package_json).expect("package.json");
    }

    /// The source of a crate whose clients make, take and own objects: the
    /// `Widgets` client with `widgets_extra` among its exports, and the
    /// `WidgetView` object with `view_extra` among its own.
    pub(crate) fn objects_source(widgets_extra: &str, view_extra: &str) -> String {
        format!(
            r#"
#[client(object)]
pub struct WidgetView {{ inner: u8 }}
#[client(object)]
pub struct Label {{ inner: u8 }}

#[client(surface = "s", proto = generated::t::v1)]
impl Widgets {{
    #[export]
    pub async fn open_view(&self, id: String) -> Result<WidgetView, Error> {{ body() }}
    #[export(sync)]
    pub fn same_widget(&self, a: &WidgetView, b: &WidgetView) -> bool {{ body() }}
{widgets_extra}}}

#[client(object, surface = "s", proto = generated::t::v1)]
impl WidgetView {{
    #[export(sync)]
    pub fn name(&self) -> String {{ body() }}
    #[export(sync)]
    pub fn label(&self) -> Label {{ body() }}
{view_extra}}}

#[client(object, surface = "s", proto = generated::t::v1)]
impl Label {{
    #[export(sync)]
    pub fn text(&self) -> String {{ body() }}
}}
"#
        )
    }

    pub(crate) const RUNTIME_JSON: &str = "{\"name\":\"@brefwiz/api-bones-sdk-runtime\"}";
    pub(crate) const REGISTRY_RUNTIME_JSON: &str = "{\"name\":\"@brefwiz/api-bones-sdk-runtime\",\"publishConfig\":{\"registry\":\"https://registry.example.test/npm/\"}}";
}

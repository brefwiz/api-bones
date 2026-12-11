// SPDX-License-Identifier: MIT
//! The exports of one Layer 2 crate, read from its source.
//!
//! [`Model::from_files`] is the one walk of the annotated items: the macros'
//! expansion tests and the generator both read a crate through it, so a
//! refusal is worded and located once.
//!
//! # The contract the generator reads
//!
//! Every value that crosses the wasm boundary is a message declared in proto:
//!
//! - [`Export::args`] is the message the export's parameters arrive as:
//!   [`Wire::Empty`] when the export has no parameter and no `args = ...`;
//!   otherwise [`Wire::Message`] of the `args = <message path>` override of
//!   `#[export]`, else of `<proto>::<PascalMethod>Args`, where `proto` is the
//!   module path of `#[client(proto = ...)]`. The message's fields are the
//!   parameters, by name. An export with exactly one parameter whose type (a
//!   `&` stripped) ends in the name of that message takes the message whole:
//!   its [`Export::input`] is [`Input::Message`], and mixing the message with
//!   other parameters is refused.
//! - [`Export::ret`] is a [`Return`] whose success value or handle item is a
//!   [`Wire`].
//! - [`Client::options`] is the options message of the impl's `from_host`, the
//!   one parameter after `base_url` and `host`.
//! - A [`Param`] is the Rust name and the type as written (`ty`), and whether
//!   the type is a reference (`by_ref`). The type is not classified: the
//!   expansion names it, so the compiler checks it, and the generator takes
//!   the field types from the proto message.

use std::collections::BTreeSet;

use heck::ToUpperCamelCase;
use quote::ToTokens;
use syn::{
    Attribute, Fields, FnArg, GenericArgument, Ident, ImplItem, Item, ItemEnum, ItemImpl, ItemMod,
    ItemStruct, ItemTrait, Pat, PathArguments, ReturnType, Signature, TraitItem, TraitItemFn, Type,
};

use crate::attrs::{
    ClientArgs, ErrorArgs, ErrorVariantArgs, ExportArgs, ExportAudience, ExportForm, ObjectMarker,
    Placement, Sharing, find, is_host_marker, is_object_marker, tokens,
};
use crate::names::json_name;
use crate::ty::{
    BIN_OUTCOME, Env, HandleKind, ProtoRef, Return, Wire, classify_return, classify_wire,
    handle_kind, last_ident, proto_ref,
};

/// A named parameter of an export and its type as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    /// The Rust name.
    pub name: String,
    /// The type, as the tokens print it (`Option < SystemTime >`).
    pub ty: String,
    /// The type is a reference, so the expansion passes `&field`.
    pub by_ref: bool,
    /// The type is `&T` for a `#[client(object)]` type `T`: the parameter
    /// crosses as a handle, is no field of the arguments message and is
    /// looked up in the object table by the expansion.
    pub object: bool,
    /// The type is `&dyn T` or `Arc<dyn T>` for a `#[client(host)]` trait
    /// `T`: the value the host passes crosses as it is and is no field of the
    /// arguments message. Without `by_ref` the export may retain it.
    pub host: bool,
}

impl Param {
    /// Whether the parameter is a field of the arguments message.
    #[must_use]
    pub fn is_field(&self) -> bool {
        !self.object && !self.host
    }

    /// The name of the trait a host parameter takes, `None` for any other.
    #[must_use]
    pub fn host_name(&self) -> Option<String> {
        let ty: Type = syn::parse_str(&self.ty).ok().filter(|_| self.host)?;
        Env::host_param(&ty)
            .and_then(|path| path.segments.last())
            .map(|segment| segment.ident.to_string())
    }

    /// The key this parameter has in the JSON.
    #[must_use]
    pub fn json_name(&self) -> String {
        json_name(&self.name)
    }
}

/// How an export receives its arguments message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// One parameter per field of the message, bound by name. No parameter at
    /// all is an empty list.
    Fields(Vec<Param>),
    /// The one parameter is the message itself, passed whole.
    Message(Param),
}

impl Input {
    /// The parameters as the Rust signature declares them.
    #[must_use]
    pub fn params(&self) -> &[Param] {
        match self {
            Self::Fields(params) => params,
            Self::Message(param) => std::slice::from_ref(param),
        }
    }
}

/// The kind of an argument of the error JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// `String`.
    String,
    /// `i64`, which crosses as a decimal string.
    Int64,
    /// `f64`.
    Double,
    /// `SystemTime`.
    Timestamp,
}

impl ArgKind {
    /// The `kind` the error JSON states.
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Int64 => "int64",
            Self::Double => "double",
            Self::Timestamp => "timestamp",
        }
    }

    /// The kind a field type states, `None` for a type an error argument
    /// cannot be.
    #[must_use]
    pub fn of(ty: &Type) -> Option<Self> {
        match last_ident(ty)?.as_str() {
            "String" => Some(Self::String),
            "i64" => Some(Self::Int64),
            "f64" => Some(Self::Double),
            "SystemTime" => Some(Self::Timestamp),
            _ => None,
        }
    }
}

/// A named field of an error variant, which becomes one entry of `args`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorField {
    /// The field name, which is the key in `args`.
    pub name: String,
    /// The argument kind.
    pub kind: ArgKind,
}

/// A variant of an `#[error]` enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorVariant {
    /// The variant name.
    pub name: String,
    /// The `code` of the error JSON.
    pub code: String,
    /// The `platform` of the error JSON, an `ErrorCode` name.
    pub platform: String,
    /// The fields, in declaration order.
    pub fields: Vec<ErrorField>,
}

/// An `#[error]` enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorType {
    /// The type name.
    pub name: String,
    /// The `emitter` of the error JSON.
    pub emitter: String,
    /// The variants, in declaration order.
    pub variants: Vec<ErrorVariant>,
}

/// What an export is in the Rust source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A method taking `&self`.
    Method,
    /// A function with no receiver: an associated function of a client impl or
    /// a free function of a client module. `#[export(sync)]`, except a module's
    /// `async fn` that answers a value or an object.
    Function,
    /// An associated or free `const`, exported as a function that takes
    /// nothing. Always `#[export(sync)]`.
    Constant,
}

/// One `#[export]` method, function or constant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// The Rust function name.
    pub method: String,
    /// Whether the export is a method, a receiver-less function or a constant.
    pub shape: Shape,
    /// `#[export(sync)]`.
    pub sync: bool,
    /// `#[export(local)]`: an async export that sends no request; it serves no
    /// endpoint.
    pub local: bool,
    /// The `sdk_surfaces` id: the method's own, else its client's.
    pub surface: String,
    /// The parameters after `&self` (every parameter of a function), as fields
    /// of the arguments message or as that message whole.
    pub input: Input,
    /// The message the parameters arrive as; see the module docs.
    pub args: Wire,
    /// The classified return type.
    pub ret: Return,
    /// The Cargo feature of the export's `#[cfg(feature = "...")]`. A gated
    /// export is no part of a published package.
    pub gate: Option<String>,
    /// `#[export(js_name = "...")]`, which only the TypeScript package takes.
    pub js_name: Option<String>,
}

/// Why an export has no native binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiUnsupported {
    /// Its parameter is a host interface, which only a browser host implements.
    HostInterface,
    /// It is an `async fn` with no receiver, which has no native binding.
    AsyncFunction,
    /// It returns an `Option`, which only the TypeScript wrapper renders.
    OptionalReturn,
}

impl Export {
    /// The name of the export in TypeScript.
    #[must_use]
    pub fn typescript_name(&self) -> String {
        self.js_name
            .clone()
            .unwrap_or_else(|| crate::names::typescript_name(&self.method))
    }

    /// The features of which one compiles the export's glue. A gated export
    /// has no feature of its own, so its glue goes by its client's.
    #[must_use]
    pub fn glue_features(&self, client_surface: &str) -> Vec<String> {
        if self.gate.is_some() {
            crate::names::gate_features(client_surface, "")[..2].to_vec()
        } else {
            crate::names::gate_features(&self.surface, &self.method).to_vec()
        }
    }

    /// Why the export has no native binding, `None` when it has one.
    #[must_use]
    pub fn ffi_unsupported(&self) -> Option<FfiUnsupported> {
        if self.input.params().iter().any(|param| param.host) {
            Some(FfiUnsupported::HostInterface)
        } else if self.shape == Shape::Function && !self.sync {
            Some(FfiUnsupported::AsyncFunction)
        } else if matches!(self.ret, Return::Optional(_)) {
            Some(FfiUnsupported::OptionalReturn)
        } else {
            None
        }
    }
}

/// What a host interface method returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAnswer {
    /// `bool`: a host that cannot answer reads as `false`.
    Bool,
    /// `Result<bool, HostUnavailable>`: a host that cannot answer refuses.
    Fallible,
    /// `HostBytes<'_>`: bytes, which may come later, or that the host cannot
    /// answer.
    Bytes,
    /// `HostMessage<'_, M>`: the generated message `M`, which may come later,
    /// or that the host cannot answer.
    Message(ProtoRef),
}

/// A method of a `#[client(host)]` trait: a plain `fn` answering a boolean,
/// bytes, a message or that it cannot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMethod {
    /// The Rust name.
    pub name: String,
    /// The message whose fields the parameters are.
    pub args: ProtoRef,
    /// The parameters after `&self`, each a field of `args`.
    pub params: Vec<Param>,
    /// What the method returns.
    pub answer: HostAnswer,
}

/// A `#[client(host)]` trait: an interface the host implements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInterface {
    /// The trait name.
    pub name: String,
    /// The methods, in declaration order.
    pub methods: Vec<HostMethod>,
    /// The trait declares `MaybeSend + MaybeSync`, so an export may take it
    /// as `Arc<dyn T>` and retain it.
    pub retainable: bool,
}

/// An `impl` or an inline `mod` that carries `#[client]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// The type the impl is for, or the name of the module.
    pub ty: String,
    /// The client is a `mod`: it holds only receiver-less exports, has no
    /// instance, no constructor and no options.
    pub module: bool,
    /// The default surface of its exports.
    pub surface: String,
    /// The Rust module path of the impl's `<Method>Args` messages, from
    /// `#[client(proto = ...)]`.
    pub proto: Option<String>,
    /// The impl is of a `#[client(object)]` type: no instance constructor, no
    /// options; its class wraps an object an export of a client made.
    pub object: bool,
    /// The exports, in declaration order.
    pub exports: Vec<Export>,
    /// The options message of the impl's own `from_host`, the one parameter
    /// after `base_url` and `host`; `None` when the impl has no `from_host` or
    /// it takes no options.
    pub options: Option<ProtoRef>,
}

/// Everything a Layer 2 crate annotates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Model {
    /// The `#[error]` enums.
    pub errors: Vec<ErrorType>,
    /// The `#[client]` impls and modules.
    pub clients: Vec<Client>,
    /// The names of the `#[client(object)]` types, in source order.
    pub objects: Vec<String>,
    /// The names of the `#[client(object, credential)]` types, in source
    /// order; each is also in `objects`.
    pub credential_objects: Vec<String>,
    /// The `#[client(host)]` traits, in source order.
    pub hosts: Vec<HostInterface>,
    /// The `#[export(opens = ..)]` functions, in source order.
    pub openers: Vec<Opener>,
    /// The `#[export(bin = "...")]` functions, in source order.
    pub bins: Vec<Bin>,
    /// The `#[export] pub static` objects, in source order.
    pub statics: Vec<StaticObject>,
    /// The names of the `#[client(.., root)]` modules.
    pub roots: Vec<String>,
    /// The `pub` fields of the `#[client(object)]` types, in source order.
    pub object_fields: Vec<ObjectField>,
    /// Each export that ends in a `CallEnv` parameter, as its client's name
    /// and its method. The package passes its own env, so the parameter is not
    /// among the export's.
    pub env_exports: Vec<(String, String)>,
    /// The names of the `#[client(.., shared)]` instance clients, in source
    /// order.
    pub shared: Vec<String>,
    /// The `#[export(sync, constructor, ffi = false)]` functions, in source
    /// order. A constructor is no [`Export`]: it is not among the exports of its
    /// client.
    pub constructors: Vec<Constructor>,
}

/// A client opened over another client of the crate:
/// `#[export(sync, constructor, ffi = false)] pub fn <method>(arg: &<arg>) -> Self`
/// in the instance impl of `target`. `arg` is a `#[client(.., shared)]` client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constructor {
    /// The type the impl is for: the client that is opened.
    pub target: String,
    /// The Rust function name.
    pub method: String,
    /// The `shared` client the function takes by reference.
    pub arg: String,
    /// The `sdk_surfaces` id: the function's own, else its client's.
    pub surface: String,
}

impl Constructor {
    /// The features of which one compiles the constructor's glue, in the order
    /// `sdk-all`, `sdk-<surface>`, `sdk-m-<method>`.
    #[must_use]
    pub fn glue_features(&self) -> [String; 3] {
        crate::names::gate_features(&self.surface, &self.method)
    }

    /// The name of the constructor in TypeScript.
    #[must_use]
    pub fn typescript_name(&self) -> String {
        crate::names::typescript_name(&self.method)
    }
}

/// A `pub` field of an object type that holds another object, which the
/// package reads as a property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectField {
    /// The name of the object type that has the field.
    pub ty: String,
    /// The Rust field name.
    pub name: String,
    /// The name of the object type the field holds.
    pub of: String,
}

/// The `pub` fields of a `#[client(object)]` struct; the macro and the
/// generator share this parse.
///
/// # Errors
///
/// A `pub` field without a name or whose type is not a bare name.
pub fn object_fields(item: &ItemStruct) -> syn::Result<Vec<ObjectField>> {
    let mut fields = Vec::new();
    for field in &item.fields {
        if !matches!(field.vis, syn::Visibility::Public(_)) {
            continue;
        }
        let of = match &field.ty {
            Type::Path(path) if path.qself.is_none() => path.path.get_ident(),
            _ => None,
        };
        let (Some(name), Some(of)) = (&field.ident, of) else {
            return Err(syn::Error::new_spanned(
                field,
                "a `pub` field of a `#[client(object)]` type is named and holds a \
                 `#[client(object)]` type by its bare name",
            ));
        };
        fields.push(ObjectField {
            ty: item.ident.to_string(),
            name: name.to_string(),
            of: of.to_string(),
        });
    }
    Ok(fields)
}

/// A `pub` field and the object it holds both have a class: a
/// `#[client(object)]` type with a `#[client(object)]` impl.
fn classed_fields(model: &Model) -> syn::Result<()> {
    let classed = |name: &str| {
        model.is_object(name)
            && model
                .clients
                .iter()
                .any(|client| client.object && client.ty == name)
    };
    for field in &model.object_fields {
        if !classed(&field.ty) || !classed(&field.of) {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!(
                    "the `pub` field `{}` of `{}`: both it and `{}` are `#[client(object)]` types \
                     with a `#[client(object)]` impl",
                    field.name, field.ty, field.of
                ),
            ));
        }
    }
    Ok(())
}

/// An object the crate declares once, which the package exports by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticObject {
    /// The Rust name of the static.
    pub name: String,
    /// The name of its `#[client(object)]` type.
    pub ty: String,
}

/// A module function the TypeScript package also runs as an npm bin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bin {
    /// The name of the client module.
    pub client: String,
    /// The Rust function name.
    pub method: String,
    /// The npm bin name.
    pub name: String,
}

/// A module function that answers a credential object on which the generated
/// wrapper opens a peer SDK's entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opener {
    /// The name of the client module.
    pub client: String,
    /// The Rust function name.
    pub method: String,
    /// The Rust crate identifier of the peer SDK.
    pub peer_crate: String,
}

impl Model {
    /// Whether `name` is a `#[client(object, credential)]` type.
    #[must_use]
    pub fn is_credential_object(&self, name: &str) -> bool {
        self.credential_objects.iter().any(|object| object == name)
    }

    /// Whether the function `method` of the client module `client` backs an
    /// npm bin. Such a function is no export of its package: only the bin's
    /// script calls it.
    #[must_use]
    pub fn is_bin(&self, client: &str, method: &str) -> bool {
        self.bins
            .iter()
            .any(|bin| bin.client == client && bin.method == method)
    }

    /// Whether `name` is a `#[client(.., shared)]` client.
    #[must_use]
    pub fn is_shared(&self, name: &str) -> bool {
        self.shared.iter().any(|shared| shared == name)
    }

    /// The constructors of the client `target`, in source order.
    pub fn constructors_of<'a>(
        &'a self,
        target: &'a str,
    ) -> impl Iterator<Item = &'a Constructor> + 'a {
        self.constructors
            .iter()
            .filter(move |constructor| constructor.target == target)
    }

    /// Whether `name` is a `#[client(object)]` type.
    #[must_use]
    pub fn is_object(&self, name: &str) -> bool {
        self.objects.iter().any(|object| object == name)
    }

    /// Reads one source text.
    ///
    /// # Errors
    ///
    /// A [`syn::Error`] for a parse failure or any refusal of
    /// [`Model::from_files`].
    pub fn from_source(text: &str) -> syn::Result<Self> {
        let file: syn::File = syn::parse_str(text)?;
        Self::from_files([&file])
    }

    /// Reads the annotated items of every file, descending into inline
    /// modules.
    ///
    /// # Errors
    ///
    /// A [`syn::Error`] for the first item that breaks a rule: a type outside
    /// the allowed set, a missing or misplaced argument, parameters with no
    /// message to arrive as, an export outside a `#[client]` impl, an async
    /// mismatch, or a receiver other than `&self`.
    pub fn from_files<'a>(files: impl IntoIterator<Item = &'a syn::File>) -> syn::Result<Self> {
        Self::read_files(files, false)
    }

    /// Reads the annotated items as [`Model::from_files`] does, but accepts a
    /// bare type name that is no scalar or error for an object type: a macro
    /// sees one item and cannot tell, and its expansion asserts the
    /// `ObjectType` bound instead.
    ///
    /// # Errors
    ///
    /// As [`Model::from_files`].
    pub fn from_files_deferred<'a>(
        files: impl IntoIterator<Item = &'a syn::File>,
    ) -> syn::Result<Self> {
        Self::read_files(files, true)
    }

    fn read_files<'a>(
        files: impl IntoIterator<Item = &'a syn::File>,
        deferred_objects: bool,
    ) -> syn::Result<Self> {
        let mut items = Vec::new();
        for file in files {
            flatten(&file.items, &mut items);
        }
        let env = Env::strict(declared(&items));
        let env = if deferred_objects {
            env
        } else {
            env.with_objects(objects(&items)?)
        };
        let mut model = Self::default();
        for item in &items {
            if let Item::Trait(item) = item
                && let Some(attr) = find(&item.attrs, "client")
            {
                model.hosts.push(host_interface(item, attr)?);
            }
        }
        for item in &items {
            if let Item::Mod(module) = item
                && find(&module.attrs, "client").is_some()
            {
                model.openers.extend(openers(module)?);
                model.bins.extend(bins(module)?);
            }
        }
        for item in items {
            match item {
                Item::Struct(item) => {
                    if let Some(attr) = find(&item.attrs, "client") {
                        let marker = object_type(item, attr)?;
                        model.objects.push(item.ident.to_string());
                        model.object_fields.extend(object_fields(item)?);
                        if marker.credential {
                            model.credential_objects.push(item.ident.to_string());
                        }
                    }
                }
                Item::Enum(item) => {
                    if let Some(attr) = find(&item.attrs, "error") {
                        model.errors.push(error_type(item, attr)?);
                    }
                }
                Item::Impl(item) => {
                    if let Some((client, shared, constructors)) = client(item, &env)? {
                        if shared {
                            model.shared.push(client.ty.clone());
                        }
                        model.constructors.extend(constructors);
                        let signatures = item.items.iter().filter_map(|member| match member {
                            syn::ImplItem::Fn(function) => Some(&function.sig),
                            _ => None,
                        });
                        model.env_exports.extend(env_exports(&client, signatures));
                        model.clients.push(client);
                    }
                }
                Item::Mod(item) if find(&item.attrs, "client").is_some() => {
                    let client = module_client(item, &env)?;
                    let items = item.content.iter().flat_map(|(_, items)| items);
                    let signatures = items.filter_map(|member| match member {
                        Item::Fn(function) => Some(&function.sig),
                        _ => None,
                    });
                    model.env_exports.extend(env_exports(&client, signatures));
                    model.clients.push(client);
                    if root_args(&item.attrs)? {
                        model.roots.push(item.ident.to_string());
                    }
                }
                Item::Static(item) => {
                    if let Some(attr) = find(&item.attrs, "export") {
                        model.statics.push(static_object(item, attr)?);
                    }
                }
                Item::Fn(item) if find(&item.attrs, "export").is_some() => {
                    return Err(outside(item.sig.ident.span()));
                }
                _ => {}
            }
        }
        if !deferred_objects {
            declared_hosts(&model)?;
            opened_credentials(&model)?;
            runnable_bins(&model)?;
            held_statics(&model)?;
            classed_fields(&model)?;
            rooted_entry(&model)?;
            constructed(&model)?;
        }
        Ok(model)
    }
}

/// Refuses a host parameter whose `T` no `#[client(host)]` trait declares, and
/// an `Arc<dyn T>` of a `T` that is not retainable.
fn declared_hosts(model: &Model) -> syn::Result<()> {
    for export in model.clients.iter().flat_map(|client| &client.exports) {
        for param in export.input.params().iter().filter(|param| param.host) {
            let name = param.host_name().unwrap_or_default();
            let refused = |why: String| {
                syn::Error::new(
                    proc_macro2::Span::call_site(),
                    format!("export `{}`: {why}", export.method),
                )
            };
            let spelled = if param.by_ref {
                format!("`&dyn {name}`")
            } else {
                format!("`Arc<dyn {name}>`")
            };
            let Some(host) = model.hosts.iter().find(|host| host.name == name) else {
                return Err(refused(format!(
                    "{spelled} needs `{name}` to be a `#[client(host)]` trait"
                )));
            };
            if !param.by_ref && !host.retainable {
                return Err(refused(format!(
                    "{spelled}: a retained host interface declares `MaybeSend + MaybeSync`"
                )));
            }
        }
    }
    Ok(())
}

/// A `#[client(host)]` trait: methods alone, each `#[export(sync)]`, taking
/// `&self` and fields of its arguments message, and returning `bool`,
/// `Result<bool, HostUnavailable>`, `HostBytes<'_>` or
/// `HostMessage<'_, M>`. Its only supertraits
/// are `MaybeSend + MaybeSync`, both or neither.
///
/// # Errors
///
/// A [`syn::Error`] naming the first rule the trait breaks.
pub fn host_interface(item: &ItemTrait, attr: &Attribute) -> syn::Result<HostInterface> {
    let marker = is_host_marker(attr)?;
    if !item.generics.params.is_empty() || item.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &item.ident,
            "a host interface has no generics",
        ));
    }
    let retainable = retainable(item)?;
    let methods = item
        .items
        .iter()
        .map(|member| match member {
            TraitItem::Fn(method) => host_method(method, &marker),
            other => Err(syn::Error::new_spanned(
                other,
                "a host interface holds methods only",
            )),
        })
        .collect::<syn::Result<_>>()?;
    Ok(HostInterface {
        name: item.ident.to_string(),
        methods,
        retainable,
    })
}

/// Whether the host interface declares `MaybeSend + MaybeSync`.
fn retainable(item: &ItemTrait) -> syn::Result<bool> {
    let mut names: Vec<String> = item
        .supertraits
        .iter()
        .map(|bound| match bound {
            syn::TypeParamBound::Trait(bound)
                if matches!(bound.modifier, syn::TraitBoundModifier::None)
                    && bound.lifetimes.is_none() =>
            {
                bound
                    .path
                    .segments
                    .last()
                    .filter(|last| last.arguments.is_none())
                    .map(|last| last.ident.to_string())
                    .unwrap_or_default()
            }
            _ => String::new(),
        })
        .collect();
    names.sort();
    let both = names == ["MaybeSend", "MaybeSync"];
    if (!names.is_empty() && !both) || item.unsafety.is_some() || item.auto_token.is_some() {
        return Err(syn::Error::new_spanned(
            &item.ident,
            "a host interface is a plain trait with no supertrait but `MaybeSend + MaybeSync`, \
             both or neither: a browser value is neither `Send` nor `Sync`",
        ));
    }
    Ok(both)
}

fn host_answer(output: &ReturnType) -> Option<HostAnswer> {
    let ReturnType::Type(_, ty) = output else {
        return None;
    };
    if is_bool(ty) {
        return Some(HostAnswer::Bool);
    }
    let Type::Path(path) = &**ty else {
        return None;
    };
    let result = path.path.segments.last()?;
    let PathArguments::AngleBracketed(generics) = &result.arguments else {
        return None;
    };
    if result.ident == "HostBytes" {
        return (generics.args.len() == 1
            && matches!(generics.args.first(), Some(GenericArgument::Lifetime(_))))
        .then_some(HostAnswer::Bytes);
    }
    if result.ident == "HostMessage" {
        let mut generics = generics.args.iter();
        let (Some(GenericArgument::Lifetime(_)), Some(GenericArgument::Type(message)), None) =
            (generics.next(), generics.next(), generics.next())
        else {
            return None;
        };
        return match classify_wire(message, "host answer") {
            Ok(Wire::Message(message)) => Some(HostAnswer::Message(message)),
            _ => None,
        };
    }
    let mut generics = generics.args.iter();
    let (Some(GenericArgument::Type(ok)), Some(GenericArgument::Type(Type::Path(error))), None) =
        (generics.next(), generics.next(), generics.next())
    else {
        return None;
    };
    let error = error.path.segments.last()?;
    (result.ident == "Result"
        && is_bool(ok)
        && error.ident == "HostUnavailable"
        && error.arguments.is_none())
    .then_some(HostAnswer::Fallible)
}

fn is_bool(ty: &Type) -> bool {
    ty.to_token_stream().to_string() == "bool"
}

fn host_method(method: &TraitItemFn, marker: &ClientArgs) -> syn::Result<HostMethod> {
    let sig = &method.sig;
    let refused = |why: &str| {
        syn::Error::new_spanned(sig, format!("host interface method `{}`: {why}", sig.ident))
    };
    let Some(attr) = find(&method.attrs, "export") else {
        return Err(refused(
            "every method of a host interface is `#[export(sync)]`",
        ));
    };
    let args = ExportArgs::parse(tokens(attr)?)?;
    if sig.asyncness.is_some() || !args.sync {
        return Err(refused(
            "a host interface method is synchronous: write `#[export(sync)]` on a plain `fn`",
        ));
    }
    if args.js_name.is_some() {
        return Err(refused("a host interface method takes no `js_name`"));
    }
    if args.audience == ExportAudience::TestOnly {
        return Err(refused("a host interface method is not `test_only`"));
    }
    if args.surface.is_some() {
        return Err(refused("a host interface has no surface"));
    }
    if method.default.is_some() {
        return Err(refused(
            "a host interface method has no default body: the host implements it",
        ));
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err(refused("a host interface method has no generics"));
    }
    if !sig.receiver().is_some_and(|receiver| {
        receiver.reference.is_some()
            && receiver.mutability.is_none()
            && receiver.colon_token.is_none()
    }) {
        return Err(refused("a host interface method takes `&self`"));
    }
    let Some(answer) = host_answer(&sig.output) else {
        return Err(refused(
            "a host interface method returns `bool`, `Result<bool, HostUnavailable>`, \
             `HostBytes<'_>` or `HostMessage<'_, M>` of a generated message",
        ));
    };
    let mut params = Vec::new();
    for input in &sig.inputs {
        let FnArg::Typed(typed) = input else {
            continue;
        };
        let name = plain_name(&typed.pat)?;
        let ty = typed.ty.to_token_stream().to_string();
        if HostArg::of(&ty).is_none() {
            return Err(refused(&format!(
                "parameter `{name}` is `&str`, `String`, `i64`, `bool`, `&[u8]` or `Vec<u8>`"
            )));
        }
        params.push(Param {
            name,
            ty,
            by_ref: matches!(*typed.ty, Type::Reference(_)),
            object: false,
            host: false,
        });
    }
    if matches!(answer, HostAnswer::Bytes | HostAnswer::Message(_))
        && params.iter().any(|param| param.name == "signal")
    {
        return Err(refused(
            "a method answering `HostBytes` or `HostMessage` takes no parameter named `signal`: the SDK passes \
             its host one",
        ));
    }
    let name = sig.ident.to_string();
    let Wire::Message(message) = args_message(&sig.ident, &name, &args, marker, true)? else {
        return Err(refused("its parameters arrive as the fields of a message"));
    };
    Ok(HostMethod {
        name,
        args: message,
        params,
        answer,
    })
}

/// The proto field kind a parameter of a host interface method is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostArg {
    /// `&str` or `String`: a `string` field.
    String,
    /// `i64`: an `int64` field.
    Int64,
    /// `bool`: a `bool` field.
    Bool,
    /// `&[u8]` or `Vec<u8>`: a `bytes` field.
    Bytes,
}

impl HostArg {
    /// The kind of a type as the tokens print it, `None` for a type a host
    /// interface method cannot take.
    #[must_use]
    pub fn of(ty: &str) -> Option<Self> {
        match ty.replace(' ', "").as_str() {
            "&str" | "String" => Some(Self::String),
            "i64" => Some(Self::Int64),
            "bool" => Some(Self::Bool),
            "&[u8]" | "Vec<u8>" => Some(Self::Bytes),
            _ => None,
        }
    }
}

/// The items of a file and of its inline modules, in source order. A module
/// that carries `#[client]` is one item: its functions are its exports.
fn flatten<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
    for item in items {
        out.push(item);
        if let Item::Mod(ItemMod {
            attrs,
            content: Some((_, inner)),
            ..
        }) = item
            && find(attrs, "client").is_none()
        {
            flatten(inner, out);
        }
    }
}

/// The names of the error types.
fn declared(items: &[&Item]) -> BTreeSet<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Enum(item) if find(&item.attrs, "error").is_some() => {
                Some(item.ident.to_string())
            }
            _ => None,
        })
        .collect()
}

/// The names of the `#[client(object)]` structs.
fn objects(items: &[&Item]) -> syn::Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for item in items {
        if let Item::Struct(item) = item
            && let Some(attr) = find(&item.attrs, "client")
        {
            object_type(item, attr)?;
            names.insert(item.ident.to_string());
        }
    }
    Ok(names)
}

/// A `#[client(object)]` struct: no generics, no `proto`, no `from_host`.
fn object_type(item: &ItemStruct, attr: &Attribute) -> syn::Result<ObjectMarker> {
    let marker = is_object_marker(attr)?;
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "a `#[client(object)]` type has no generics",
        ));
    }
    Ok(marker)
}

fn outside(span: proc_macro2::Span) -> syn::Error {
    syn::Error::new(
        span,
        "`#[export]` belongs on a method of an impl that carries `#[client]`",
    )
}

fn error_type(item: &ItemEnum, attr: &Attribute) -> syn::Result<ErrorType> {
    let args = ErrorArgs::parse(tokens(attr)?)?;
    let mut variants = Vec::new();
    for variant in &item.variants {
        let attr = find(&variant.attrs, "error").ok_or_else(|| {
            syn::Error::new_spanned(
                variant,
                "an `#[error]` variant needs `#[error(code = \"...\", platform = \"...\")]`",
            )
        })?;
        let args = ErrorVariantArgs::parse(tokens(attr)?)?;
        let fields = match &variant.fields {
            Fields::Unit => Vec::new(),
            Fields::Named(named) => named
                .named
                .iter()
                .map(error_field)
                .collect::<syn::Result<_>>()?,
            Fields::Unnamed(_) => {
                return Err(syn::Error::new_spanned(
                    variant,
                    "an `#[error]` variant names its fields: they become `args` by name",
                ));
            }
        };
        variants.push(ErrorVariant {
            name: variant.ident.to_string(),
            code: args.code,
            platform: args.platform,
            fields,
        });
    }
    Ok(ErrorType {
        name: item.ident.to_string(),
        emitter: args.emitter,
        variants,
    })
}

fn error_field(field: &syn::Field) -> syn::Result<ErrorField> {
    let name = field
        .ident
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    let kind = ArgKind::of(&field.ty).ok_or_else(|| {
        syn::Error::new_spanned(
            &field.ty,
            format!("field `{name}`: an error argument is a String, i64, f64 or SystemTime"),
        )
    })?;
    Ok(ErrorField { name, kind })
}

/// What `#[export]` sits on, in an impl or a module: the signature, the
/// attribute, and for a constant its type.
struct Member<'a> {
    sig: Signature,
    attr: &'a Attribute,
    attrs: &'a [Attribute],
    constant: Option<&'a Type>,
}

impl<'a> Member<'a> {
    fn function(sig: &Signature, attr: &'a Attribute, attrs: &'a [Attribute]) -> Self {
        Self {
            sig: sig.clone(),
            attr,
            attrs,
            constant: None,
        }
    }

    /// A constant has no parameter, so its signature is `fn NAME() -> T`.
    fn constant(ident: &Ident, ty: &'a Type, attr: &'a Attribute, attrs: &'a [Attribute]) -> Self {
        let function: syn::ItemFn = syn::parse_quote!(
            fn f() {}
        );
        let mut sig = function.sig;
        sig.ident = ident.clone();
        sig.output = syn::ReturnType::Type(syn::token::RArrow::default(), Box::new(ty.clone()));
        Self {
            sig,
            attr,
            attrs,
            constant: Some(ty),
        }
    }
}

fn exported(item: &ImplItem) -> Option<Member<'_>> {
    match item {
        ImplItem::Fn(function) => find(&function.attrs, "export")
            .map(|attr| Member::function(&function.sig, attr, &function.attrs)),
        ImplItem::Const(constant) => find(&constant.attrs, "export")
            .map(|attr| Member::constant(&constant.ident, &constant.ty, attr, &constant.attrs)),
        _ => None,
    }
}

fn module_exported(item: &Item) -> Option<Member<'_>> {
    match item {
        Item::Fn(function) => find(&function.attrs, "export")
            .map(|attr| Member::function(&function.sig, attr, &function.attrs)),
        Item::Const(constant) => find(&constant.attrs, "export")
            .map(|attr| Member::constant(&constant.ident, &constant.ty, attr, &constant.attrs)),
        _ => None,
    }
}

/// A `#[client]` module: free functions and constants, no instance.
fn module_client(item: &ItemMod, env: &Env) -> syn::Result<Client> {
    let attr = find(&item.attrs, "client").expect("the caller found it");
    let args = ClientArgs::parse(tokens(attr)?)?;
    not_a_host(&args, &item.ident)?;
    let Some((_, inner)) = &item.content else {
        return Err(syn::Error::new_spanned(
            &item.ident,
            "`#[client]` goes on a module with its items inline",
        ));
    };
    if let Some(held) = inner.iter().find_map(|item| match item {
        Item::Static(held) if find(&held.attrs, "export").is_some() => Some(held),
        _ => None,
    }) {
        return Err(syn::Error::new_spanned(
            &held.ident,
            "an `#[export] static` goes outside a `#[client]` module",
        ));
    }
    let mut exports = Vec::new();
    for member in inner.iter().filter_map(module_exported) {
        exports.push(export(&member, &args, env, true)?);
    }
    refuse_gated_block(&item.attrs, &exports)?;
    // A bin's function is no member of the entry's result.
    let bins = bins(item)?;
    if args.placement == Placement::Entry
        && let Some(export) = exports
            .iter()
            .find(|export| !export.sync && !bins.iter().any(|bin| bin.method == export.method))
    {
        return Err(syn::Error::new_spanned(
            &item.ident,
            format!(
                "`root`: `{}` is async, and a member of the entry's result is `sync`",
                export.method
            ),
        ));
    }
    Ok(Client {
        ty: item.ident.to_string(),
        module: true,
        surface: args.surface,
        proto: args.proto,
        object: false,
        exports,
        options: None,
    })
}

type ClientRead = (Client, bool, Vec<Constructor>);

fn client(item: &ItemImpl, env: &Env) -> syn::Result<Option<ClientRead>> {
    let Some(attr) = find(&item.attrs, "client") else {
        return match item.items.iter().find_map(exported) {
            Some(member) => Err(outside(member.sig.ident.span())),
            None => Ok(None),
        };
    };
    let args = ClientArgs::parse(tokens(attr)?)?;
    if item.trait_.is_some() || !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "`#[client]` goes on an inherent, non-generic impl",
        ));
    }
    let ty = last_ident(&item.self_ty).ok_or_else(|| {
        syn::Error::new_spanned(
            &item.self_ty,
            "`#[client]` goes on an impl of a plain type name",
        )
    })?;
    not_a_host(&args, &item.self_ty)?;
    if args.placement == Placement::Entry {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "`root` goes on a `#[client]` module",
        ));
    }
    if args.object && env.knows_objects() && !env.declares_object(&ty) {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "`object` marks the impl of a `#[client(object)]` type, and this type has no such marker",
        ));
    }
    if env.declares_object(&ty) && !args.object {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "the impl of a `#[client(object)]` type says `object` in its `#[client(...)]`",
        ));
    }
    if args.object
        && item
            .items
            .iter()
            .any(|member| matches!(member, ImplItem::Fn(f) if f.sig.ident == "from_host"))
    {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "an object type has no `from_host`: only an export of a client or of another object makes one",
        ));
    }
    let mut exports = Vec::new();
    let mut constructors = Vec::new();
    for member in item.items.iter().filter_map(exported) {
        let export_args = ExportArgs::parse(tokens(member.attr)?)?;
        if export_args.form == ExportForm::Constructor && !args.object && member.constant.is_none()
        {
            constructors.push(constructor(&member.sig, &export_args, &ty, &args.surface)?);
            continue;
        }
        exports.push(if args.object {
            object_export(member, &ty, &args, env)?
        } else {
            export(&member, &args, env, false)?
        });
    }
    refuse_gated_block(&item.attrs, &exports)?;
    let options = options(item)?;
    Ok(Some((
        Client {
            ty,
            module: false,
            surface: args.surface,
            proto: args.proto,
            object: args.object,
            exports,
            options,
        },
        args.sharing == Sharing::Shared,
        constructors,
    )))
}

/// Reads one `#[export(sync, constructor, ffi = false)]` function of the
/// instance impl of `ty`, whose client surface is `surface`. The macro and the
/// generator share this parse.
///
/// # Errors
///
/// A receiver, `async`, generics, any parameter other than exactly one `&T`
/// of a bare type name, or a return other than `Self`.
pub fn constructor(
    sig: &Signature,
    args: &ExportArgs,
    ty: &str,
    surface: &str,
) -> syn::Result<Constructor> {
    let method = sig.ident.to_string();
    let refuse = |at: &dyn ToTokens, reason: &str| {
        Err(syn::Error::new_spanned(
            at.to_token_stream(),
            format!("constructor `{method}`: {reason}"),
        ))
    };
    if sig.receiver().is_some() {
        return refuse(
            sig,
            "a constructor has no receiver: it is an associated function",
        );
    }
    if sig.asyncness.is_some() {
        return refuse(sig, "a constructor is not `async`");
    }
    if !sig.generics.params.is_empty() {
        return refuse(&sig.generics, "a constructor has no generics");
    }
    let mut inputs = sig.inputs.iter();
    let arg = match (inputs.next(), inputs.next()) {
        (Some(FnArg::Typed(typed)), None) => match &*typed.ty {
            Type::Reference(reference)
                if reference.mutability.is_none()
                    && !matches!(*reference.elem, Type::Reference(_)) =>
            {
                last_ident(&reference.elem).filter(|name| name.as_str() != "Self")
            }
            _ => None,
        },
        _ => None,
    };
    let Some(arg) = arg else {
        return refuse(
            &sig.inputs,
            "a constructor takes exactly one parameter, `&T` of a client type",
        );
    };
    let returns_self = matches!(
        &sig.output,
        ReturnType::Type(_, output) if matches!(&**output, Type::Path(path)
            if path.qself.is_none() && path.path.is_ident("Self"))
    );
    if !returns_self {
        return refuse(&sig.output, "a constructor returns `Self`");
    }
    Ok(Constructor {
        target: ty.to_owned(),
        method,
        arg,
        surface: args.surface.clone().unwrap_or_else(|| surface.to_owned()),
    })
}

/// A constructor opens a client over a `shared` instance client of the crate
/// other than itself, every `shared` client is taken by a constructor, and the
/// TypeScript static a constructor becomes is a free name of its class.
fn constructed(model: &Model) -> syn::Result<()> {
    let refuse = |reason: String| Err(syn::Error::new(proc_macro2::Span::call_site(), reason));
    let instance = |name: &str| {
        model
            .clients
            .iter()
            .any(|client| client.ty == name && !client.module && !client.object)
    };
    for constructor in &model.constructors {
        let Constructor {
            target,
            method,
            arg,
            ..
        } = constructor;
        if target == arg {
            return refuse(format!(
                "constructor `{method}` of `{target}` takes `&{arg}`: a client is not opened over itself"
            ));
        }
        if !model.is_shared(arg) || !instance(arg) {
            return refuse(format!(
                "constructor `{method}` of `{target}` takes `&{arg}`, which is not a \
                 `#[client(.., shared)]` instance client of the crate"
            ));
        }
        let name = constructor.typescript_name();
        let taken = name == "open"
            || model.clients.iter().any(|client| {
                client.ty == *target
                    && client.exports.iter().any(|export| {
                        export.shape != Shape::Method && export.typescript_name() == name
                    })
            })
            || model
                .constructors
                .iter()
                .filter(|other| other.target == *target && other.method != *method)
                .any(|other| other.typescript_name() == name);
        if taken {
            return refuse(format!(
                "constructor `{method}` of `{target}` becomes the TypeScript static `{name}`, \
                 which `{target}` already has"
            ));
        }
    }
    if let Some(unused) = model
        .shared
        .iter()
        .find(|shared| !model.constructors.iter().any(|c| c.arg == **shared))
    {
        return refuse(format!(
            "`{unused}` is `shared` and no `#[export(constructor)]` takes it: drop `shared`"
        ));
    }
    Ok(())
}

/// An export of an object type's impl. `Self` in its return type is the type,
/// and a function with no receiver is a static of the class that returns it.
fn object_export(
    mut member: Member<'_>,
    ty: &str,
    args: &ClientArgs,
    env: &Env,
) -> syn::Result<Export> {
    if let ReturnType::Type(_, output) = &mut member.sig.output {
        **output = syn::parse2(naming_self(output.to_token_stream(), ty))?;
    }
    let read = export(&member, args, env, false)?;
    let makes_itself = matches!(&read.ret, Return::Object { name, .. } if name == ty);
    if read.shape != Shape::Method && !(read.shape == Shape::Function && makes_itself) {
        return Err(syn::Error::new_spanned(
            &member.sig.ident,
            "a static of an object type is an `#[export(sync)]` function that returns `Self` or \
             `Result<Self, E>`",
        ));
    }
    Ok(read)
}

/// `tokens` with each `Self` spelled as `ty`.
fn naming_self(tokens: proc_macro2::TokenStream, ty: &str) -> proc_macro2::TokenStream {
    use proc_macro2::{Group, TokenTree};
    tokens
        .into_iter()
        .map(|tree| match tree {
            TokenTree::Ident(ident) if ident == "Self" => {
                TokenTree::Ident(Ident::new(ty, ident.span()))
            }
            TokenTree::Group(group) => {
                let mut named = Group::new(group.delimiter(), naming_self(group.stream(), ty));
                named.set_span(group.span());
                TokenTree::Group(named)
            }
            other => other,
        })
        .collect()
}

fn not_a_host(args: &ClientArgs, at: &impl ToTokens) -> syn::Result<()> {
    if args.host {
        return Err(syn::Error::new_spanned(
            at,
            "`host` marks a trait: an impl or a module is no host interface",
        ));
    }
    Ok(())
}

/// The options message of the impl's `from_host`.
///
/// The constructor is detected, not required: an impl without one has no
/// options. The options are at most one parameter after `base_url` and `host`,
/// the options message of the client, which crosses as the protobuf bytes of
/// that message; a host that sets none sends the empty message.
fn options(item: &ItemImpl) -> syn::Result<Option<ProtoRef>> {
    let Some(function) = item.items.iter().find_map(|member| match member {
        ImplItem::Fn(function) if function.sig.ident == "from_host" => Some(function),
        _ => None,
    }) else {
        return Ok(None);
    };
    let inputs: Vec<&syn::PatType> = function
        .sig
        .inputs
        .iter()
        .filter_map(|input| match input {
            FnArg::Typed(typed) => Some(typed),
            FnArg::Receiver(_) => None,
        })
        .collect();
    if inputs.len() < 2 {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "`from_host` takes `base_url` and `host`, then its options",
        ));
    }
    let [typed] = &inputs[2..] else {
        return if inputs.len() == 2 {
            Ok(None)
        } else {
            Err(syn::Error::new_spanned(
                &function.sig,
                "`from_host` takes one options message after `base_url` and `host`",
            ))
        };
    };
    let name = plain_name(&typed.pat)?;
    match classify_wire(&typed.ty, &format!("option `{name}`"))? {
        Wire::Message(message) => Ok(Some(message)),
        Wire::Empty | Wire::Wrapper(_) => Err(syn::Error::new_spanned(
            &typed.ty,
            format!("option `{name}` of `from_host` is the options message of the client"),
        )),
    }
}

fn plain_name(pat: &Pat) -> syn::Result<String> {
    match pat {
        Pat::Ident(ident) => Ok(ident.ident.to_string()),
        _ => Err(syn::Error::new_spanned(pat, "a parameter is a plain name")),
    }
}

/// The message an export's parameters arrive as.
///
/// An `args = ...` override names it; else, with parameters, it is
/// `<proto>::<PascalMethod>Args`; an export with neither takes nothing.
fn args_message(
    ident: &Ident,
    method: &str,
    args: &ExportArgs,
    client: &ClientArgs,
    has_params: bool,
) -> syn::Result<Wire> {
    let message = |path: &str| {
        proto_ref(path).map(Wire::Message).map_err(|reason| {
            syn::Error::new_spanned(ident, format!("export `{method}`: {reason}"))
        })
    };
    match (&args.args, &client.proto, has_params) {
        (Some(path), _, _) => message(path),
        (None, Some(proto), true) => {
            message(&format!("{proto}::{}Args", method.to_upper_camel_case()))
        }
        (None, None, true) => Err(syn::Error::new_spanned(
            ident,
            format!(
                "export `{method}` has parameters but no message to arrive as: give \
                 `#[client(proto = <module path>)]` or `#[export(args = <message path>)]`"
            ),
        )),
        (None, _, false) => Ok(Wire::Empty),
    }
}

/// Whether `ty`, a `&` stripped, ends in the name of the arguments message.
fn names_message(ty: &Type, wire: &Wire) -> bool {
    let Wire::Message(message) = wire else {
        return false;
    };
    let ty = match ty {
        Type::Reference(reference) => &*reference.elem,
        other => other,
    };
    last_ident(ty).is_some_and(|name| message.path.rsplit("::").next() == Some(name.as_str()))
}

/// How the parameters receive the arguments message: the one parameter that is
/// the message is taken whole; every other signature is fields by name.
fn input_of(
    ident: &Ident,
    method: &str,
    wire: &Wire,
    mut params: Vec<Param>,
    types: &[&Type],
) -> syn::Result<Input> {
    let whole = types.iter().filter(|ty| names_message(ty, wire)).count();
    match (params.len(), whole) {
        (1, 1) if params[0].is_field() => Ok(Input::Message(params.remove(0))),
        (_, 0) => Ok(Input::Fields(params)),
        _ => Err(syn::Error::new_spanned(
            ident,
            format!(
                "export `{method}` mixes its arguments message with other parameters: take the \
                 message as the only parameter, or take its fields one by one"
            ),
        )),
    }
}

/// Whether `ty` names `CallEnv`, by value or by reference.
#[must_use]
pub fn is_call_env(ty: &Type) -> bool {
    match ty {
        Type::Reference(reference) => is_call_env(&reference.elem),
        Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "CallEnv"),
        _ => false,
    }
}

/// The exports of `client` among `signatures` that take a `CallEnv`.
fn env_exports<'a>(
    client: &Client,
    signatures: impl Iterator<Item = &'a Signature>,
) -> Vec<(String, String)> {
    signatures
        .filter(
            |sig| matches!(sig.inputs.last(), Some(FnArg::Typed(last)) if is_call_env(&last.ty)),
        )
        .map(|sig| sig.ident.to_string())
        .filter(|method| client.exports.iter().any(|export| export.method == *method))
        .map(|method| (client.ty.clone(), method))
        .collect()
}

/// An export's parameters, and the types of those that are neither an object
/// nor a host interface. A `CallEnv` is neither listed: it is the last
/// parameter of a function with no receiver.
fn export_params<'a>(
    sig: &'a Signature,
    sync: bool,
    free: bool,
    env: &Env,
) -> syn::Result<(Vec<Param>, Vec<&'a Type>)> {
    let mut params = Vec::new();
    let mut param_types = Vec::new();
    for (index, input) in sig.inputs.iter().enumerate() {
        let FnArg::Typed(typed) = input else {
            continue;
        };
        if is_call_env(&typed.ty) {
            let last = index + 1 == sig.inputs.len();
            if !(free && last) || matches!(*typed.ty, Type::Reference(_)) {
                return Err(syn::Error::new_spanned(
                    typed,
                    "a `CallEnv` is taken by value, as the last parameter of an export with \
                     no receiver",
                ));
            }
            continue;
        }
        let object = env.object_ref(&typed.ty).is_some();
        let host = Env::host_param(&typed.ty).is_some();
        if host && !sync {
            return Err(syn::Error::new_spanned(
                typed,
                "a host interface crosses only a synchronous export",
            ));
        }
        params.push(Param {
            name: plain_name(&typed.pat)?,
            ty: typed.ty.to_token_stream().to_string(),
            by_ref: matches!(*typed.ty, Type::Reference(_)),
            object,
            host,
        });
        if !object && !host {
            param_types.push(typed.ty.as_ref());
        }
    }
    Ok((params, param_types))
}

/// Whether `tokens` test a Cargo feature, however deeply the predicate nests.
fn tests_a_feature(tokens: proc_macro2::TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Ident(ident) => ident == "feature",
        proc_macro2::TokenTree::Group(group) => tests_a_feature(group.stream()),
        _ => false,
    })
}

/// Each `cfg` of `attrs` that tests a feature, with the feature's name when the
/// attribute is the plain `#[cfg(feature = "...")]`.
fn feature_cfgs(attrs: &[Attribute]) -> syn::Result<Vec<(&Attribute, Option<String>)>> {
    let mut found = Vec::new();
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("cfg")) {
        let predicate: syn::Meta = attr.parse_args()?;
        if !tests_a_feature(predicate.to_token_stream()) {
            continue;
        }
        let name = match &predicate {
            syn::Meta::NameValue(pair) if pair.path.is_ident("feature") => match &pair.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(name),
                    ..
                }) => Some(name.value()),
                _ => None,
            },
            _ => None,
        };
        found.push((attr, name));
    }
    Ok(found)
}

/// The feature of a `test_only` export. A feature condition on any other export
/// is refused, as the export would be published under a condition nobody reads.
fn gate_of(member: &Member<'_>, audience: ExportAudience) -> syn::Result<Option<String>> {
    let cfgs = feature_cfgs(member.attrs)?;
    if audience == ExportAudience::Published {
        return match cfgs.first() {
            None => Ok(None),
            Some((attr, _)) => Err(syn::Error::new_spanned(
                attr,
                "a feature condition on an export is refused: use sdk-* gating, or mark it test_only",
            )),
        };
    }
    match cfgs.as_slice() {
        [(_, Some(name))] => Ok(Some(name.clone())),
        _ => Err(syn::Error::new_spanned(
            member.attr,
            "a `test_only` export is gated by exactly one `#[cfg(feature = \"...\")]`",
        )),
    }
}

/// Refuses a feature condition on a `#[client]` block that has exports: it
/// would gate them all without any of them saying so.
fn refuse_gated_block(attrs: &[Attribute], exports: &[Export]) -> syn::Result<()> {
    match feature_cfgs(attrs)?.first() {
        Some((attr, _)) if !exports.is_empty() => Err(syn::Error::new_spanned(
            attr,
            "a `#[client]` block with exports takes no feature condition: gate each export, marked test_only",
        )),
        _ => Ok(()),
    }
}

fn root_args(attrs: &[Attribute]) -> syn::Result<bool> {
    let attr = find(attrs, "client").expect("the caller found it");
    Ok(ClientArgs::parse(tokens(attr)?)?.placement == Placement::Entry)
}

/// A root member hangs on the entry's result, which only a crate with an
/// instance client has.
fn rooted_entry(model: &Model) -> syn::Result<()> {
    let entry = model
        .clients
        .iter()
        .any(|client| !client.module && !client.object);
    match model.roots.first() {
        Some(root) if !entry => Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("`root` on `{root}`: the crate has no instance `#[client]`, so no entry"),
        )),
        _ => Ok(()),
    }
}

/// Reads an `#[export] pub static NAME: T`; the macro and the generator share
/// this parse.
///
/// # Errors
///
/// An argument, a static that is not `pub` or is `mut`, a name that is not
/// `SCREAMING_SNAKE`, or a type that is not a bare name.
pub fn static_object(item: &syn::ItemStatic, attr: &Attribute) -> syn::Result<StaticObject> {
    let name = item.ident.to_string();
    let refuse = |reason: &str| {
        Err(syn::Error::new_spanned(
            &item.ident,
            format!("`#[export]` on the static `{name}`: {reason}"),
        ))
    };
    if !matches!(attr.meta, syn::Meta::Path(_)) {
        return refuse("a static takes a bare `#[export]`");
    }
    if !matches!(item.vis, syn::Visibility::Public(_))
        || !matches!(item.mutability, syn::StaticMutability::None)
    {
        return refuse("it is a `pub static`, never `mut`");
    }
    let screaming = name.starts_with(|c: char| c.is_ascii_uppercase())
        && !name.ends_with('_')
        && !name.contains("__")
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if !screaming {
        return refuse("the name is `SCREAMING_SNAKE`");
    }
    match &*item.ty {
        syn::Type::Path(path) if path.qself.is_none() => match path.path.get_ident() {
            Some(ty) => Ok(StaticObject {
                ty: ty.to_string(),
                name,
            }),
            None => refuse("its type is the bare name of a `#[client(object)]` type"),
        },
        _ => refuse("its type is the bare name of a `#[client(object)]` type"),
    }
}

/// Each static holds an object that has a class: a `#[client(object)]` type
/// with a `#[client(object)]` impl.
fn held_statics(model: &Model) -> syn::Result<()> {
    for held in &model.statics {
        let classed = model
            .clients
            .iter()
            .any(|client| client.object && client.ty == held.ty);
        if !model.is_object(&held.ty) || !classed {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!(
                    "`#[export]` on the static `{}`: `{}` is not a `#[client(object)]` type with a \
                     `#[client(object)]` impl",
                    held.name, held.ty
                ),
            ));
        }
    }
    Ok(())
}

/// Each function of `module` that carries `#[export]`, with the attribute and
/// its arguments.
fn export_fns(
    module: &syn::ItemMod,
) -> syn::Result<Vec<(&syn::ItemFn, &syn::Attribute, ExportArgs)>> {
    let mut found = Vec::new();
    for item in module.content.iter().flat_map(|(_, items)| items) {
        let Item::Fn(function) = item else { continue };
        let Some(attr) = find(&function.attrs, "export") else {
            continue;
        };
        found.push((function, attr, ExportArgs::parse(tokens(attr)?)?));
    }
    Ok(found)
}

fn bins(module: &syn::ItemMod) -> syn::Result<Vec<Bin>> {
    let mut found = Vec::new();
    for (function, attr, args) in export_fns(module)? {
        let Some(name) = args.bin else { continue };
        let refuse = |reason: &str| Err(syn::Error::new_spanned(attr, reason));
        let spelled = name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !spelled || name.is_empty() || name.starts_with('-') {
            return refuse("a `bin` name matches `^[a-z0-9][a-z0-9-]*$`");
        }
        if args.sync || function.sig.asyncness.is_none() {
            return refuse("`bin` goes on a free `async fn` of a `#[client]` module");
        }
        if args.audience == ExportAudience::TestOnly {
            return refuse("a `bin` export is not `test_only`");
        }
        if args.js_name.is_some() {
            return refuse("a `bin` export takes no `js_name`");
        }
        if args.opens.is_some() {
            return refuse("a `bin` export answers a `BinOutcome`, so it takes no `opens`");
        }
        let argv = match function.sig.inputs.iter().collect::<Vec<_>>().as_slice() {
            [syn::FnArg::Typed(param)] => {
                matches!(&*param.ty, syn::Type::Path(path) if is_argv(&path.path))
            }
            _ => false,
        };
        if !argv {
            return refuse("a `bin` export takes exactly one `Vec<String>`, the arguments");
        }
        found.push(Bin {
            client: module.ident.to_string(),
            method: function.sig.ident.to_string(),
            name,
        });
    }
    Ok(found)
}

fn is_argv(path: &syn::Path) -> bool {
    let Some(vec) = path
        .segments
        .last()
        .filter(|segment| segment.ident == "Vec")
    else {
        return false;
    };
    let syn::PathArguments::AngleBracketed(of) = &vec.arguments else {
        return false;
    };
    matches!(
        of.args.first(),
        Some(syn::GenericArgument::Type(syn::Type::Path(item))) if item.path.is_ident("String")
    )
}

/// The refusals of `bin` that need the whole crate: each name is one bin, and
/// the export answers what the bin writes and exits with.
fn runnable_bins(model: &Model) -> syn::Result<()> {
    let mut names = std::collections::BTreeSet::new();
    for bin in &model.bins {
        let refuse = |reason: &str| {
            Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!("`bin` on `{}`: {reason}", bin.method),
            ))
        };
        if !names.insert(bin.name.as_str()) {
            return refuse("the name is already the bin of another export");
        }
        let answers = model
            .clients
            .iter()
            .filter(|client| client.ty == bin.client)
            .flat_map(|client| &client.exports)
            .find(|export| export.method == bin.method)
            .is_some_and(|export| {
                matches!(
                    &export.ret,
                    Return::Result { ok: Wire::Message(message), .. }
                        if message.full_name == BIN_OUTCOME
                )
            });
        if !answers {
            return refuse("it returns `Result<api_bones_sdk::BinOutcome, _>`");
        }
    }
    Ok(())
}

fn openers(module: &syn::ItemMod) -> syn::Result<Vec<Opener>> {
    let mut found = Vec::new();
    for (function, attr, args) in export_fns(module)? {
        if let Some(peer_crate) = args.opens {
            if peer_crate.contains("::") {
                return Err(syn::Error::new_spanned(
                    attr,
                    "`opens` names a crate, not a path",
                ));
            }
            found.push(Opener {
                client: module.ident.to_string(),
                method: function.sig.ident.to_string(),
                peer_crate,
            });
        }
    }
    Ok(found)
}

/// The refusals of `opens` that need the whole crate: the answer is a
/// credential object that tells its base URL.
fn opened_credentials(model: &Model) -> syn::Result<()> {
    for opener in &model.openers {
        let refuse = |reason: String| {
            Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!("`opens` on `{}`: {reason}", opener.method),
            ))
        };
        let answered = model
            .clients
            .iter()
            .filter(|client| client.ty == opener.client)
            .flat_map(|client| &client.exports)
            .find(|export| export.method == opener.method)
            .and_then(|export| match &export.ret {
                Return::Object { name, .. } => Some(name),
                _ => None,
            });
        let Some(name) = answered.filter(|name| model.is_credential_object(name)) else {
            return refuse(
                "it answers a `#[client(object, credential)]` type of this crate".to_owned(),
            );
        };
        let tells = model
            .clients
            .iter()
            .filter(|client| &client.ty == name)
            .flat_map(|client| &client.exports)
            .any(|export| {
                export.method == "base_url"
                    && export.sync
                    && export.shape == Shape::Method
                    && export.input.params().is_empty()
                    && matches!(export.ret, Return::Value(_))
            });
        if !tells {
            return refuse(format!(
                "`{name}` has no `#[export(sync)] fn base_url(&self) -> String`"
            ));
        }
    }
    Ok(())
}

/// Refuses a `constructor` export, which has its own reading, and a constant
/// export that is not `sync` or names a `js_name`.
fn refuse_misplaced(member: &Member<'_>, args: &ExportArgs) -> syn::Result<()> {
    let ident = &member.sig.ident;
    if args.form == ExportForm::Constructor {
        return Err(syn::Error::new_spanned(
            ident,
            "`constructor` goes on a function of an instance `#[client]` impl, never on a \
             constant, an object type or a module",
        ));
    }
    if member.constant.is_some() && !args.sync {
        return Err(syn::Error::new_spanned(
            ident,
            "a constant export is `#[export(sync)]`: it has no endpoint to call",
        ));
    }
    if member.constant.is_some() && args.js_name.is_some() {
        return Err(syn::Error::new_spanned(
            ident,
            "a constant export takes no `js_name`",
        ));
    }
    Ok(())
}

fn export(
    member: &Member<'_>,
    client: &ClientArgs,
    env: &Env,
    in_module: bool,
) -> syn::Result<Export> {
    let args = ExportArgs::parse(tokens(member.attr)?)?;
    let sig = &member.sig;
    refuse_misplaced(member, &args)?;
    let is_async = sig.asyncness.is_some();
    if args.sync && is_async {
        return Err(syn::Error::new_spanned(sig, "a sync export is not `async`"));
    }
    // A `ListCall` or `Batch` export only builds its handle, which opens its
    // call on first use, so it is a plain `fn`; every other export that is not
    // sync awaits its call.
    let handle = handle_kind(&sig.output);
    if !args.sync && is_async != handle.is_none_or(HandleKind::is_async) {
        return Err(syn::Error::new_spanned(
            sig,
            if is_async {
                "a ListCall or Batch export is a plain `fn` returning the handle, not `async`: \
                 the handle opens its call on first use"
            } else {
                "an async export is `async`; mark a plain method `#[export(sync)]`"
            },
        ));
    }
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &sig.generics,
            "an export has no generics",
        ));
    }
    let shape = match sig.receiver() {
        _ if member.constant.is_some() => Shape::Constant,
        Some(receiver) if receiver.reference.is_some() && receiver.mutability.is_none() => {
            Shape::Method
        }
        Some(receiver) => {
            return Err(syn::Error::new_spanned(
                receiver,
                "an export takes `&self`, not `self` or `&mut self`: `#[client]` is `Clone` over an `Arc`, so keep mutable state in shared storage behind `&self`, for example `Arc<Mutex<_>>` or `RwLock`",
            ));
        }
        None if args.sync || (in_module && handle.is_none()) => Shape::Function,
        None => {
            return Err(syn::Error::new_spanned(
                &sig.ident,
                "an async export takes `&self` or is a free function of a `#[client]` module \
                 answering a value or an object: an associated function, or one that returns a \
                 handle, belongs on a method of a client",
            ));
        }
    };
    if in_module && shape == Shape::Method {
        return Err(syn::Error::new_spanned(
            sig,
            "a function of a `#[client]` module has no receiver",
        ));
    }
    if args.opens.is_some() && !(shape == Shape::Function && is_async) {
        return Err(syn::Error::new_spanned(
            sig,
            "`opens` goes on a free `async fn` of a `#[client]` module",
        ));
    }
    let (params, param_types) = export_params(sig, args.sync, shape == Shape::Function, env)?;
    let method = sig.ident.to_string();
    let data = params.iter().filter(|param| param.is_field()).count();
    let wire = args_message(&sig.ident, &method, &args, client, data > 0)?;
    let input = input_of(&sig.ident, &method, &wire, params, &param_types)?;
    let ret = classify_return(&sig.output, args.sync, env)?;
    if shape == Shape::Constant && !matches!(ret, Return::Value(_)) {
        return Err(syn::Error::new_spanned(
            &sig.ident,
            "a constant export is a message or a scalar",
        ));
    }
    Ok(Export {
        args: wire,
        shape,
        sync: args.sync,
        local: args.local,
        surface: args.surface.unwrap_or_else(|| client.surface.clone()),
        input,
        ret,
        method,
        gate: gate_of(member, args.audience)?,
        js_name: args.js_name,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_object_has_statics_and_fluent_methods_that_return_itself() {
        let source = |member: &str| {
            format!(
                "#[client(object)] pub struct W;\n\
                 #[client(object, surface = \"s\")] impl W {{ {member} }}"
            )
        };
        for (member, shape) in [
            (
                "#[export(sync)] pub fn new() -> Self { body() }",
                super::Shape::Function,
            ),
            (
                "#[export(sync)] pub fn parse() -> Result<Self, Error> { body() }",
                super::Shape::Function,
            ),
            (
                "#[export(sync)] pub fn with(&self) -> Self { body() }",
                super::Shape::Method,
            ),
        ] {
            let model = super::Model::from_source(&source(member)).expect(member);
            let export = &model.clients[0].exports[0];
            assert_eq!(export.shape, shape, "{member}");
            assert!(
                matches!(&export.ret, super::Return::Object { name, .. } if name == "W"),
                "{member}"
            );
        }
        for member in [
            "#[export(sync)] pub fn size() -> u32 { body() }",
            "#[export(sync)] pub const LIMIT: u32 = 1;",
        ] {
            let refused = super::Model::from_source(&source(member)).expect_err(member);
            assert!(
                refused.to_string().contains("a static of an object type"),
                "{member}: {refused}"
            );
        }
        super::Model::from_source(&source("#[export] pub async fn open() -> Self { body() }"))
            .expect_err("an async associated function");
    }

    #[test]
    fn a_js_name_renames_a_function_and_is_refused_on_a_constant() {
        let source = |member: &str| format!("#[client(surface = \"s\")] impl C {{ {member} }}");
        let model = super::Model::from_source(&source(
            "#[export(sync, js_name = \"default\")] pub fn default_policy(&self) -> u32 { body() }",
        ))
        .expect("a model");
        assert_eq!(model.clients[0].exports[0].typescript_name(), "default");
        let refused = super::Model::from_source(&source(
            "#[export(sync, js_name = \"top\")] pub const LIMIT: u32 = 1;",
        ))
        .expect_err("a constant");
        assert!(
            refused.to_string().contains("takes no `js_name`"),
            "{refused}"
        );
    }

    #[test]
    fn a_pub_field_of_an_object_holds_a_classed_object() {
        let source = |field: &str| {
            format!(
                "#[client(object)] pub struct Sdk {{ {field}, seen: u32 }}\n\
                 #[client(object)] pub struct Auth;\n\
                 #[client(object, surface = \"s\")] impl Sdk {{}}\n\
                 #[client(object, surface = \"s\")] impl Auth {{}}"
            )
        };
        let model = super::Model::from_source(&source("pub auth: Auth")).expect("a model");
        let held: Vec<_> = model
            .object_fields
            .iter()
            .map(|f| (f.ty.as_str(), f.name.as_str(), f.of.as_str()))
            .collect();
        assert_eq!(held, [("Sdk", "auth", "Auth")]);
        for refused in ["pub auth: u32", "pub auth: Option<Auth>"] {
            super::Model::from_source(&source(refused)).expect_err(refused);
        }
    }

    use super::*;
    use crate::ty::{ErrorRef, HandleKind, Wrapper};

    const SAMPLE: &str = r#"
        #[error(emitter = "widgets")]
        pub enum WidgetError {
            #[error(code = "WIDGET_GONE", platform = "NOT_FOUND")]
            Gone { id: String, at: SystemTime, size: i64, ratio: f64 },
            #[error(code = "WIDGET_BUSY", platform = "CONFLICT")]
            Busy,
        }

        mod inner {
            #[error(emitter = "inner")]
            pub enum InnerError {
                #[error(code = "INNER", platform = "INTERNAL")]
                Broken,
            }
        }

        #[client(surface = "connect-pagination", proto = generated::contract::sdk::v1)]
        impl NumbersClient {
            #[export]
            pub fn list_numbers(
                &self, limit: u32, since: Option<SystemTime>,
            ) -> ListCall<generated::contract::sdk::v1::Number> { body() }
            #[export(sync)]
            pub fn label(&self, kind: &str) -> String { body() }
            #[export(surface = "other")]
            pub async fn get_number(
                &self, id: String,
            ) -> Result<generated::contract::v1::Widget, WidgetError> { body() }
            #[export(args = generated::contract::v1::WatchRequest)]
            pub async fn watch(&self, from: String) -> Stream<generated::contract::v1::Tick> { body() }
            #[export]
            pub async fn ping(&self) -> Result<(), Error> { body() }
            pub fn not_exported(&self) {}
            const ID: u32 = 1;
        }

        impl Plain { fn helper(&self) {} }
        fn free() {}
        struct Untagged;
        enum Plainer { A }
    "#;

    fn refused(text: &str) -> String {
        Model::from_source(text).expect_err("refused").to_string()
    }

    fn message(path: &str, full_name: &str) -> Wire {
        Wire::Message(ProtoRef {
            path: path.to_owned(),
            full_name: full_name.to_owned(),
        })
    }

    #[test]
    fn an_error_type_carries_its_emitter_variants_and_argument_kinds() {
        let model = Model::from_source(SAMPLE).expect("ok");
        let names: Vec<_> = model.errors.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["WidgetError", "InnerError"]);
        let error = &model.errors[0];
        assert_eq!(error.emitter, "widgets");
        assert_eq!(error.variants[0].code, "WIDGET_GONE");
        assert_eq!(error.variants[0].platform, "NOT_FOUND");
        let kinds: Vec<_> = error.variants[0]
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.kind.wire_name()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("id", "string"),
                ("at", "timestamp"),
                ("size", "int64"),
                ("ratio", "double")
            ]
        );
        assert_eq!(error.variants[1].fields, Vec::<ErrorField>::new());
    }

    #[test]
    fn only_a_test_only_export_takes_a_feature_condition() {
        let gate = |block: &str, cfg: &str, args: &str| {
            let source = format!(
                "{block} #[client(surface = \"s\")] impl C {{ {cfg} #[export({args})] pub fn f(&self) -> String {{ body() }} }}"
            );
            let file = syn::parse_file(&source).expect("a source");
            Model::from_files(&[file])
                .map(|model| model.clients[0].exports[0].gate.clone())
                .map_err(|error| error.to_string())
        };
        let seed = "#[cfg(feature = \"seed\")]";
        assert_eq!(gate("", "", "sync"), Ok(None));
        assert_eq!(gate("", "#[cfg(target_feature = \"a\")]", "sync"), Ok(None));
        assert_eq!(
            gate("", seed, "sync, test_only"),
            Ok(Some("seed".to_owned()))
        );
        for (block, cfg, args, why) in [
            ("", seed, "sync", "or mark it test_only"),
            (
                "",
                "#[cfg(not(feature = \"a\"))]",
                "sync",
                "or mark it test_only",
            ),
            ("", "", "sync, test_only", "exactly one"),
            (
                "",
                "#[cfg(any(feature = \"a\"))]",
                "sync, test_only",
                "exactly one",
            ),
            (
                "",
                "#[cfg(feature = \"a\")] #[cfg(feature = \"b\")]",
                "sync, test_only",
                "exactly one",
            ),
            (seed, "", "sync", "takes no feature condition"),
        ] {
            let refused = gate(block, cfg, args).expect_err(cfg);
            assert!(refused.contains(why), "{refused}");
        }
    }

    #[test]
    fn a_client_carries_its_proto_module_surface_and_exports_in_order() {
        let model = Model::from_source(SAMPLE).expect("ok");
        assert_eq!(model.clients.len(), 1);
        let client = &model.clients[0];
        assert_eq!(client.ty, "NumbersClient");
        assert_eq!(client.surface, "connect-pagination");
        assert_eq!(
            client.proto.as_deref(),
            Some("generated::contract::sdk::v1")
        );
        assert_eq!(client.options, None);
        let methods: Vec<_> = client.exports.iter().map(|e| e.method.as_str()).collect();
        assert_eq!(
            methods,
            ["list_numbers", "label", "get_number", "watch", "ping"]
        );
    }

    #[test]
    fn parameters_arrive_as_the_args_message_of_the_client_module() {
        let model = Model::from_source(SAMPLE).expect("ok");
        let list = &model.clients[0].exports[0];
        assert!(!list.sync);
        assert_eq!(list.surface, "connect-pagination");
        assert_eq!(
            list.args,
            message(
                "generated::contract::sdk::v1::ListNumbersArgs",
                "contract.sdk.v1.ListNumbersArgs"
            )
        );
        let names: Vec<_> = list
            .input
            .params()
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["limit", "since"]);
        assert_eq!(list.input.params()[0].ty, "u32");
        assert!(!list.input.params()[0].by_ref);
        assert_eq!(
            list.input.params()[1].ty.replace(' ', ""),
            "Option<SystemTime>"
        );
        assert_eq!(list.input.params()[1].json_name(), "since");
        assert_eq!(
            list.ret,
            Return::Handle {
                kind: HandleKind::List,
                item: message(
                    "generated::contract::sdk::v1::Number",
                    "contract.sdk.v1.Number"
                )
            }
        );
    }

    #[test]
    fn a_reference_parameter_is_passed_by_reference_and_a_sync_export_returns_a_value() {
        let model = Model::from_source(SAMPLE).expect("ok");
        let label = &model.clients[0].exports[1];
        assert!(label.sync);
        assert!(label.input.params()[0].by_ref);
        assert_eq!(label.input.params()[0].ty.replace(' ', ""), "&str");
        assert_eq!(label.ret, Return::Value(Wire::Wrapper(Wrapper::String)));
        assert_eq!(
            label.args,
            message(
                "generated::contract::sdk::v1::LabelArgs",
                "contract.sdk.v1.LabelArgs"
            )
        );
    }

    #[test]
    fn an_export_carries_its_own_surface_and_its_result_and_error() {
        let model = Model::from_source(SAMPLE).expect("ok");
        let get = &model.clients[0].exports[2];
        assert_eq!(get.surface, "other");
        assert_eq!(
            get.ret,
            Return::Result {
                ok: message("generated::contract::v1::Widget", "contract.v1.Widget"),
                error: ErrorRef::Named("WidgetError".to_owned())
            }
        );
        let ping = &model.clients[0].exports[4];
        assert_eq!(
            ping.ret,
            Return::Result {
                ok: Wire::Empty,
                error: ErrorRef::Sdk
            }
        );
    }

    #[test]
    fn an_args_override_names_the_request_message_and_no_params_take_nothing() {
        let model = Model::from_source(SAMPLE).expect("ok");
        let watch = &model.clients[0].exports[3];
        assert_eq!(
            watch.args,
            message(
                "generated::contract::v1::WatchRequest",
                "contract.v1.WatchRequest"
            )
        );
        assert_eq!(model.clients[0].exports[4].args, Wire::Empty);
    }

    #[test]
    fn an_export_without_parameters_needs_no_proto_module() {
        let text = "#[client(surface = \"s\")] impl C { \
            #[export] async fn go(&self) -> Result<(), Error> { body() } }";
        let model = Model::from_source(text).expect("ok");
        assert_eq!(model.clients[0].proto, None);
        assert_eq!(model.clients[0].exports[0].args, Wire::Empty);
    }

    #[test]
    fn several_files_form_one_model() {
        let one: syn::File = syn::parse_str(
            "#[error(emitter = \"e\")] enum E { #[error(code = \"A\", platform = \"P\")] A }",
        )
        .expect("a");
        let two: syn::File = syn::parse_str(
            "#[client(surface = \"s\", proto = generated::p::v1)] impl C { \
             #[export] async fn go(&self, a: String) -> Result<generated::p::v1::R, E> { body() } }",
        )
        .expect("b");
        let model = Model::from_files([&one, &two]).expect("ok");
        assert_eq!(model.errors.len(), 1);
        assert_eq!(model.clients[0].exports[0].input.params()[0].ty, "String");
        assert_eq!(
            model.clients[0].exports[0].ret,
            Return::Result {
                ok: message("generated::p::v1::R", "p.v1.R"),
                error: ErrorRef::Named("E".to_owned())
            }
        );
    }

    #[test]
    fn a_source_that_does_not_parse_is_refused() {
        assert!(Model::from_source("fn (").is_err());
    }

    #[test]
    fn parameters_need_a_message_to_arrive_as() {
        let message = refused(
            "#[client(surface = \"s\")] impl C { \
             #[export] async fn go(&self, a: String) -> Result<(), Error> { body() } }",
        );
        assert!(
            message.contains("`go`") && message.contains("`#[client(proto = <module path>)]`"),
            "{message}"
        );
    }

    #[test]
    fn a_proto_module_or_args_override_that_names_no_package_is_refused() {
        let message = refused(
            "#[client(surface = \"s\", proto = generated)] impl C { \
             #[export] async fn go(&self, a: String) -> Result<(), Error> { body() } }",
        );
        assert!(
            message.contains("export `go`") && message.contains("package and a message"),
            "{message}"
        );
        let message = refused(
            "#[client(surface = \"s\")] impl C { \
             #[export(args = Request)] async fn go(&self) -> Result<(), Error> { body() } }",
        );
        assert!(message.contains("package and a message"), "{message}");
    }

    #[test]
    fn an_error_type_is_complete_and_its_fields_are_error_arguments() {
        assert!(refused("#[error] enum E { A }").contains("needs `emitter"));
        assert!(refused("#[error(emitter = \"e\")] enum E { A }").contains("needs `#[error(code"));
        assert!(
            refused("#[error(emitter = \"e\")] enum E { #[error(code = \"A\")] A }")
                .contains("needs `platform")
        );
        let tuple = "#[error(emitter = \"e\")] enum E { #[error(code = \"A\", platform = \"P\")] A(String) }";
        assert!(refused(tuple).contains("names its fields"));
        let kind = "#[error(emitter = \"e\")] enum E { #[error(code = \"A\", platform = \"P\")] A { n: u32 } }";
        let message = refused(kind);
        assert!(
            message.contains("field `n`") && message.contains("String, i64, f64"),
            "{message}"
        );
    }

    #[test]
    fn a_client_goes_on_an_inherent_non_generic_impl_of_a_named_type() {
        assert!(refused("#[client] impl C {}").contains("needs `surface"));
        assert!(refused("#[client(surface = \"s\")] impl Tr for C {}").contains("inherent"));
        assert!(refused("#[client(surface = \"s\")] impl<T> C<T> {}").contains("inherent"));
        assert!(
            refused("#[client(surface = \"s\")] impl &'static str {}").contains("plain type name")
        );
    }

    #[test]
    fn an_export_outside_a_client_impl_is_refused() {
        assert!(refused("#[export] fn free() {}").contains("carries `#[client]`"));
        assert!(
            refused("impl C { #[export] async fn go(&self) {} }").contains("carries `#[client]`")
        );
    }

    fn export_refused(method: &str) -> String {
        refused(&format!(
            "#[client(surface = \"s\", proto = generated::p::v1)] impl C {{ {method} }}"
        ))
    }

    #[test]
    fn an_export_is_async_unless_sync_and_takes_ref_self_and_plain_names() {
        let message = export_refused("#[export] fn go(&self) -> String { body() }");
        assert!(
            message.contains("mark a plain method `#[export(sync)]`"),
            "{message}"
        );
        let message = export_refused("#[export(sync)] async fn go(&self) -> String { body() }");
        assert!(
            message.contains("a sync export is not `async`"),
            "{message}"
        );
        let message = export_refused("#[export(sync)] fn go<T>(&self) {}");
        assert!(message.contains("no generics"), "{message}");
        for receiver in ["self", "&mut self", "mut self"] {
            let message = export_refused(&format!("#[export(sync)] fn go({receiver}) {{}}"));
            assert!(
                message.contains("not `self` or `&mut self`")
                    && message.contains("`Arc<Mutex<_>>` or `RwLock`")
                    && message.contains("`Clone` over an `Arc`"),
                "{receiver}: {message}"
            );
        }
        let message = export_refused("#[export] async fn go() -> Result<(), Error> { body() }");
        assert!(
            message.contains("an async export takes `&self`"),
            "{message}"
        );
        let message = export_refused("#[export(sync)] fn go(&self, (a, b): (i32, i32)) {}");
        assert!(message.contains("a parameter is a plain name"), "{message}");
        let message = export_refused("#[export] async fn go(&self) -> Plain { body() }");
        assert!(message.contains("the return type"), "{message}");
        let message =
            export_refused("#[export] fn go() -> ListCall<generated::p::v1::R> { body() }");
        assert!(
            message.contains("or one that returns a handle, belongs on a method"),
            "{message}"
        );
        let message = export_refused("#[export(bad)] fn go(&self) {}");
        assert!(message.contains("unknown argument"), "{message}");
    }

    #[test]
    fn a_list_or_batch_export_is_a_plain_fn_and_a_stream_export_is_async() {
        for handle in ["ListCall", "Batch"] {
            let ret = format!("-> {handle}<generated::p::v1::R>");
            let message =
                export_refused(&format!("#[export] async fn go(&self) {ret} {{ body() }}"));
            assert!(
                message.contains("a ListCall or Batch export is a plain `fn`"),
                "{handle}: {message}"
            );
            let model = Model::from_source(&format!(
                "#[client(surface = \"s\")] impl C {{ #[export] fn go(&self) {ret} {{ body() }} }}"
            ))
            .expect("a plain fn export of a list or batch handle");
            let export = &model.clients[0].exports[0];
            assert!(!export.sync);
            assert!(matches!(export.ret, Return::Handle { .. }));
            let message =
                export_refused(&format!("#[export(sync)] fn go(&self) {ret} {{ body() }}"));
            assert!(
                message.contains("a sync export never returns a handle"),
                "{message}"
            );
        }
        let message =
            export_refused("#[export] fn go(&self) -> Stream<generated::p::v1::R> { body() }");
        assert!(message.contains("an async export is `async`"), "{message}");
        Model::from_source(
            "#[client(surface = \"s\")] impl C { #[export] async fn go(&self) -> Stream<generated::p::v1::R> { body() } }",
        )
        .expect("an async stream export");
    }

    #[test]
    fn an_export_whose_one_parameter_is_its_args_message_takes_it_whole() {
        let model = Model::from_source(
            r#"#[client(surface = "s", proto = generated::p::v1)]
            impl C {
                #[export]
                async fn owned(&self, request: generated::p::v1::OwnedArgs) -> Result<(), Error> { body() }
                #[export(args = generated::p::v1::Derive)]
                async fn by_ref(&self, request: &Derive) -> Result<(), Error> { body() }
                #[export]
                async fn fields(&self, id: String) -> Result<(), Error> { body() }
            }"#,
        )
        .expect("ok");
        let exports = &model.clients[0].exports;
        let Input::Message(owned) = &exports[0].input else {
            panic!("owned is whole: {:?}", exports[0].input);
        };
        assert_eq!((owned.name.as_str(), owned.by_ref), ("request", false));
        let Input::Message(by_ref) = &exports[1].input else {
            panic!("by_ref is whole: {:?}", exports[1].input);
        };
        assert!(by_ref.by_ref);
        assert!(matches!(exports[2].input, Input::Fields(ref p) if p.len() == 1));
    }

    #[test]
    fn the_args_message_mixed_with_other_parameters_is_refused() {
        let message = export_refused(
            "#[export(args = generated::p::v1::Req)] async fn go(&self, request: Req, extra: u32) -> Result<(), Error> { body() }",
        );
        assert!(message.contains("mixes its arguments message"), "{message}");
    }

    const STATICS: &str = r#"
        #[client(surface = "tools", proto = generated::p::v1)]
        impl Tools {
            #[export(sync)]
            pub fn version() -> String { body() }
            #[export(sync)]
            pub fn clamp(low: u32, high: u32) -> u32 { body() }
            #[export(sync)]
            pub const LIMIT: u32 = 5;
            #[export(sync)]
            pub fn label(&self) -> String { body() }
        }

        #[client(surface = "tools", proto = generated::p::v1)]
        mod text {
            #[export(sync)]
            pub fn upper(value: String) -> String { body() }
            #[export(sync)]
            pub const NAME: String = String::new();
            #[export(sync)]
            pub fn none() -> Result<(), Error> { body() }
        }
    "#;

    #[test]
    fn a_function_a_constant_and_a_method_are_told_apart() {
        let model = Model::from_source(STATICS).expect("ok");
        let tools = &model.clients[0];
        assert!(!tools.module);
        let shapes: Vec<_> = tools
            .exports
            .iter()
            .map(|e| (e.method.as_str(), e.shape))
            .collect();
        assert_eq!(
            shapes,
            [
                ("version", Shape::Function),
                ("clamp", Shape::Function),
                ("LIMIT", Shape::Constant),
                ("label", Shape::Method),
            ]
        );
        assert_eq!(tools.exports[0].args, Wire::Empty);
        assert_eq!(
            tools.exports[1].args,
            message("generated::p::v1::ClampArgs", "p.v1.ClampArgs")
        );
        assert_eq!(tools.exports[1].input.params().len(), 2);
        assert_eq!(tools.exports[2].input, Input::Fields(Vec::new()));
        assert_eq!(tools.exports[2].args, Wire::Empty);
        assert!(matches!(
            tools.exports[2].ret,
            Return::Value(Wire::Wrapper(_))
        ));
    }

    #[test]
    fn a_client_module_holds_its_functions_and_is_not_walked_as_a_plain_module() {
        let model = Model::from_source(STATICS).expect("ok");
        let text = &model.clients[1];
        assert!(text.module);
        assert_eq!(text.ty, "text");
        assert_eq!(text.options, None);
        let names: Vec<_> = text.exports.iter().map(|e| e.method.as_str()).collect();
        assert_eq!(names, ["upper", "NAME", "none"]);
        assert_eq!(text.exports[0].surface, "tools");
    }

    #[test]
    fn an_export_inside_a_module_without_client_is_still_outside() {
        assert!(refused("mod m { #[export(sync)] fn f() {} }").contains("carries `#[client]`"));
    }

    #[test]
    fn a_client_module_holds_an_async_function_with_no_native_binding() {
        let model = Model::from_source(
            "#[client(surface = \"s\")] mod m { #[export] pub async fn f() -> Result<(), Error> { body() } }",
        )
        .expect("an async module function");
        let export = &model.clients[0].exports[0];
        assert_eq!(export.shape, Shape::Function);
        assert!(!export.sync);
        assert_eq!(
            export.ffi_unsupported(),
            Some(FfiUnsupported::AsyncFunction)
        );
    }

    #[test]
    fn opens_is_read_and_refused_where_it_cannot_be_opened() {
        let source = |marker: &str, base: &str| {
            format!(
                "{marker} pub struct Session; \
                 #[client(object, surface = \"s\")] impl Session {{ {base} }} \
                 #[client(surface = \"s\")] mod m {{ #[export(opens = peer_sdk)] \
                 pub async fn open() -> Result<Session, Error> {{ body() }} }}"
            )
        };
        let credential = "#[client(object, credential)]";
        let base = "#[export(sync)] pub fn base_url(&self) -> String { body() }";
        let model = Model::from_source(&source(credential, base)).expect("an opener");
        assert_eq!(model.openers[0].peer_crate, "peer_sdk");
        assert!(refused(&source("#[client(object)]", base)).contains("credential"));
        assert!(refused(&source(credential, "")).contains("base_url"));
        assert!(
            export_refused(
                "#[export(opens = peer_sdk)] async fn go(&self) -> Result<(), Error> { body() }"
            )
            .contains("free `async fn`")
        );
    }

    #[test]
    fn a_client_module_refuses_what_a_module_cannot_hold() {
        let module = |body: &str| {
            refused(&format!(
                "#[client(surface = \"s\", proto = generated::p::v1)] mod m {{ {body} }}"
            ))
        };
        assert!(
            module("#[export] async fn f() -> Stream<generated::p::v1::R> { body() }")
                .contains("belongs on a method")
        );
        assert!(module("#[export(sync)] fn f(&self) {}").contains("no receiver"));
        assert!(
            module("#[export] const C: u32 = 1;")
                .contains("a constant export is `#[export(sync)]`")
        );
        assert!(
            module("#[export(sync)] const C: Result<(), Error> = Ok(());")
                .contains("a message or a scalar")
        );
        assert!(module("#[export(sync)] const C: () = ();").contains("a message or a scalar"));
        assert!(refused("#[client(surface = \"s\")] mod m;").contains("items inline"));
        assert!(refused("#[client] mod m {}").contains("needs `surface"));
    }

    #[test]
    fn a_constant_outside_a_client_is_refused() {
        assert!(
            refused("impl C { #[export(sync)] const A: u32 = 1; }").contains("carries `#[client]`")
        );
    }

    fn options_of(constructor: &str) -> syn::Result<Option<ProtoRef>> {
        let text = format!("#[client(surface = \"s\")] impl C {{ {constructor} }}");
        Model::from_source(&text).map(|model| model.clients[0].options.clone())
    }

    #[test]
    fn a_client_without_from_host_has_no_options() {
        let model = Model::from_source(SAMPLE).expect("ok");
        assert_eq!(model.clients[0].options, None);
    }

    #[test]
    fn the_options_of_from_host_are_one_message_after_base_url_and_host() {
        let options = options_of(
            "pub fn from_host(base_url: String, host: JsValue, \
             options: generated::contract::v1::ClientOptions) -> Result<Self, Error> { body() }",
        )
        .expect("ok");
        assert_eq!(
            options,
            Some(ProtoRef {
                path: "generated::contract::v1::ClientOptions".to_owned(),
                full_name: "contract.v1.ClientOptions".to_owned()
            })
        );
        let none = options_of(
            "pub fn from_host(base_url: String, host: JsValue) -> Result<Self, Error> { body() }",
        )
        .expect("ok");
        assert_eq!(none, None);
    }

    #[test]
    fn the_options_of_from_host_are_not_more_than_one_message() {
        let message = options_of(
            "pub fn from_host(base_url: String, host: JsValue, \
             a: generated::p::v1::A, b: generated::p::v1::B) -> Result<Self, Error> { body() }",
        )
        .expect_err("refused")
        .to_string();
        assert!(message.contains("one options message"), "{message}");
    }

    #[test]
    fn an_option_of_from_host_is_a_message_not_a_scalar() {
        for (ty, what) in [("u32", "options message"), ("()", "options message")] {
            let message = options_of(&format!(
                "pub fn from_host(base_url: String, host: JsValue, size: {ty}) -> Result<Self, Error> {{ body() }}"
            ))
            .expect_err("refused")
            .to_string();
            assert!(
                message.contains("option `size`") && message.contains(what),
                "{message}"
            );
        }
        let message = options_of(
            "pub fn from_host(base_url: String, host: JsValue, size: Option<usize>) -> Result<Self, Error> { body() }",
        )
        .expect_err("refused")
        .to_string();
        assert!(message.contains("option `size`"), "{message}");
        let message = options_of(
            "pub fn from_host(base_url: String, host: JsValue, size: Kind) -> Result<Self, Error> { body() }",
        )
        .expect_err("refused")
        .to_string();
        assert!(message.contains("bare name"), "{message}");
        let message = options_of(
            "pub fn from_host(base_url: String, host: JsValue, (a, b): (i32, i32)) -> Result<Self, Error> { body() }",
        )
        .expect_err("refused")
        .to_string();
        assert!(message.contains("a parameter is a plain name"), "{message}");
        let message =
            options_of("pub fn from_host(base_url: String) -> Result<Self, Error> { body() }")
                .expect_err("refused")
                .to_string();
        assert!(message.contains("`base_url` and `host`"), "{message}");
    }

    const HOSTS: &str = r#"
        #[client(host, proto = pb)]
        pub trait Claims {
            #[export(sync)]
            fn claim(&self, id: &str, at: i64) -> bool;
        }
        #[client(surface = "s", proto = pb)]
        impl C {
            #[export(sync)]
            pub fn take(&self, claims: &dyn Claims, id: String) -> bool { body() }
        }
    "#;

    #[test]
    fn a_host_interface_is_read_and_its_parameter_is_no_field() {
        let model = Model::from_source(HOSTS).expect("model");
        let [host] = &model.hosts[..] else {
            panic!("{:?}", model.hosts);
        };
        assert_eq!(host.name, "Claims");
        assert_eq!(host.methods[0].args.path, "pb::ClaimArgs");
        assert_eq!(host.methods[0].params.len(), 2);
        let export = &model.clients[0].exports[0];
        assert!(export.input.params()[0].host && !export.input.params()[0].is_field());
        assert_eq!(
            export.ffi_unsupported(),
            Some(FfiUnsupported::HostInterface)
        );
    }

    #[test]
    fn a_host_interface_method_returns_a_bool_or_that_the_host_cannot_answer() {
        let model = Model::from_source(
            "#[client(host, proto = pb)] trait T {
                #[export(sync)] fn plain(&self) -> bool;
                #[export(sync)]
                fn fallible(&self) -> core::result::Result<bool, api_bones_sdk::HostUnavailable>;
            }",
        )
        .expect("model");
        let answers: Vec<_> = model.hosts[0]
            .methods
            .iter()
            .map(|method| method.answer.clone())
            .collect();
        assert_eq!(answers, [HostAnswer::Bool, HostAnswer::Fallible]);
    }

    #[test]
    fn a_host_method_may_answer_a_generated_message() {
        let model = Model::from_source(
            "#[client(host, proto = generated::t::v1)] pub trait Trust { \
             #[export(sync)] fn trust(&self) -> HostMessage<'_, generated::t::v1::Anchors>; }",
        )
        .expect("model");
        assert_eq!(
            model.hosts[0].methods[0].answer,
            HostAnswer::Message(ProtoRef {
                path: "generated::t::v1::Anchors".to_owned(),
                full_name: "t.v1.Anchors".to_owned(),
            })
        );
        for refused in [
            "fn f(&self) -> HostMessage<'_, String>;",
            "fn f(&self) -> HostMessage<'_, ()>;",
            "fn f(&self) -> HostMessage<generated::t::v1::Anchors>;",
            "fn f(&self, signal: &str) -> HostMessage<'_, generated::t::v1::Anchors>;",
        ] {
            let source = format!(
                "#[client(host, proto = generated::t::v1)] pub trait Trust {{ #[export(sync)] {refused} }}"
            );
            assert!(Model::from_source(&source).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_host_interface_method_answers_bytes_with_either_lifetime_spelling() {
        let model = Model::from_source(
            "#[client(host, proto = pb)] trait T {
                #[export(sync)] fn short(&self, id: &str) -> HostBytes<'_>;
                #[export(sync)] fn long(&self) -> api_bones_sdk::HostBytes<'static>;
                #[export(sync)] fn plain(&self, signal: bool) -> bool;
            }",
        )
        .expect("model");
        let answers: Vec<_> = model.hosts[0]
            .methods
            .iter()
            .map(|method| method.answer.clone())
            .collect();
        assert_eq!(
            answers,
            [HostAnswer::Bytes, HostAnswer::Bytes, HostAnswer::Bool]
        );
        assert!(!model.hosts[0].retainable);
    }

    #[test]
    fn a_retained_host_interface_declares_both_maybe_supertraits() {
        let source = |supertraits: &str, param: &str| {
            format!(
                "#[client(host, proto = pb)] trait Labels{supertraits} {{
                    #[export(sync)] fn label(&self) -> HostBytes<'_>;
                }}
                #[client(surface = \"s\", proto = pb)]
                impl C {{ #[export(sync)] pub fn watch(&self, labels: {param}) {{}} }}"
            )
        };
        for supertraits in [
            ": MaybeSend + MaybeSync",
            ": api_bones_sdk::MaybeSync + api_bones_sdk::MaybeSend",
        ] {
            for param in [
                "Arc<dyn Labels>",
                "std::sync::Arc<dyn Labels>",
                "&dyn Labels",
            ] {
                let model = Model::from_source(&source(supertraits, param)).expect(param);
                assert!(model.hosts[0].retainable);
                let export = &model.clients[0].exports[0];
                let taken = &export.input.params()[0];
                assert!(taken.host && !taken.is_field(), "{param}");
                assert_eq!(taken.by_ref, param.starts_with('&'), "{param}");
                assert_eq!(taken.host_name().as_deref(), Some("Labels"), "{param}");
                assert_eq!(
                    export.ffi_unsupported(),
                    Some(FfiUnsupported::HostInterface)
                );
            }
        }
        for (supertraits, param, why) in [
            (
                "",
                "Arc<dyn Labels>",
                "a retained host interface declares `MaybeSend + MaybeSync`",
            ),
            (": MaybeSend", "&dyn Labels", "no supertrait"),
            (": MaybeSync", "&dyn Labels", "no supertrait"),
            (": MaybeSend + MaybeSend", "&dyn Labels", "no supertrait"),
            (": Send + Sync", "&dyn Labels", "no supertrait"),
            (
                ": MaybeSend + MaybeSync + 'static",
                "&dyn Labels",
                "no supertrait",
            ),
            (
                ": MaybeSend + MaybeSync",
                "Arc<dyn Gone>",
                "needs `Gone` to be a `#[client(host)]` trait",
            ),
        ] {
            let message = refused(&source(supertraits, param));
            assert!(message.contains(why), "{supertraits} {param}: {message}");
        }
    }

    #[test]
    fn a_host_interface_breaking_a_rule_is_refused_naming_it() {
        for (method, why) in [
            ("fn f(&self) -> bool;", "is `#[export(sync)]`"),
            ("#[export] fn f(&self) -> bool;", "is synchronous"),
            (
                "#[export(sync)] async fn f(&self) -> bool;",
                "is synchronous",
            ),
            (
                "#[export(sync, surface = \"s\")] fn f(&self) -> bool;",
                "no surface",
            ),
            (
                "#[export(sync, test_only)] fn f(&self) -> bool;",
                "is not `test_only`",
            ),
            (
                "#[export(sync)] fn f(&self) -> bool { true }",
                "no default body",
            ),
            ("#[export(sync)] fn f<T>(&self) -> bool;", "no generics"),
            ("#[export(sync)] fn f(&mut self) -> bool;", "takes `&self`"),
            ("#[export(sync)] fn f() -> bool;", "takes `&self`"),
            ("#[export(sync)] fn f(&self);", "returns `bool`,"),
            ("#[export(sync)] fn f(&self) -> String;", "returns `bool`,"),
            (
                "#[export(sync)] fn f(&self) -> Result<bool, Other>;",
                "returns `bool`,",
            ),
            (
                "#[export(sync)] fn f(&self) -> Result<String, HostUnavailable>;",
                "returns `bool`,",
            ),
            (
                "#[export(sync)] fn f(&self) -> Option<bool>;",
                "returns `bool`,",
            ),
            ("#[export(sync)] fn f(&self) -> Vec<u8>;", "returns `bool`,"),
            (
                "#[export(sync)] fn f(&self) -> HostBytes;",
                "returns `bool`,",
            ),
            (
                "#[export(sync)] fn f(&self, signal: &str) -> HostBytes<'_>;",
                "no parameter named `signal`",
            ),
            (
                "#[export(sync)] fn f(&self, n: u32) -> bool;",
                "parameter `n` is",
            ),
            ("type T;", "holds methods only"),
        ] {
            let message = refused(&format!(
                "#[client(host, proto = pb)] trait T {{ {method} }}"
            ));
            assert!(message.contains(why), "{method}: {message}");
        }
        for (source, why) in [
            ("#[client(host)] trait T<U> {}", "no generics"),
            ("#[client(host)] trait T: Send {}", "no supertrait"),
            ("#[client(surface = \"s\")] trait T {}", "on a trait is"),
            ("#[client(host)] impl C {}", "marks a trait"),
            ("#[client(host)] mod m {}", "marks a trait"),
            (
                "#[client(host)] trait T { #[export(sync)] fn f(&self) -> bool; }",
                "no message to arrive as",
            ),
            (
                "#[client(surface = \"s\")] impl C { #[export(sync)] fn f(&self, t: &dyn Gone) {} }",
                "needs `Gone` to be a `#[client(host)]` trait",
            ),
            (
                "#[client(surface = \"s\")] impl C { #[export] async fn f(&self, t: &dyn Gone) -> Result<(), Error> {} }",
                "crosses only a synchronous export",
            ),
            (
                "#[client(surface = \"s\")] impl C { #[export] async fn f(&self, t: Arc<dyn Labels>) -> Result<(), Error> {} }",
                "crosses only a synchronous export",
            ),
        ] {
            let message = refused(source);
            assert!(message.contains(why), "{source}: {message}");
        }
    }

    #[test]
    fn a_bin_is_read_and_refused_where_it_cannot_run() {
        let read = |export: &str| {
            Model::from_source(&format!(
                "#[client(surface = \"s\", proto = generated::c::v1)] mod m {{ {export} }}"
            ))
        };
        let run = "pub async fn run(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }";
        let model = read(&format!("#[export(bin = \"do-it\")] {run}")).expect("model");
        assert_eq!(model.bins[0].name, "do-it");
        for refused in [
            format!("#[export(bin = \"Do\")] {run}"),
            format!(
                "#[export(bin = \"a\")] {run} #[export(bin = \"a\")] {}",
                run.replace("fn run", "fn again")
            ),
            format!(
                "#[export(bin = \"a\")] {}",
                run.replace("args: Vec<String>", "args: String")
            ),
            format!(
                "#[export(bin = \"a\")] {}",
                run.replace("api_bones_sdk::BinOutcome", "()")
            ),
        ] {
            assert!(read(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_sync_export_answers_an_optional_scalar_and_nothing_else_optional() {
        let read = |method: &str| {
            Model::from_source(&format!(
                "#[client(object)] struct Store; \
                 #[client(object, surface = \"s\")] impl Store {{ {method} }}"
            ))
        };
        let model =
            read("#[export(sync)] pub fn get(&self) -> Option<String> { None }").expect("model");
        let get = &model.clients[0].exports[0];
        assert_eq!(get.ret, Return::Optional(Wire::Wrapper(Wrapper::String)));
        assert_eq!(get.ffi_unsupported(), Some(FfiUnsupported::OptionalReturn));
        for refused in [
            "#[export] pub async fn get(&self) -> Option<String> { None }",
            "#[export(sync)] pub fn get(&self) -> Option<()> { None }",
            "#[export(sync)] pub fn get(&self) -> Option<pb::v1::Widget> { None }",
            "#[export(sync)] pub fn get(&self) -> Option<Option<u32>> { None }",
        ] {
            assert!(read(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_root_module_is_read_and_refused_off_a_sync_module_beside_an_entry() {
        let entry = "#[client(surface = \"s\")] impl Widgets { #[export(sync)] pub fn ready(&self) -> bool { body() } }";
        let root = "#[client(surface = \"s\", root)] mod reads { #[export(sync)] pub fn one() -> bool { body() } }";
        let model = Model::from_source(&format!("{entry} {root}")).expect("model");
        assert_eq!(model.roots, ["reads"]);
        for refused in [
            root.to_owned(),
            format!(
                "{entry} {}",
                root.replace("#[export(sync)]", "#[export(local)]")
                    .replace("pub fn", "pub async fn")
            ),
            entry.replace("surface = \"s\"", "surface = \"s\", root"),
        ] {
            assert!(Model::from_source(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_call_env_ends_a_free_export_and_is_not_among_its_parameters() {
        let read = |export: &str| {
            Model::from_source(&format!(
                "#[client(surface = \"s\", proto = generated::c::v1)] mod m {{ {export} }}"
            ))
        };
        let model =
            read("#[export(sync)] pub fn ready(env: CallEnv) -> bool { body() }").expect("model");
        assert_eq!(model.env_exports, [("m".to_owned(), "ready".to_owned())]);
        assert_eq!(model.clients[0].exports[0].input.params(), []);
        let model =
            read("#[export] pub async fn ready(env: CallEnv) -> Result<(), Error> { body() }")
                .expect("model");
        assert_eq!(model.env_exports, [("m".to_owned(), "ready".to_owned())]);
        assert_eq!(model.clients[0].exports[0].input.params(), []);
        for refused in [
            "#[export(sync)] pub fn ready(env: &CallEnv) -> bool { body() }",
            "#[export(sync, args = generated::c::v1::A)] pub fn ready(env: CallEnv, a: u32) -> bool { body() }",
        ] {
            assert!(read(refused).is_err(), "{refused}");
        }
        let method = "#[client(surface = \"s\")] impl C { #[export(sync)] pub fn ready(&self, env: CallEnv) -> bool { body() } }";
        assert!(Model::from_source(method).is_err());
    }

    #[test]
    fn a_static_object_is_read_and_refused_where_it_has_no_class() {
        let read = |held: &str| {
            Model::from_source(&format!(
                "#[client(object)] struct Store; \
                 #[client(object, surface = \"s\")] impl Store {{ #[export(sync)] pub fn ready(&self) -> bool {{ body() }} }} \
                 {held}"
            ))
        };
        let model = read("#[export] pub static TOKEN_STORE: Store = Store;").expect("model");
        assert_eq!(model.statics[0].name, "TOKEN_STORE");
        assert_eq!(model.statics[0].ty, "Store");
        for refused in [
            "#[export(sync)] pub static A: Store = Store;",
            "#[export] static A: Store = Store;",
            "#[export] pub static mut A: Store = Store;",
            "#[export] pub static Store_a: Store = Store;",
            "#[export] pub static A: u32 = 1;",
            "#[client(surface = \"s\")] mod m { #[export] pub static A: Store = Store; }",
        ] {
            assert!(read(refused).is_err(), "{refused}");
        }
    }
    const SHARED: &str = r#"
        #[client(surface = "s", shared)]
        impl SessionClient {
            #[export(sync)]
            pub fn ready(&self) -> bool { body() }
        }
        #[client(surface = "s")]
        impl AccessClient {
            #[export(sync, constructor, ffi = false)]
            pub fn over_session(session: &SessionClient) -> Self { body() }
            #[export(sync)]
            pub fn label(&self) -> bool { body() }
        }
    "#;

    #[test]
    fn a_constructor_opens_a_client_over_a_shared_one_and_is_no_export() {
        let model = Model::from_source(SHARED).expect("model");
        assert_eq!(model.shared, ["SessionClient"]);
        assert_eq!(
            model.constructors,
            [Constructor {
                target: "AccessClient".to_owned(),
                method: "over_session".to_owned(),
                arg: "SessionClient".to_owned(),
                surface: "s".to_owned(),
            }]
        );
        let access = &model.clients[1];
        assert_eq!(
            access
                .exports
                .iter()
                .map(|e| e.method.as_str())
                .collect::<Vec<_>>(),
            ["label"]
        );
        assert!(model.is_shared("SessionClient") && !model.is_shared("AccessClient"));
        assert_eq!(model.constructors_of("AccessClient").count(), 1);
        assert_eq!(model.constructors_of("SessionClient").count(), 0);
        let constructor = &model.constructors[0];
        assert_eq!(constructor.typescript_name(), "overSession");
        assert_eq!(
            constructor.glue_features(),
            ["sdk-all", "sdk-s", "sdk-m-over_session"]
        );
    }

    #[test]
    fn a_constructor_takes_its_own_surface() {
        let text = SHARED.replace(
            "sync, constructor, ffi = false",
            "sync, constructor, ffi = false, surface = \"o\"",
        );
        let model = Model::from_source(&text).expect("model");
        assert_eq!(model.constructors[0].surface, "o");
    }

    #[test]
    fn a_constructor_signature_breaking_a_rule_is_refused_naming_it() {
        let with = |signature: &str| {
            refused(&SHARED.replace(
                "pub fn over_session(session: &SessionClient) -> Self",
                signature,
            ))
        };
        for (signature, expected) in [
            (
                "pub fn over_session(&self, session: &SessionClient) -> Self",
                "no receiver",
            ),
            (
                "pub async fn over_session(session: &SessionClient) -> Self",
                "not `async`",
            ),
            (
                "pub fn over_session<T>(session: &SessionClient) -> Self",
                "no generics",
            ),
            ("pub fn over_session() -> Self", "exactly one parameter"),
            (
                "pub fn over_session(session: SessionClient) -> Self",
                "exactly one parameter",
            ),
            (
                "pub fn over_session(session: &mut SessionClient) -> Self",
                "exactly one parameter",
            ),
            (
                "pub fn over_session(a: &SessionClient, b: &SessionClient) -> Self",
                "exactly one parameter",
            ),
            (
                "pub fn over_session(session: &SessionClient) -> bool",
                "returns `Self`",
            ),
            (
                "pub fn over_session(session: &SessionClient) -> AccessClient",
                "returns `Self`",
            ),
            (
                "pub fn over_session(session: &SessionClient)",
                "returns `Self`",
            ),
            (
                "pub fn over_session(session: &SessionClient) -> Result<Self, E>",
                "returns `Self`",
            ),
        ] {
            let message = with(signature);
            assert!(message.contains(expected), "{signature}: {message}");
        }
    }

    #[test]
    fn a_constructor_is_refused_without_sync_and_ffi_off_and_off_an_instance_impl() {
        for text in [
            SHARED.replace("sync, constructor, ffi = false", "constructor, ffi = false"),
            SHARED.replace("sync, constructor, ffi = false", "sync, constructor"),
        ] {
            assert!(refused(&text).contains("synchronous and has no native binding"));
        }
        let module = "#[client(surface = \"s\")] mod m { #[export(sync, constructor, ffi = false)] pub fn f(a: &A) -> bool { body() } }";
        assert!(refused(module).contains("instance `#[client]` impl"));
        let constant = "#[client(surface = \"s\")] impl C { #[export(sync, constructor, ffi = false)] const X: u32 = 1; }";
        assert!(refused(constant).contains("instance `#[client]` impl"));
        let object = "#[client(object)] struct O; #[client(object, surface = \"s\")] impl O { #[export(sync, constructor, ffi = false)] pub fn f(a: &A) -> Self { body() } }";
        assert!(refused(object).contains("instance `#[client]` impl"));
    }

    #[test]
    fn a_constructor_argument_is_a_shared_instance_client_other_than_the_target() {
        let unshared = SHARED.replace("surface = \"s\", shared", "surface = \"s\"");
        assert!(refused(&unshared).contains("not a `#[client(.., shared)]`"));
        let missing = SHARED.replace("&SessionClient) -> Self", "&Missing) -> Self");
        assert!(refused(&missing).contains("not a `#[client(.., shared)]`"));
        let itself = SHARED.replace("&SessionClient) -> Self", "&AccessClient) -> Self");
        assert!(refused(&itself).contains("not opened over itself"));
        let module = format!(
            "{SHARED} #[client(surface = \"s\")] mod m {{ #[export(sync)] pub fn f() -> bool {{ body() }} }}"
        )
        .replace("&SessionClient) -> Self", "&m) -> Self");
        assert!(refused(&module).contains("not a `#[client(.., shared)]`"));
    }

    #[test]
    fn every_shared_client_is_taken_by_a_constructor() {
        let dead = format!(
            "{SHARED} #[client(surface = \"s\", shared)] impl OtherClient {{ #[export(sync)] pub fn ready(&self) -> bool {{ body() }} }}"
        );
        let message = refused(&dead);
        assert!(message.contains("`OtherClient` is `shared`"), "{message}");
        let none = SHARED.replace(
            "#[export(sync, constructor, ffi = false)]\n            pub fn over_session(session: &SessionClient) -> Self { body() }",
            "",
        );
        assert!(refused(&none).contains("`SessionClient` is `shared`"));
    }

    #[test]
    fn a_constructor_name_is_a_free_typescript_static_of_its_class() {
        let open = SHARED.replace("over_session", "open");
        assert!(refused(&open).contains("TypeScript static `open`"));
        let clash = SHARED.replace(
            "#[export(sync)]\n            pub fn label(&self) -> bool { body() }",
            "#[export(sync)]\n            pub fn overSession() -> bool { body() }",
        );
        assert!(refused(&clash).contains("TypeScript static `overSession`"));
        let method = SHARED.replace("pub fn label(&self)", "pub fn overSession(&self)");
        assert!(Model::from_source(&method).is_ok());
        let twice = SHARED.replace(
            "#[export(sync)]\n            pub fn label(&self) -> bool { body() }",
            "#[export(sync, constructor, ffi = false)]\n            pub fn overSession(session: &SessionClient) -> Self { body() }",
        );
        assert!(refused(&twice).contains("TypeScript static `overSession`"));
    }

    #[test]
    fn a_scoped_model_keeps_the_constructors_whose_clients_it_keeps() {
        use crate::l2::SpecL2Methods;
        let model = Model::from_source(SHARED).expect("model");
        let kept = SpecL2Methods::default().scope(&model);
        assert_eq!(kept.constructors, model.constructors);
        assert_eq!(kept.shared, model.shared);
        let unlisted = SpecL2Methods {
            unlisted: ["s".to_owned()].into(),
            ..SpecL2Methods::default()
        };
        let none = unlisted.scope(&model);
        assert_eq!(none.constructors, Vec::<Constructor>::new());
        assert_eq!(none.shared, Vec::<String>::new());
    }
}
